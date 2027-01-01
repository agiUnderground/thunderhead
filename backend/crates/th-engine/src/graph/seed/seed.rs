//! Port of `backend/internal/execution-engine/concept-space/v1/seed.go`.
//!
//! Seeds the concept graph: the fundamental concepts (existence, time,
//! geometry, relations, actions) and the desktop worlds derived from them,
//! all defined purely by relations and probabilities.

use crate::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;

/// Tags the seeded catalog in the store (Go `seedVersion`).
pub const SEED_VERSION: i32 = 1;

/// Concept ids used across the engine.
pub const C_EXIST: &str = "exist";
pub const C_PANEL: &str = "desktop.panel";
pub const C_PANEL_BUTTON: &str = "desktop.panel-button";
pub const C_LABEL: &str = "desktop.label";
pub const C_ICON: &str = "desktop.icon";
pub const C_MENU: &str = "desktop.menu";
pub const C_WINDOW: &str = "desktop.window";
pub const C_APPLICATIONS_BUTTON: &str = "desktop.applications-button";
pub const C_ABSTRACT_ACT_CLICK: &str = "act.click";
pub const C_COMMON_SHAPE: &str = "env.common-shape";

/// A per-concept option applied while a seed says how its concept is defined
/// (Go `conceptOpt`).
pub type ConceptOpt = Box<dyn Fn(&mut Concept)>;

/// Sets the prior probability that an instance is present on a screen.
pub fn prior(p: f64) -> ConceptOpt {
    Box::new(move |c| c.prior = p)
}

/// Sets the base rate of the concept's evidence among random candidates.
pub fn fpr(f: f64) -> ConceptOpt {
    Box::new(move |c| c.false_positive = f)
}

/// Sets the probers that recognize the concept on screen.
pub fn probes<I, S>(ids: I) -> ConceptOpt
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let ids: Vec<String> = ids.into_iter().map(|s| s.as_ref().to_string()).collect();
    Box::new(move |c| c.probers = ids.clone())
}

/// Sets the names a request may use for the concept.
pub fn aliases<I, S>(list: I) -> ConceptOpt
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let list: Vec<String> = list.into_iter().map(|s| s.as_ref().to_string()).collect();
    Box::new(move |c| c.aliases = list.clone())
}

/// Marks the concept as evaluated on every full observation.
pub fn salient() -> ConceptOpt {
    Box::new(|c| c.salient = true)
}

/// Marks the concept as a valid target of a task (resolvable by aliases).
pub fn taskable() -> ConceptOpt {
    Box::new(|c| c.taskable = true)
}

/// Marks the concept as taken as satisfied without probing.
pub fn assumed(p: f64) -> ConceptOpt {
    Box::new(move |c| c.assumed = p)
}

/// Hides the concept from "on screen" summaries.
pub fn hidden() -> ConceptOpt {
    Box::new(|c| c.hidden = true)
}

/// Marks the concept as recognized on screen (a menu entry read by name),
/// never the object of a request.
pub fn passive() -> ConceptOpt {
    Box::new(|c| c.passive = true)
}

/// Sets an intrinsic attribute (e.g. the rgb of a color).
pub fn attr(k: &str, v: impl Into<Value>) -> ConceptOpt {
    let k = k.to_string();
    let v = v.into();
    Box::new(move |c| {
        c.attributes.insert(k.clone(), v.clone());
    })
}

/// Splits a comma-separated alias list (Go `strings.Split(s, ",")`).
pub fn split_comma(s: &str) -> Vec<&str> {
    s.split(',').collect()
}

/// A number written as a Go untyped constant: an integer or a float literal
/// both stand for an f64 value.
pub trait AsF64 {
    /// The value as f64.
    fn as_f64(self) -> f64;
}
impl AsF64 for f64 {
    fn as_f64(self) -> f64 {
        self
    }
}
impl AsF64 for i32 {
    fn as_f64(self) -> f64 {
        self as f64
    }
}

/// A JSON number for a float64 value: integral values become integers, as
/// Go's `encoding/json` writes them.
pub fn json_num(x: f64) -> Value {
    if x.is_finite() && x == x.trunc() && x.abs() < 1e15 {
        json!(x as i64)
    } else {
        json!(x)
    }
}

/// Reports whether the list holds the value (Go `containsString`).
pub fn list_contains(list: &[String], v: &str) -> bool {
    list.iter().any(|x| x == v)
}

/// Returns a `Vec<String>` from string literals (Go `[]string{...}`).
pub fn strs(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_string()).collect()
}

/// Formats a template with `%s` placeholders and `%%` escapes (Go
/// `fmt.Sprintf`). Only the placeholders of the template are replaced: a
/// `%s` inside an argument stays literal (a Neovim key such as
/// `:%s/pat/rep/g` must survive being formatted).
fn sprintf_args(fmt: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(fmt.len());
    let mut next = 0usize;
    let mut rest = fmt;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if let Some(tail) = after.strip_prefix('s') {
            match args.get(next) {
                Some(a) => out.push_str(a),
                None => out.push_str("%!s(MISSING)"),
            }
            next += 1;
            rest = tail;
        } else if let Some(tail) = after.strip_prefix('%') {
            out.push('%');
            rest = tail;
        } else {
            out.push('%');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Formats a template with one `%s` placeholder (Go `fmt.Sprintf(f, a)`).
pub fn sprintf1(fmt: &str, arg: impl AsRef<str>) -> String {
    sprintf_args(fmt, &[arg.as_ref()])
}

/// Formats a template with two `%s` placeholders (Go `fmt.Sprintf(f, a, b)`).
pub fn sprintf2(fmt: &str, a: impl AsRef<str>, b: impl AsRef<str>) -> String {
    sprintf_args(fmt, &[a.as_ref(), b.as_ref()])
}

/// Reads a string metadata value of an edge (Go `e.MetaString(k)`).
pub fn edge_meta_string(e: &Edge, k: &str) -> String {
    e.meta_string(k)
}

/// Sets a metadata value on an edge (Go `e.Meta[k] = v`).
pub fn edge_meta_set(e: &mut Edge, k: &str, v: Value) {
    e.meta.insert(k.to_string(), v);
}

/// Builds a concept from an id, name, description, kind and options and adds
/// it to the graph (Go `add` closure in the seed functions).
pub fn add_concept(
    g: &Graph,
    id: &str,
    name: &str,
    desc: &str,
    kind: &str,
    opts: &[ConceptOpt],
) -> Arc<Concept> {
    let mut c = Concept {
        id: id.to_string(),
        name: name.to_string(),
        description: desc.to_string(),
        kind: kind.to_string(),
        ..Default::default()
    };
    for o in opts {
        o(&mut c);
    }
    g.add_concept(&c)
}

/// Adds a probabilistic relation between two concepts (Go `Graph.AddEdge`).
/// The metadata is a JSON object or `None` (Go `nil`).
pub fn add_edge(
    g: &Graph,
    from: &str,
    to: &str,
    relation: &str,
    p: f64,
    meta: Option<Value>,
) -> Arc<Edge> {
    let meta: HashMap<String, Value> = match meta {
        Some(Value::Object(m)) => m.into_iter().collect(),
        _ => HashMap::new(),
    };
    g.add_edge(from, to, relation, p, meta)
}

/// Reports whether the graph holds a concept with this id (Go
/// `_, ok := g.Get(id)`).
pub fn has(g: &Graph, id: &str) -> bool {
    g.get(id).is_some()
}

/// Mutates an existing concept in place (Go mutates the `*Concept` returned
/// by `g.Get`). Does nothing when the concept is absent.
pub fn with_concept(g: &Graph, id: &str, f: impl FnOnce(&mut Concept)) {
    g.update_concept(id, f);
}

/// Mutates the edges leaving `from` with `relation` (Go iterates
/// `g.Out(from, rel)` and assigns fields of each edge).
pub fn map_edges_out(g: &Graph, from: &str, relation: &str, mut f: impl FnMut(&mut Edge)) {
    for e in g.out(from, relation) {
        g.update_edge(&e.id, |edge| f(edge));
    }
}

/// SeedGraph builds the initial concept space: the fundamental concepts and
/// the desktop concepts derived from them, all defined purely by relations
/// and probabilities.
pub fn seed_graph() -> Graph {
    let g = Graph::new();
    let add = |id: &str, name: &str, desc: &str, kind: &str, opts: &[ConceptOpt]| {
        add_concept(&g, id, name, desc, kind, opts);
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(&g, from, to, relation, p, meta);
    };

    // ---- Fundamental concepts ------------------------------------------------
    add(C_EXIST, "exist", "is present or can be found", KIND_ROOT, &[prior(0.9), fpr(0.5)]);
    add("not-exist", "does not exist", "is absent", KIND_ROOT, &[prior(0.5), fpr(0.5)]);
    add("physical", "physical", "has a material body", KIND_ROOT, &[prior(0.5), fpr(0.5)]);
    add("not-physical", "not physical", "has no material body: information, software, ideas", KIND_ROOT, &[prior(0.5), fpr(0.5)]);
    add("object", "object", "a distinct thing one can point to", KIND_ABSTRACT, &[prior(0.6), fpr(0.5)]);
    add("something", "something", "an unspecified thing", KIND_META, &[prior(0.8), fpr(0.6)]);
    add("anything", "anything", "whatever thing, without restriction", KIND_META, &[prior(0.5), fpr(0.7)]);
    add("concept", "concept", "an idea referred to by a word, defined by its relations", KIND_ABSTRACT, &[prior(0.9), fpr(0.6)]);
    add("information", "information", "that which describes or distinguishes", KIND_ABSTRACT, &[prior(0.7), fpr(0.5)]);
    add("state", "state", "the condition of something at a moment", KIND_ABSTRACT, &[prior(0.6), fpr(0.5)]);
    add("change", "change", "a difference between states at different moments", KIND_ABSTRACT, &[prior(0.5), fpr(0.5)]);
    add("action", "action", "something done that causes change", KIND_ABSTRACT, &[prior(0.5), fpr(0.5)]);
    add("time", "time", "the dimension in which change happens", KIND_ROOT, &[prior(0.9), fpr(0.6)]);
    add("duration", "duration", "a span of time", KIND_TIME, &[prior(0.7), fpr(0.5)]);
    add("time.short", "short time", "a span of 50 to 500 milliseconds", KIND_TIME, &[prior(0.7), fpr(0.4)]);
    add("time.medium", "medium time", "a span of 0.5 to 3 seconds", KIND_TIME, &[prior(0.6), fpr(0.4)]);
    add("time.long", "long time", "a span of 3 to 30 seconds", KIND_TIME, &[prior(0.3), fpr(0.4)]);
    add("probability", "probability", "a measure of how likely something is", KIND_ABSTRACT, &[prior(0.8), fpr(0.5)]);
    add("number", "number", "a quantity", KIND_ABSTRACT, &[prior(0.7), fpr(0.5)]);
    add("digit", "digit", "a symbol used to write numbers", KIND_ABSTRACT, &[prior(0.6), fpr(0.4)]);
    add("color", "color", "the visual quality of light reflected or emitted", KIND_ABSTRACT, &[prior(0.9), fpr(0.6)]);

    e("not-exist", C_EXIST, REL_EXCLUDES, 1.0, None);
    e(C_EXIST, "not-exist", REL_EXCLUDES, 1.0, None);
    e("physical", C_EXIST, REL_REQUIRES, 1.0, None);
    e("not-physical", C_EXIST, REL_REQUIRES, 1.0, None);
    e("not-physical", "physical", REL_EXCLUDES, 1.0, None);
    e("object", "something", REL_IS_A, 1.0, None);
    e("object", C_EXIST, REL_REQUIRES, 1.0, None);
    e("something", C_EXIST, REL_REQUIRES, 1.0, None);
    e("anything", "something", REL_IS_A, 0.95, None);
    e("concept", "not-physical", REL_IS_A, 1.0, None);
    e("information", "not-physical", REL_IS_A, 1.0, None);
    e("state", "information", REL_IS_A, 0.9, None);
    e("state", "time", REL_REQUIRES, 0.95, None);
    e("change", "not-physical", REL_IS_A, 1.0, None);
    e("change", "time", REL_REQUIRES, 1.0, None);
    e("change", "state", REL_REQUIRES, 0.9, None);
    e("action", "something", REL_IS_A, 0.9, None);
    e("action", "change", REL_CAUSES, 0.95, None);
    e("action", "time", REL_REQUIRES, 0.9, None);
    e("probability", "number", REL_IS_A, 0.8, None);
    e("number", "information", REL_IS_A, 0.9, None);
    e("digit", "not-physical", REL_IS_A, 0.8, None);
    e("digit", "number", REL_REPRESENTS, 0.95, None);
    e("color", "information", REL_IS_A, 0.7, None);
    e("duration", "time", REL_IS_A, 1.0, None);
    e("time.short", "duration", REL_IS_A, 1.0, None);
    e("time.medium", "duration", REL_IS_A, 1.0, None);
    e("time.long", "duration", REL_IS_A, 1.0, None);

    // ---- Geometric forms -----------------------------------------------------
    add("geo.form", "geometric form", "the shape of a region: how its boundary is arranged", KIND_GEO, &[prior(0.8), fpr(0.6)]);
    add("geo.dot", "dot", "a form with position but no extent", KIND_GEO, &[prior(0.6), fpr(0.5)]);
    add("geo.line", "line", "a form with length but no width", KIND_GEO, &[prior(0.7), fpr(0.5)]);
    add("geo.rectangle", "rectangle", "a form with four straight edges and four right angles", KIND_GEO, &[prior(0.8), fpr(0.6), probes(["pixel.regions"])]);
    add("geo.square", "square", "a rectangle with four equal sides", KIND_GEO, &[prior(0.5), fpr(0.08), probes(["pixel.regions"])]);
    add("geo.triangle", "triangle", "a form with three straight edges", KIND_GEO, &[prior(0.2), fpr(0.4)]);
    add("geo.ring", "ring", "a form bounded by a closed curved line", KIND_GEO, &[prior(0.3), fpr(0.4)]);
    for id in [
        "geo.dot",
        "geo.line",
        "geo.rectangle",
        "geo.triangle",
        "geo.ring",
    ] {
        e(id, "geo.form", REL_IS_A, 1.0, None);
        e(id, "not-physical", REL_IS_A, 0.9, None);
    }
    e("geo.square", "geo.rectangle", REL_IS_A, 1.0, None);
    e("geo.line", "geo.dot", REL_HAS_PART, 0.9, Some(json!({"note": "a line consists of points"})));
    e("geo.rectangle", "geo.line", REL_HAS_PART, 0.95, Some(json!({"count": 4, "note": "four edges"})));
    e("geo.triangle", "geo.line", REL_HAS_PART, 0.95, Some(json!({"count": 3})));
    e("geo.ring", "geo.line", REL_HAS_PART, 0.5, Some(json!({"note": "a closed curve"})));


    // ---- Spatial relations ---------------------------------------------------
    let rels = [
        ("rel.inside", "inside", "within the bounds of", 0.6),
        ("rel.top", "top", "in the upper part of", 0.35),
        ("rel.bottom", "bottom", "in the lower part of", 0.35),
        ("rel.left", "left", "in the left part of", 0.35),
        ("rel.right", "right", "in the right part of", 0.35),
        ("rel.left-end", "left end", "at the far left of", 0.15),
        ("rel.right-end", "right end", "at the far right of", 0.15),
        ("rel.above", "above", "higher on the screen than", 0.3),
        ("rel.below", "below", "lower on the screen than", 0.3),
        ("rel.near", "near", "close to", 0.4),
    ];
    for &(id, name, desc, f) in &rels {
        add(
            id,
            name,
            desc,
            KIND_RELATION,
            &[prior(0.5), fpr(f), hidden()],
        );
    }

    // ---- Actions -------------------------------------------------------------
    add(C_ABSTRACT_ACT_CLICK, "click", "press and release the left mouse button", KIND_ACTION, &[prior(0.9), fpr(0.5), aliases(["click", "press", "tap", "select", "choose", "hit", "push"])]);
    add("act.move", "move", "move the cursor", KIND_ACTION, &[prior(0.5), fpr(0.5), aliases(["move", "hover", "point"])]);
    add("act.type", "type", "type text", KIND_ACTION, &[prior(0.5), fpr(0.5), aliases(["type", "write", "enter", "input"])]);
    add("act.key", "key", "press a key", KIND_ACTION, &[prior(0.5), fpr(0.5), aliases(["key", "hotkey", "shortcut"])]);
    add("act.wait", "wait", "do nothing for a while", KIND_ACTION, &[prior(0.5), fpr(0.5), aliases(["wait"])]);
    add("act.resize", "resize", "make a window larger or smaller (by its edge or corner)", KIND_ACTION, &[prior(0.5), fpr(0.3), aliases(["resize", "rescale", "enlarge", "make bigger", "make larger", "bigger", "larger", "shrink", "make smaller", "smaller"])]);
    add("act.shade", "shade", "roll a window up into its header: only the title bar stays on screen", KIND_ACTION, &[prior(0.5), fpr(0.2), aliases(["shade", "roll up", "rollup", "window shade"])]);
    e("act.shade", "act.click", REL_MEANS, 0.85, Some(json!({"scope": "desktop.window", "target": "desktop.window-button.shade", "note": "the shade button, left of minimize"})));
    e("act.restore", "act.click", REL_MEANS, 0.8, Some(json!({"scope": "desktop.window", "target": "desktop.window-button.maximize", "note": "the maximize button toggles: a maximized window comes back to its size"})));
    e("act.restore", "act.click", REL_MEANS, 0.85, Some(json!({"scope": "desktop.window", "target": "desktop.window-button.shade", "note": "a shaded (rolled up) window is unrolled by its shade button"})));
    e("act.restore", "act.key", REL_MEANS, 0.6, Some(json!({"scope": "desktop.window", "key": "alt+f10", "note": "the window manager's toggle-maximize shortcut"})));
    e("desktop.window", "act.restore", REL_AFFORDS, 0.9, None);
    e("desktop.window", "act.shade", REL_AFFORDS, 0.9, None);
    e("desktop.window", "desktop.window-header", REL_EXPECT, 0.85, Some(json!({"after": ["act.shade"], "minMs": 100, "maxMs": 2500, "note": "rolled up: the header stays on screen, the content is gone (verified as a header-high window)"})));
    for id in [
        C_ABSTRACT_ACT_CLICK,
        "act.move",
        "act.type",
        "act.key",
        "act.wait",
        "act.resize",
    ] {
        e(id, "action", REL_IS_A, 1.0, None);
    }
    e(C_ABSTRACT_ACT_CLICK, "time.short", REL_DURATION, 0.9, Some(json!({"minMs": 50, "maxMs": 200})));
    e("act.type", "time.medium", REL_DURATION, 0.6, Some(json!({"minMs": 200, "maxMs": 5000})));
    e("act.wait", "duration", REL_DURATION, 0.9, None);

    // ---- Computer and desktop ------------------------------------------------
    add("computer", "computer", "a physical machine that runs software", KIND_DESKTOP, &[prior(0.99), fpr(0.5), assumed(1.0)]);
    add("operating-system", "operating system", "software that manages a computer", KIND_DESKTOP, &[prior(0.95), fpr(0.3), assumed(0.99)]);
    add("linux", "Linux", "an operating system", KIND_DESKTOP, &[prior(0.8), fpr(0.2), assumed(0.95), aliases(["linux"]), taskable()]);
    add("display", "display", "the screen that shows images", KIND_DESKTOP, &[prior(0.99), fpr(0.5), assumed(1.0)]);
    add("pixel", "pixel", "the smallest element of a digital image", KIND_DESKTOP, &[prior(0.95), fpr(0.6), assumed(1.0)]);
    add("image", "image", "pixels arranged in a pattern", KIND_DESKTOP, &[prior(0.9), fpr(0.4), assumed(0.99)]);
    add("desktop-environment", "desktop environment", "the software that draws a desktop: windows, panels, icons", KIND_DESKTOP, &[prior(0.9), fpr(0.3), assumed(0.98)]);
    add("xfce", "Xfce", "a desktop environment", KIND_DESKTOP, &[prior(0.5), fpr(0.2)]);
    add("desktop", "desktop", "the background of the screen", KIND_DESKTOP, &[prior(0.9), fpr(0.4)]);
    add("desktop.cursor", "cursor", "the pointer moved by the mouse", KIND_DESKTOP, &[prior(0.95), fpr(0.2), probes(["x.cursor"]), aliases(["cursor", "mouse pointer", "pointer"]), salient(), taskable()]);
    add(C_PANEL, "panel", "a long strip at a screen edge that holds buttons", KIND_DESKTOP, &[prior(0.8), fpr(0.15), probes(["pixel.panel", "pixel.regions", "x11.windows"]), attr("area", true), salient()]);
    add("desktop.dock", "dock", "a short panel, usually at the bottom", KIND_DESKTOP, &[prior(0.5), fpr(0.2), aliases(["dock"]), taskable()]);
    add("desktop.button", "button", "a rectangle that reacts to a click", KIND_DESKTOP, &[prior(0.5), fpr(0.3), aliases(["button"]), taskable()]);
    add(C_PANEL_BUTTON, "panel button", "a button inside a panel", KIND_DESKTOP, &[prior(0.6), fpr(0.25), probes(["pixel.panel-items"]), aliases(["panel button"]), salient(), taskable()]);
    add(C_LABEL, "text", "a run of glyphs: a word or a line of words, read as geometric letter forms", KIND_DESKTOP, &[prior(0.7), fpr(0.3), probes(["pixel.text"]), salient()]);
    add(C_ICON, "icon", "a small picture that stands for something: a program, a file, a folder", KIND_DESKTOP, &[prior(0.6), fpr(0.15), probes(["pixel.icon", "pixel.desktop-icon"]), aliases(["icon", "desktop icon"]), salient(), taskable()]);
    add(C_MENU, "menu", "a list of choices that pops up on the screen", KIND_DESKTOP, &[prior(0.2), fpr(0.05), probes(["pixel.menu", "pixel.popup", "x11.windows"]), aliases(["menu"]), attr("area", true), salient(), taskable()]);
    add(C_WINDOW, "window", "a framed area that shows an application", KIND_DESKTOP, &[prior(0.7), fpr(0.3), probes(["pixel.regions", "pixel.frame", "pixel.cover", "pixel.delta-window", "pixel.titlebar", "pixel.desktop-delta", "x11.windows"]), aliases(["window"]), attr("area", true), salient(), taskable()]);
    add("desktop.window-header", "header", "the strip at the top of a window with its title and buttons", KIND_DESKTOP, &[prior(0.8), fpr(0.3), probes(["pixel.header"]), salient()]);
    add("desktop.window-button", "window button", "a button of a window: in its header, or in the body of a dialog", KIND_DESKTOP, &[prior(0.7), fpr(0.3), probes(["pixel.header-buttons", "pixel.buttons"]), salient()]);
    add("desktop.window-button.close", "close button", "closes the window", KIND_DESKTOP, &[prior(0.8), fpr(0.1)]);
    add("desktop.window-button.maximize", "maximize button", "makes the window fill the screen", KIND_DESKTOP, &[prior(0.7), fpr(0.1)]);
    add("desktop.window-button.minimize", "minimize button", "hides the window", KIND_DESKTOP, &[prior(0.7), fpr(0.1)]);
    add("desktop.window-button.shade", "shade button", "rolls the window up into its header: only the title bar stays visible (the fourth button left of minimize, maximize, close)", KIND_DESKTOP, &[prior(0.5), fpr(0.1), aliases(["shade button", "roll up button"])]);
    add(C_APPLICATIONS_BUTTON, "applications button", "the button that opens the applications menu", KIND_DESKTOP, &[prior(0.35), fpr(0.03), probes(["pixel.prototype", "pixel.panel-end"]), aliases(["applications button", "applications", "apps button", "whisker menu", "start menu", "menu button", "launcher button"]), salient(), taskable()]);

    e("operating-system", "computer", REL_REQUIRES, 1.0, None);
    e("linux", "operating-system", REL_IS_A, 1.0, None);
    e("linux", "computer", REL_REQUIRES, 1.0, None);
    e("pixel", "not-physical", REL_IS_A, 0.7, None);
    e("pixel", "color", REL_HAS_COLOR, 0.95, None);
    e("image", "not-physical", REL_IS_A, 1.0, None);
    e("image", "pixel", REL_HAS_PART, 1.0, Some(json!({"hard": true})));
    e("image", "display", REL_REQUIRES, 0.95, None);
    e("desktop-environment", "not-physical", REL_IS_A, 1.0, None);
    e("desktop-environment", "operating-system", REL_REQUIRES, 0.98, None);
    e("desktop-environment", "display", REL_REQUIRES, 0.98, None);
    e("desktop-environment", "image", REL_REQUIRES, 0.95, None);
    e("xfce", "desktop-environment", REL_IS_A, 1.0, None);
    e("xfce", "linux", REL_REQUIRES, 0.95, None);
    e("desktop", "image", REL_IS_A, 0.9, None);
    e("desktop", "display", REL_REQUIRES, 0.95, None);
    e("desktop-environment", "desktop", REL_HAS_PART, 0.9, None);
    e("desktop-environment", C_PANEL, REL_HAS_PART, 0.85, None);
    e("desktop-environment", "desktop.cursor", REL_HAS_PART, 0.95, None);
    e("desktop-environment", C_ICON, REL_HAS_PART, 0.7, None);
    e("desktop.cursor", "image", REL_IS_A, 0.8, None);
    e("desktop.cursor", "display", REL_REQUIRES, 0.95, None);

    e(C_PANEL, "not-physical", REL_IS_A, 1.0, None);
    e(C_PANEL, "desktop-environment", REL_REQUIRES, 0.98, Some(json!({"hard": true})));
    e(C_PANEL, "image", REL_REQUIRES, 0.95, None);
    e(C_PANEL, "geo.rectangle", REL_HAS_SHAPE, 0.97, Some(json!({"hard": true, "attr": "shape", "value": "rectangle"})));
    e("desktop.dock", C_PANEL, REL_IS_A, 0.95, None);
    e("desktop.dock", "rel.bottom", REL_LOCATED, 0.8, Some(json!({"of": "display"})));
    e(C_PANEL, "rel.top", REL_LOCATED, 0.6, Some(json!({"of": "display"})));
    // Where the panel is depends on the environment: the same concept, a
    // probability per desktop ("de" in the meta; the engine keeps only the
    // edges of the environment it sees).
    e(C_PANEL, "rel.top", REL_LOCATED, 0.85, Some(json!({"of": "display", "de": ["xfce", "gnome", "mate", "cinnamon"], "scope": "de"})));
    e(C_PANEL, "rel.bottom", REL_LOCATED, 0.85, Some(json!({"of": "display", "de": ["kde"], "scope": "de"})));

    e("desktop.button", "not-physical", REL_IS_A, 1.0, None);
    e("desktop.button", "geo.rectangle", REL_REQUIRES, 0.98, Some(json!({"hard": true, "attr": "shape", "value": "rectangle"})));
    e("desktop.button", "desktop-environment", REL_REQUIRES, 0.9, None);
    e("desktop.button", C_ICON, REL_HAS_PART, 0.6, None);
    e("desktop.button", C_LABEL, REL_HAS_PART, 0.6, None);
    e("desktop.button", C_ABSTRACT_ACT_CLICK, REL_AFFORDS, 0.99, None);
    e(C_PANEL_BUTTON, "desktop.button", REL_IS_A, 0.95, None);
    e(C_PANEL_BUTTON, C_PANEL, REL_REQUIRES, 1.0, Some(json!({"hard": true})));
    e(C_PANEL_BUTTON, "rel.inside", REL_LOCATED, 1.0, Some(json!({"of": C_PANEL})));

    e(C_LABEL, "information", REL_IS_A, 0.9, None);
    e(C_LABEL, "image", REL_REQUIRES, 0.95, None);
    e(C_ICON, "image", REL_IS_A, 0.9, None);
    e(C_ICON, "desktop-environment", REL_REQUIRES, 0.8, None);

    e(C_MENU, "not-physical", REL_IS_A, 1.0, None);
    e(C_MENU, "geo.rectangle", REL_REQUIRES, 0.95, Some(json!({"hard": true, "attr": "shape", "value": "rectangle"})));
    e(C_MENU, "desktop-environment", REL_REQUIRES, 0.9, None);
    e(C_MENU, C_ABSTRACT_ACT_CLICK, REL_AFFORDS, 0.9, None);
    e(C_MENU, "time.medium", REL_DURATION, 0.8, Some(json!({"minMs": 200, "maxMs": 3000})));

    e(C_WINDOW, "not-physical", REL_IS_A, 1.0, None);
    e(C_WINDOW, "desktop-environment", REL_REQUIRES, 0.95, Some(json!({"hard": true})));
    e(C_WINDOW, "linux", REL_REQUIRES, 0.6, None);
    e(C_WINDOW, "computer", REL_REQUIRES, 0.99, None);
    e(C_WINDOW, "image", REL_REQUIRES, 0.9, Some(json!({"note": "pixels organized in a pattern"})));
    e(C_WINDOW, "geo.rectangle", REL_HAS_SHAPE, 0.9, Some(json!({"attr": "shape", "value": "rectangle"})));
    e(C_WINDOW, "geo.square", REL_HAS_SHAPE, 0.07, Some(json!({"attr": "shape", "value": "square"})));
    // Many windows and dialogs have no header of their own.
    e(C_WINDOW, "desktop.window-header", REL_HAS_PART, 0.6, None);
    e("desktop.window-header", "not-physical", REL_IS_A, 1.0, None);
    e("desktop.window-header", "geo.rectangle", REL_REQUIRES, 0.9, None);
    e("desktop.window-header", "rel.top", REL_LOCATED, 0.95, Some(json!({"of": C_WINDOW})));
    e("desktop.window-header", "desktop.window-button", REL_HAS_PART, 0.65, Some(json!({"count": 3, "countProb": 0.6, "optional": true})));
    e("desktop.window-header", C_LABEL, REL_HAS_PART, 0.6, Some(json!({"optional": true})));
    e("desktop.window-button", "desktop.button", REL_IS_A, 0.95, None);
    e("desktop.window-button", "rel.inside", REL_LOCATED, 1.0, Some(json!({"of": "desktop.window-header"})));
    e("desktop.window-button", "rel.right", REL_LOCATED, 0.9, Some(json!({"of": "desktop.window-header"})));
    for id in [
        "desktop.window-button.close",
        "desktop.window-button.maximize",
        "desktop.window-button.minimize",
        "desktop.window-button.shade",
    ] {
        e(id, "desktop.window-button", REL_IS_A, 0.95, None);
        e(id, C_ABSTRACT_ACT_CLICK, REL_AFFORDS, 1.0, None);
    }
    e("desktop.window-button.shade", "rel.right", REL_LOCATED, 0.6, Some(json!({"of": "desktop.window-header"})));
    e("desktop.window-button.close", "rel.right-end", REL_LOCATED, 0.9, Some(json!({"of": "desktop.window-header"})));
    e("desktop.window-button.maximize", "rel.right", REL_LOCATED, 0.8, Some(json!({"of": "desktop.window-header"})));
    e("desktop.window-button.minimize", "rel.right", REL_LOCATED, 0.7, Some(json!({"of": "desktop.window-header"})));

    e(C_APPLICATIONS_BUTTON, C_PANEL_BUTTON, REL_IS_A, 0.98, None);
    e(C_APPLICATIONS_BUTTON, C_LABEL, REL_REQUIRES, 0.7, Some(json!({"optional": true, "where": json!({"glyphs": 5})})));
    e(C_APPLICATIONS_BUTTON, C_ICON, REL_HAS_PART, 0.6, Some(json!({"optional": true})));
    e(C_APPLICATIONS_BUTTON, "rel.left-end", REL_LOCATED, 0.8, Some(json!({"of": C_PANEL})));
    e(C_APPLICATIONS_BUTTON, "rel.left-end", REL_LOCATED, 0.9, Some(json!({"of": C_PANEL, "de": ["kde", "xfce", "mate", "cinnamon"], "scope": "de"})));
    e(C_APPLICATIONS_BUTTON, "act.open", REL_AFFORDS, 0.95, None);

    // ---- Environment beliefs (fluid) ----------------------------------------
    add(C_COMMON_SHAPE, "most common shape", "the geometric form most often seen on this desktop; learned from observation", KIND_ENV, &[prior(0.5), fpr(0.5), hidden()]);
    e(C_COMMON_SHAPE, "geo.rectangle", REL_IS, 0.85, None);
    e(C_COMMON_SHAPE, "geo.square", REL_IS, 0.1, None);
    e(C_COMMON_SHAPE, "geo.ring", REL_IS, 0.05, None);
    add("env.panel-position", "usual panel position", "where panels are on this desktop; learned from observation", KIND_ENV, &[prior(0.5), fpr(0.5), hidden()]);
    for pos in ["top", "bottom", "left", "right"] {
        let p = match pos {
            "top" => 0.8,
            "bottom" => 0.4,
            "left" => 0.05,
            "right" => 0.05,
            _ => 0.0,
        };
        e("env.panel-position", &format!("rel.{pos}"), REL_IS, p, None);
    }

    seed_desktop_world(&g);
    seed_reaching_what_is_not_on_screen(&g);
    seed_more_of_the_world(&g);
    seed_the_world(&g);
    seed_the_world2(&g);
    seed_the_world3(&g);
    seed_the_world4(&g);
    seed_the_world5(&g);
    seed_the_world6(&g);
    seed_the_world7(&g);
    seed_functions_and_states(&g);
    seed_calculator_functions(&g);
    seed_entropy_and_structure(&g);
    seed_privacy(&g);
    seed_browser_and_web(&g);
    seed_common_desktop(&g);
    seed_file_manager(&g);
    seed_terminal_filesystem(&g);
    seed_archives(&g);
    seed_program_downloads(&g);
    seed_layers(&g);
    seed_integrity(&g);
    seed_window_placement(&g);
    seed_image_editor(&g);
    seed_root_refusals(&g);
    seed_terminal_programs(&g);
    seed_neovim(&g);

    // The window manager's list names every running program, minimized ones
    // included: each program knows it as a prober of its own.
    for c in g.concepts() {
        if c.id == "program" || g.is_a(&c.id, "program") {
            with_concept(&g, &c.id, |c| c.probers.push("x11.windows".into()));
        }
    }
    // Every program of the world ("app.calculator", "app.vlc"…) is something
    // one asks for by name, like the desktop's own programs: a duplicate of a
    // desktop program under another id (app.calculator / desktop.calculator)
    // must not be the one that is not taskable, or "open calculator" is
    // dissolved into "open program" by way of the non-taskable twin.
    for c in g.concepts() {
        if c.id.starts_with("app.") {
            with_concept(&g, &c.id, |c| c.taskable = true);
        }
    }
    let pairs: [(&str, &str); 16] = [
        ("app.calculator", "desktop.calculator"),
        // A named program that does the desktop's job is a kind of that job:
        // Firefox is a web browser. A request naming the program ("open
        // firefox") resolves to it — more specific than the job — while a
        // request naming the job ("open a browser") stays the job.
        ("app.firefox", "desktop.web-browser"),
        ("app.chromium", "desktop.web-browser"),
        ("app.google-chrome", "desktop.web-browser"),
        ("app.epiphany", "desktop.web-browser"),
        ("app.falkon", "desktop.web-browser"),
        // The media players are video players; "open vlc" is VLC itself (not
        // the generic kind, which would install whichever player happened to
        // be first), while "open a video player" stays the kind.
        ("app.vlc", "desktop.video-player"),
        ("app.mpv", "desktop.video-player"),
        ("app.totem", "desktop.video-player"),
        ("app.rhythmbox", "desktop.music-player"),
        ("app.spotify", "desktop.music-player"),
        ("app.ristretto", "desktop.image-viewer"),
        ("app.gwenview", "desktop.image-viewer"),
        ("app.eog", "desktop.image-viewer"),
        ("app.file-roller", "desktop.archive-manager"),
        ("app.ark", "desktop.archive-manager"),
    ];
    for &(a, b) in &pairs {
        if g.concept(a).is_some() && g.concept(b).is_some() && a != b {
            add_edge(&g, a, b, REL_IS_A, 0.95, None);
        }
    }
    // After every world is seeded (a group re-creates its concepts): the
    // workspace switcher is read on every full look — it is always there.
    if has(&g, "de.workspace-switcher") {
        with_concept(&g, "de.workspace-switcher", |c| {
            c.probers = vec!["pixel.pager".into()];
            c.salient = true;
        });
        // A workspace switcher is its cells: without them it is not one (a
        // panel button with an icon is not a switcher). "count: -1" (many)
        // made the part optional; here it is what defines the thing.
        map_edges_out(&g, "de.workspace-switcher", REL_HAS_PART, |e| {
            if e.to == "workspace" {
                e.optional = false;
            }
        });
        // A control in the panel, not a desktop environment (the group's
        // default parent gave it the whole desktop's parts to require).
        g.remove_edge("de.workspace-switcher", "desktop-environment", REL_IS_A);
        if has(&g, C_PANEL_BUTTON) {
            add_edge(
                &g,
                "de.workspace-switcher",
                C_PANEL_BUTTON,
                REL_IS_A,
                0.9,
                None,
            );
        }
    }
    // Each cell of the switcher is a workspace on screen (the same prober
    // names them), so the cells are among the things the view labels.
    if has(&g, "workspace") {
        with_concept(&g, "workspace", |c| {
            c.probers = vec!["pixel.pager".into()];
            c.salient = true;
        });
    }
    g
}

/// seedMoreOfTheWorld adds the rest of what a desktop is made of and what
/// can be done with it — more of the vocabulary a request may use, each
/// thing defined by its relations and the ways that reach it (keys are the
/// common bindings of Linux desktops; the engine verifies what they do).
fn seed_more_of_the_world(g: &Graph) {
    let add = |id: &str, name: &str, desc: &str, kind: &str, opts: &[ConceptOpt]| {
        add_concept(g, id, name, desc, kind, opts);
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };

    // ---- Actions done with the keyboard --------------------------------------
    let keys = [
        ("act.copy", "copy", "copy", "c", "ctrl", "", "put the selection on the clipboard"),
        ("act.paste", "paste", "paste", "v", "ctrl", "", "put the clipboard's content where the caret is"),
        ("act.cut", "cut", "cut", "x", "ctrl", "", "remove the selection and put it on the clipboard"),
        ("act.undo", "undo", "undo", "z", "ctrl", "", "take back the last change"),
        ("act.redo", "redo", "redo", "y", "ctrl", "", "do again what was undone"),
        ("act.save", "save", "save", "s", "ctrl", "", "write the file as it is"),
        ("act.find", "find", "find,search,locate,look for,where is", "f", "ctrl", "", "look for text or files"),
        ("act.select-all", "select all", "select all", "a", "ctrl", "", "select everything"),
        ("act.new-tab", "new tab", "new tab", "t", "ctrl", "desktop.window", "open a new tab"),
        ("act.close-tab", "close tab", "close tab", "w", "ctrl", "desktop.window", "close the current tab"),
        ("act.zoom-in", "zoom in", "zoom in", "plus", "ctrl", "desktop.window", "show things larger"),
        ("act.zoom-out", "zoom out", "zoom out", "minus", "ctrl", "desktop.window", "show things smaller"),
        ("act.fullscreen", "fullscreen", "fullscreen", "f11", "", "desktop.window", "fill the screen with the window"),
        ("act.refresh", "refresh", "refresh,reload", "f5", "", "desktop.window", "show the current content again"),
        ("act.rename", "rename", "rename", "f2", "", "file", "give the file another name"),
        ("act.delete", "delete", "delete,remove", "delete", "", "file", "remove the file"),
        ("act.back", "back", "back", "left", "alt", "desktop.window", "go back to the previous place"),
        ("act.forward", "forward", "forward", "right", "alt", "desktop.window", "go forward again"),
        ("act.properties", "properties", "properties", "return", "alt", "file", "show the file's properties"),
        ("act.switch-window", "switch window", "switch window,switch app,alt tab", "tab", "alt", "desktop", "bring the next window to the front"),
        ("act.show-desktop", "show desktop", "show desktop", "d", "super", "desktop", "hide all windows"),
        ("act.lock", "lock screen", "lock screen,lock", "l", "super", "desktop", "lock the session"),
        ("act.screenshot", "screenshot", "screenshot", "printscreen", "", "desktop", "take a picture of the screen"),
    ];
    for &(id, name, alias, key, mods, scope, note) in &keys {
        let mut al = vec![name.to_string()];
        for a in split_comma(alias) {
            if !a.is_empty() && !list_contains(&al, a) {
                al.push(a.to_string());
            }
        }
        add(id, name, note, KIND_ACTION, &[aliases(&al)]);
        e(id, "action", REL_IS_A, 1.0, None);
        let key_spec = if mods.is_empty() {
            key.to_string()
        } else {
            format!("{mods}+{key}")
        };
        let mut meta = json!({"key": key_spec, "note": note});
        if !scope.is_empty() {
            meta["scope"] = json!(scope);
        }
        e(id, "act.key", REL_MEANS, 0.9, Some(meta));
    }
    e("act.switch-window", "act.key", REL_MEANS, 0.9, Some(json!({"scope": "", "key": "alt+tab", "note": "the desktop's window switcher"})));
    e("desktop.window", "act.switch-window", REL_AFFORDS, 0.7, None);
    e("desktop", "act.show-desktop", REL_AFFORDS, 0.6, None);
    e("desktop", "act.lock", REL_AFFORDS, 0.7, None);
    e("desktop", "act.screenshot", REL_AFFORDS, 0.9, None);
    e("file", "act.rename", REL_AFFORDS, 0.8, None);
    e("file", "act.delete", REL_AFFORDS, 0.8, None);
    e("file", "act.properties", REL_AFFORDS, 0.7, None);
    e("file", "act.copy", REL_AFFORDS, 0.8, None);
    e("file", "act.paste", REL_AFFORDS, 0.7, None);
    e("desktop.text-field", "act.copy", REL_AFFORDS, 0.7, None);
    e("desktop.text-field", "act.paste", REL_AFFORDS, 0.7, None);
    e("desktop.text-field", "act.select-all", REL_AFFORDS, 0.8, None);
    e("desktop.text-field", "act.undo", REL_AFFORDS, 0.6, None);
    // Programs that show documents offer the document actions.
    // Programs that show documents offer the document actions.
    for id in [
        "desktop.text-editor",
        "desktop.web-browser",
        "desktop.file-manager",
    ] {
        e(id, "act.zoom-in", REL_AFFORDS, 0.6, None);
        e(id, "act.zoom-out", REL_AFFORDS, 0.6, None);
        e(id, "act.find", REL_AFFORDS, 0.7, None);
        e(id, "act.fullscreen", REL_AFFORDS, 0.5, None);
    }
    e("desktop.web-browser", "act.new-tab", REL_AFFORDS, 0.9, None);
    e("desktop.web-browser", "act.close-tab", REL_AFFORDS, 0.9, None);
    e("desktop.web-browser", "act.refresh", REL_AFFORDS, 0.9, None);
    e("desktop.web-browser", "act.back", REL_AFFORDS, 0.8, None);
    e("desktop.web-browser", "act.forward", REL_AFFORDS, 0.8, None);
    e("desktop.text-editor", "act.save", REL_AFFORDS, 0.9, None);
    e("desktop.text-editor", "act.save-as", REL_AFFORDS, 0.9, None);
    e("desktop.text-editor", "act.undo", REL_AFFORDS, 0.9, None);
    e("desktop.text-editor", "act.redo", REL_AFFORDS, 0.8, None);
    // Saving under another name: the editor's own Save As dialog (Ctrl+Shift+S;
    // a document with no file yet opens the same dialog from Ctrl+S).
    e("act.save-as", "act.key", REL_MEANS, 0.9, Some(json!({"key": "ctrl+shift+s", "note": "save the file under another name"})));
    // Clipboard and selection: what copy and paste move around.
    add("clipboard", "clipboard", "where copied text and files wait to be pasted", KIND_SOFTWARE, &[aliases(["clipboard"]), taskable()]);
    e("clipboard", "information", REL_IS_A, 0.9, None);
    e("act.copy", "clipboard", REL_CAUSES, 0.9, None);
    add("selection", "selection", "the part of the content marked for the next action", KIND_ABSTRACT, &[aliases(["selection", "selected text"])]);
    e("selection", "state.selected", REL_IS_A, 0.9, None);
    e("act.select-all", "selection", REL_CAUSES, 0.9, None);
    e("act.copy", "selection", REL_REQUIRES, 0.7, None);

    // ---- Parts of windows and dialogs ------------------------------------------

    // ---- Parts of windows and dialogs ------------------------------------------
    let parts = [
        ("desktop.toolbar", "toolbar", "toolbar,tool bar", "a row of buttons at the top of a window"),
        ("desktop.sidebar", "sidebar", "sidebar,side pane,places pane", "a column at the side of a window listing places or sections"),
        ("desktop.status-bar", "status bar", "status bar,statusbar", "a line at the bottom of a window telling counts and states"),
        ("desktop.scrollbar", "scrollbar", "scrollbar,scroll bar", "a strip at the edge of an area that moves the view along it"),
        ("desktop.progress-bar", "progress bar", "progress bar", "a bar that fills as work proceeds"),
        ("desktop.tooltip", "tooltip", "tooltip,hint", "a small label that appears under the cursor naming what it is on"),
        ("desktop.notification", "notification", "notification,popup message,toast", "a message the desktop shows for a moment at a screen edge"),
        ("desktop.taskbar", "taskbar", "taskbar,window list,window buttons", "the part of the panel holding a button for each open window"),
        ("desktop.system-tray", "system tray", "system tray,tray,systray", "the part of the panel holding small status icons"),
        ("desktop.tab", "tab", "tab", "one of several pages a window shows one at a time, switched by its label"),
        ("desktop.checkbox", "checkbox", "checkbox,check box", "a small box that is either ticked or not"),
        ("desktop.radio-button", "radio button", "radio button", "one of a group of small round buttons, only one chosen"),
        ("desktop.slider", "slider", "slider", "a handle moved along a track to set an amount"),
        ("desktop.switch", "switch", "switch,toggle", "a control that is either on or off"),
        ("desktop.combo-box", "combo box", "combo box,dropdown list,select", "a field showing one choice of a list that opens below it"),
        ("desktop.list", "list", "list", "a column of rows, one item each"),
        ("desktop.table", "table", "table,grid", "rows and columns of cells"),
        ("desktop.link", "link", "link,hyperlink", "text that opens something when clicked"),
        ("desktop.address-bar", "address bar", "address bar,location bar,path bar,url bar", "a field showing where the window is: a path or a web address"),
        ("desktop.caret", "caret", "caret,text cursor,insertion point", "the blinking mark where typed text goes"),
        ("desktop.separator", "separator", "separator,divider", "a line that separates sections"),
    ];
    for &(id, name, alias, desc) in &parts {
        let mut al = vec![name.to_string()];
        for a in split_comma(alias) {
            if !a.is_empty() && !list_contains(&al, a) {
                al.push(a.to_string());
            }
        }
        add(id, name, desc, KIND_DESKTOP, &[aliases(&al), taskable()]);
        e(id, "not-physical", REL_IS_A, 1.0, None);
        e(id, "image", REL_REQUIRES, 0.9, None);
    }
    for id in [
        "desktop.toolbar",
        "desktop.sidebar",
        "desktop.status-bar",
        "desktop.address-bar",
        "desktop.taskbar",
        "desktop.system-tray",
    ] {
        // Most windows have only some of these: their absence says nothing.
        e(
            "desktop.window",
            id,
            REL_HAS_PART,
            0.3,
            Some(json!({"optional": true})),
        );
    }
    e("desktop.taskbar", "desktop.panel-button", REL_IS_A, 0.8, None);
    e("desktop.taskbar", "desktop.window", REL_REPRESENTS, 0.9, Some(json!({"note": "each button stands for an open window"})));
    e("desktop.taskbar", "act.click", REL_AFFORDS, 0.9, None);
    e("desktop.taskbar", "act.switch-window", REL_AFFORDS, 0.8, None);
    e("desktop.tab", C_LABEL, REL_IS_A, 0.7, None);
    e("desktop.tab", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.tab", "desktop.window", REL_HAS_PART, 0.5, Some(json!({"optional": true, "note": "a tab shows a page of the window"})));
    e("desktop.link", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.checkbox", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.radio-button", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.switch", "act.click", REL_AFFORDS, 0.95, None);
    e("desktop.combo-box", "act.click", REL_AFFORDS, 0.9, None);
    e("desktop.combo-box", "desktop.dropdown", REL_EXPECT, 0.8, Some(json!({"after": [C_ABSTRACT_ACT_CLICK], "minMs": 100, "maxMs": 1500, "spatial": "rel.below"})));
    e("desktop.slider", "act.drag", REL_AFFORDS, 0.9, None);
    e("desktop.scrollbar", "act.drag", REL_AFFORDS, 0.9, None);
    e("desktop.scrollbar", "act.scroll", REL_AFFORDS, 0.8, None);
    e("desktop.tooltip", "desktop.label", REL_IS_A, 0.8, None);
    e("desktop.tooltip", "act.move", REL_EXPECT, 0.0, None);
    for cid in [
        "desktop.launcher",
        "desktop.panel-button",
        "desktop.icon",
        "desktop.button",
        "desktop.window-button",
    ] {
        e(cid, "desktop.tooltip", REL_EXPECT, 0.6, Some(json!({"after": ["act.move"], "minMs": 300, "maxMs": 2500, "spatial": "rel.near", "note": "resting on it shows its name"})));
    }
    e("desktop.notification", "desktop.dialog", REL_IS_A, 0.6, None);
    e("desktop.address-bar", "desktop.text-field", REL_IS_A, 0.8, None);
    e("desktop.web-browser", "desktop.address-bar", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("desktop.file-manager", "desktop.address-bar", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("desktop.file-manager", "desktop.sidebar", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("desktop.file-manager", "desktop.status-bar", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("desktop.file-manager", "desktop.list", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("desktop.terminal", "desktop.caret", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("desktop.text-field", "desktop.caret", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    // Context menu entries: the names the desktops use for the same things.

    // Context menu entries: the names the desktops use for the same things.
    let entries = [
        ("desktop.entry.open", "Open", "open", "desktop.context-menu"),
        ("desktop.entry.copy", "Copy", "copy", "desktop.context-menu"),
        ("desktop.entry.paste", "Paste", "paste", "desktop.context-menu"),
        ("desktop.entry.rename", "Rename", "rename", "desktop.context-menu"),
        ("desktop.entry.delete", "Delete", "delete,remove,move to trash", "desktop.context-menu"),
        ("desktop.entry.properties", "Properties", "properties", "desktop.context-menu"),
        ("desktop.entry.new-folder", "New Folder", "new folder,create folder", "desktop.context-menu"),
        ("desktop.entry.new-file", "New File", "new file,create document,create new", "desktop.context-menu"),
        ("desktop.entry.change-background", "Change Background", "change background,desktop settings,background settings,configure desktop,change wallpaper,configure desktop and wallpaper,desktop and wallpaper", "desktop.context-menu"),
        ("desktop.entry.refresh", "Refresh", "refresh,reload", "desktop.context-menu"),
        ("desktop.entry.exit", "Exit", "exit,quit,close", "desktop.context-menu"),
        ("desktop.entry.ok", "OK", "ok,apply,save", "desktop.dialog"),
        ("desktop.entry.cancel", "Cancel", "cancel", "desktop.dialog"),
    ];
    for &(id, name, alias, parent) in &entries {
        let mut al = vec![name.to_lowercase()];
        for a in split_comma(alias) {
            if !a.is_empty() && !list_contains(&al, a) {
                al.push(a.to_string());
            }
        }
        add(
            id,
            name,
            &format!("an entry of the {parent}'s menu, named as the desktop names it"),
            KIND_DESKTOP,
            &[passive(), aliases(&al)],
        );
        e(id, "desktop.menu-entry", REL_IS_A, 0.9, None);
        // A menu holds a few of the entries that exist: any one entry is
        // rarely there, so its absence says nothing against the menu.
        e(parent, id, REL_HAS_PART, 0.12, Some(json!({"optional": true})));
    }
    e("desktop.entry.change-background", "desktop.background-settings", REL_CAUSES, 0.9, None);
    e("desktop.entry.open", "act.open", REL_CAUSES, 0.9, None);
    e("desktop.entry.copy", "act.copy", REL_CAUSES, 0.9, None);
    e("desktop.entry.paste", "act.paste", REL_CAUSES, 0.9, None);
    e("desktop.entry.rename", "act.rename", REL_CAUSES, 0.9, None);
    e("desktop.entry.delete", "act.delete", REL_CAUSES, 0.9, None);
    e("desktop.entry.exit", "act.close", REL_CAUSES, 0.9, None);
    e("act.set", "act.right-click", REL_MEANS, 0.6, Some(json!({"scope": "background", "note": "the desktop's own menu has its settings"})));
    e("desktop.context-menu", "desktop.entry.change-background", REL_EXPECT, 0.7, Some(json!({"after": ["act.right-click"], "minMs": 100, "maxMs": 1500, "spatial": "rel.near"})));

    // ---- Files, their kinds, and the programs that show them -----------------

    // ---- Files, their kinds, and the programs that show them -----------------
    let kinds = [
        ("file.text", "text file", "text file,document,note,readme", "desktop.text-editor"),
        ("file.image", "image", "image,picture,photo,png,jpg,screenshot", "desktop.image-viewer"),
        ("file.video", "video", "video,movie,film,mp4,mkv", "desktop.video-player"),
        ("file.audio", "audio", "audio,music,song,mp3,sound", "desktop.music-player"),
        ("file.archive", "archive", "archive,zip,tar,tarball,gz,compressed file", "desktop.archive-manager"),
        ("file.executable", "executable", "executable,binary,program file,script", "desktop.terminal"),
    ];
    for &(id, name, alias, shown_by) in &kinds {
        let mut al = vec![name.to_string()];
        for a in split_comma(alias) {
            if !a.is_empty() && !list_contains(&al, a) {
                al.push(a.to_string());
            }
        }
        add(id, name, "a kind of file", KIND_SOFTWARE, &[aliases(&al), taskable()]);
        e(id, "file", REL_IS_A, 0.95, None);
        e(shown_by, id, REL_SHOWS, 0.9, None);
    }
    let programs: [(&str, &str, &str, &[(&str, f64, &str)]); 8] = [
        ("desktop.image-viewer", "image viewer", "image viewer,photo viewer,picture viewer", &[("ristretto", 0.7, "xfce"), ("eog", 0.7, "gnome"), ("gwenview", 0.7, "kde"), ("feh", 0.3, ""), ("xdg-open {file}", 0.4, "")]),
        ("desktop.video-player", "video player", "video player,movie player,media player,vlc,mpv", &[("vlc", 0.6, ""), ("mpv", 0.5, ""), ("parole", 0.5, "xfce"), ("totem", 0.4, "gnome"), ("haruna", 0.4, "kde")]),
        ("desktop.music-player", "music player", "music player,audio player,spotify,rhythmbox", &[("rhythmbox", 0.5, "gnome"), ("audacious", 0.4, ""), ("elisa", 0.4, "kde"), ("spotify", 0.4, "")]),
        ("desktop.archive-manager", "archive manager", "archive manager,zip tool,file roller,extract", &[("xarchiver", 0.6, "xfce"), ("file-roller", 0.6, "gnome"), ("ark", 0.6, "kde"), ("engrampa", 0.5, "mate")]),
        ("desktop.calculator", "calculator", "calculator,calc", &[("gnome-calculator", 0.6, ""), ("kcalc", 0.5, "kde"), ("galculator", 0.4, "xfce"), ("xcalc", 0.4, "")]),
        ("desktop.calendar", "calendar", "calendar", &[("gnome-calendar", 0.6, "gnome"), ("kalendar", 0.4, "kde"), ("orage", 0.4, "xfce")]),
        ("desktop.system-monitor", "system monitor", "system monitor,task manager,process viewer,resource usage", &[("gnome-system-monitor", 0.6, "gnome"), ("plasma-systemmonitor", 0.5, "kde"), ("xfce4-taskmanager", 0.6, "xfce")]),
        ("desktop.software", "software center", "software center,software manager,package manager,app store,install software", &[("gnome-software", 0.6, "gnome"), ("plasma-discover", 0.6, "kde"), ("synaptic", 0.4, "")]),
    ];
    for &(id, name, alias, cmds) in &programs {
        let mut al = vec![name.to_string()];
        for a in split_comma(alias) {
            if !a.is_empty() && !list_contains(&al, a) {
                al.push(a.to_string());
            }
        }
        add(
            id,
            name,
            "a program of the desktop",
            KIND_SOFTWARE,
            &[
                aliases(&al),
                taskable(),
                fpr(0.05),
                probes(["pixel.prototype", "pixel.letters"]),
            ],
        );
        e(id, "program", REL_IS_A, 0.95, None);
        e(id, "desktop.window", REL_EXPECT, 0.8, Some(json!({"after": ["act.open"], "minMs": 300, "maxMs": 8000})));
        e(id, "program", REL_HAS_PART, 0.9, Some(json!({"note": "it consists of the program that runs it"})));
        for &(cmd, p, req) in cmds {
            if cmd.contains("{file}") {
                continue;
            }
            // The program's own names name the thing it does: "thunar" is the
            // file manager, "galculator" the calculator — both ways.
            let bin = command_binary(cmd);
            if !bin.is_empty()
                && !bin.contains(['{', '}', ' '])
                && !list_contains(&al, &bin)
                && !g.alias_taken(&bin)
            {
                al.push(bin.clone());
                with_concept(g, id, |c| c.aliases.push(bin.clone()));
            }
            let mut meta = json!({"cmd": cmd});
            if !req.is_empty() {
                meta["requires"] = json!(req);
            }
            e(id, "command", REL_DONE_BY, p, Some(meta));
        }
    }
    // ---- Generic structure of an interactive screen: a window holds elements
    // of two families — ones that act when clicked, and ones that only show.
    // Everything more specific (buttons, displays, fields) refines one of these.
    add("desktop.actionable", "actionable element", "an element of a screen that acts when it is clicked", KIND_DESKTOP, &[aliases(["actionable", "clickable element"]), salient()]);
    e("desktop.actionable", "act.click", REL_AFFORDS, 0.9, None);
    add("desktop.read-only", "read-only element", "an element of a screen that only shows values: it is read, never clicked", KIND_DESKTOP, &[aliases(["read-only"]), salient()]);
    e("desktop.read-only", "not-clickable", REL_IS_A, 0.9, None);
    e(C_WINDOW, "desktop.actionable", REL_HAS_PART, 0.5, Some(json!({"optional": true, "count": -1})));
    e(C_WINDOW, "desktop.read-only", REL_HAS_PART, 0.6, Some(json!({"optional": true, "count": -1})));

    // ---- A calculator, fully structured --------------------------------
    // display on top (read-only), number pad below (actionable): the pad is a
    // grid of digit buttons 7-8-9 / 4-5-6 / 1-2-3 / 0 with an operation
    // column to their right — so "press 5" names a button by kind and place
    // even before a glyph with a 5 is recognized: it is where 4 ends and 6
    // begins, under 8, above 2.
    add("desktop.display-area", "display", "an area that only shows values: it is read, never clicked", KIND_DESKTOP, &[aliases(["display", "screen", "readout", "read-only"]), salient()]);
    e("desktop.display-area", "desktop.read-only", REL_IS_A, 0.95, None);
    e("desktop.display-area", "desktop.label", REL_SHOWS, 0.8, None);
    add("desktop.press-button", "button", "a small area that acts when clicked", KIND_DESKTOP, &[aliases(["button", "clickable"]), salient()]);
    e("desktop.press-button", "desktop.actionable", REL_IS_A, 0.95, None);
    e("desktop.press-button", "act.click", REL_AFFORDS, 0.95, None);
    add("desktop.button-group", "button group", "several buttons laid out together in rows or a column", KIND_DESKTOP, &[aliases(["button group", "button row"]), salient()]);
    add("desktop.number-pad", "number pad", "the grid of digit buttons with its operation column", KIND_DESKTOP, &[aliases(["number pad", "keypad", "numpad", "digit pad"]), salient()]);
    e("desktop.number-pad", "desktop.button-group", REL_IS_A, 0.9, None);
    // The calculator is made of the general window — not a special "calculator
    // window" concept: a window whose upper part is a display and whose lower
    // part is the number pad. The pad is made of buttons (generic); each digit
    // button is a button — a primitive geometry form, a rectangle — that
    // shows a digit, and the glyph hangs below it down to the prober that
    // reads it and the entropy validator that confirms it (seed_entropy.go).
    e("desktop.calculator", C_WINDOW, REL_HAS_PART, 0.9, Some(json!({"note": "the window the calculator is shown in: display above, number pad below", "visual root": true})));
    // The calculator's display is its own part: the upper share of its window,
    // above the number pad — where its state (the number it holds) shows.
    add("calc.display", "calculator display", "the calculator's display: the upper part of its window, above the number pad, where the number it holds shows", KIND_DESKTOP, &[aliases(["calculator display", "calc display", "display of the calculator", "readout"]), salient()]);
    e("calc.display", "desktop.display-area", REL_IS_A, 0.95, None);
    e("desktop.calculator", "calc.display", REL_HAS_PART, 0.95, Some(json!({"spatial": "rel.top", "share": 0.42, "note": "the upper share of the calculator's window, down to the number pad"})));
    e("calc.display", "desktop.number-pad", REL_LOCATED, 0.9, Some(json!({"spatial": "rel.above"})));
    e("desktop.calculator", "ui.menu-bar", REL_HAS_PART, 0.8, Some(json!({"spatial": "rel.top", "optional": true, "note": "File, Edit, View…: the row of menus under the header"})));
    e("ui.menu-bar", "calc.display", REL_LOCATED, 0.8, Some(json!({"spatial": "rel.above"})));
    e("calc.display", "calc.state", REL_SHOWS, 0.9, None);
    with_concept(g, "calc.display", |c| {
        c.probers = vec!["pixel.calculator-parts".into(), "pixel.letters".into()];
    });
    e("desktop.calculator", "desktop.display-area", REL_HAS_PART, 0.9, Some(json!({"spatial": "rel.above"})));
    e("desktop.calculator", "desktop.number-pad", REL_HAS_PART, 0.9, Some(json!({"spatial": "rel.below"})));
    e("desktop.display-area", "desktop.number-pad", REL_LOCATED, 0.9, Some(json!({"spatial": "rel.above"})));
    e("desktop.calculator", C_WINDOW, REL_EXPECT, 0.85, Some(json!({"after": ["act.open"], "minMs": 300, "maxMs": 8000})));
    let digit_word = |d: i32| match d {
        0 => "zero",
        1 => "one",
        2 => "two",
        3 => "three",
        4 => "four",
        5 => "five",
        6 => "six",
        7 => "seven",
        8 => "eight",
        9 => "nine",
        _ => "",
    };
    let digits = [7, 8, 9, 4, 5, 6, 1, 2, 3, 0];
    for d in digits {
        let id = format!("desktop.button-digit-{d}");
        add(
            &id,
            &format!("digit {d} button"),
            &format!("the {d} button of a number pad; a simple calculator always has it"),
            KIND_DESKTOP,
            &[
                aliases([d.to_string(), digit_word(d).to_string()]),
                salient(),
                probes(["pixel.letters"]),
            ],
        );
        e("desktop.number-pad", &id, REL_HAS_PART, 0.9, None);
        e(&id, "desktop.press-button", REL_IS_A, 0.95, None);
        e(&id, "act.click", REL_AFFORDS, 0.95, None);
        e(
            &id,
            "desktop.label",
            REL_SHOWS,
            0.85,
            Some(json!({"text": d.to_string()})),
        );
        // Pressing a digit shows in the calculator's display: what changes is
        // the window the button is in, not merely "the screen" (clicking a
        // digit look-alike in the panel changes the screen too).
        // The display is the calculator's state: after the key, its text holds
        // the key's digit — "want" is what the engine reads the display for.
        e(
            &id,
            "calc.display",
            REL_EXPECT,
            0.8,
            Some(json!({"after": ["act.click", "act.key"], "spatial": "content-changed", "want": d.to_string(), "minMs": 80, "maxMs": 900, "note": "the calculator's display shows the digit"})),
        );
    }
    // The pad's layout: right-of inside a row, below between rows.
    let rows: [&[i32]; 4] = [&[7, 8, 9], &[4, 5, 6], &[1, 2, 3], &[0]];
    for row in rows {
        for i in 1..row.len() {
            let a = format!("desktop.button-digit-{}", row[i - 1]);
            let b2 = format!("desktop.button-digit-{}", row[i]);
            // The pad's layout supports a reading (a 4 has a 7 above it), it
            // does not make the button: a digit read on its label is that digit
            // whether or not its neighbours are made out.
            e(
                &b2,
                &a,
                REL_LOCATED,
                0.85,
                Some(json!({"spatial": "rel.right", "optional": true})),
            );
        }
    }
    for r in 1..rows.len() {
        for c in 0..rows[r].len() {
            if c < rows[r - 1].len() {
                let a = format!("desktop.button-digit-{}", rows[r - 1][c]);
                let b2 = format!("desktop.button-digit-{}", rows[r][c]);
                e(
                    &b2,
                    &a,
                    REL_LOCATED,
                    0.85,
                    Some(json!({"spatial": "rel.below", "optional": true})),
                );
            }
        }
    }
    // The operation column, right of the digits, stacked.
    let ops = ["clear", "plus", "minus", "multiply", "divide", "equals"];
    for (i, o) in ops.iter().enumerate() {
        let id = format!("desktop.button-op-{o}");
        let name = match *o {
            "plus" => "plus",
            "minus" => "minus",
            "multiply" => "multiply",
            "divide" => "divide",
            "equals" => "equals",
            "clear" => "clear",
            _ => "",
        };
        let symbols: &[&str] = match *o {
            "clear" => &["C", "AC", "clear"],
            "plus" => &["+", "plus", "add"],
            "minus" => &["-", "−", "minus", "subtract"],
            "multiply" => &["*", "×", "x", "multiply", "times"],
            "divide" => &["/", "÷", "divide", "over"],
            "equals" => &["=", "equals"],
            _ => &[],
        };
        add(
            &id,
            &format!("{name} button"),
            &format!("a calculator operation button: {name}"),
            KIND_DESKTOP,
            &[aliases(symbols), salient(), probes(["pixel.letters"])],
        );
        e(
            "desktop.number-pad",
            &id,
            REL_HAS_PART,
            0.7,
            Some(json!({"optional": true})),
        );
        e(&id, "desktop.press-button", REL_IS_A, 0.95, None);
        e(&id, "act.click", REL_AFFORDS, 0.95, None);
        e(
            &id,
            "desktop.label",
            REL_SHOWS,
            0.8,
            Some(json!({"text": (["C", "+", "-", "*", "/", "="])[i].to_string()})),
        );
        // An operation key's effect on the display: clearing changes it; the
        // others hold the number until the next digit — the display must then
        // still read a number (nothing broke), which is all a look can tell.
        e(
            &id,
            "calc.display",
            REL_EXPECT,
            0.75,
            Some(json!({"after": ["act.click", "act.key"], "spatial": "content-changed", "want": "", "mayHold": true, "minMs": 80, "maxMs": 900, "note": "the display after an operation key: changed (clear) or still the number it held"})),
        );
        if i == 0 {
            e(
                &id,
                "desktop.button-digit-9",
                REL_LOCATED,
                0.8,
                Some(json!({"spatial": "rel.right", "optional": true})),
            );
        } else {
            let p = format!("desktop.button-op-{}", ops[i - 1]);
            e(
                &id,
                &p,
                REL_LOCATED,
                0.85,
                Some(json!({"spatial": "rel.below"})),
            );
        }
    }
    add("desktop.prompt", "prompt", "the line in a terminal that waits for a command", KIND_DESKTOP, &[aliases(["prompt", "command prompt"])]);
    e("desktop.prompt", "desktop.label", REL_IS_A, 0.8, None);
    e("desktop.terminal", "desktop.prompt", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("desktop.terminal", "act.type", REL_AFFORDS, 0.95, None);
    add("desktop.output", "output", "what a program printed in the terminal", KIND_SOFTWARE, &[aliases(["output", "command output", "result"])]);
    e("desktop.output", "information", REL_IS_A, 0.9, None);
    e("desktop.terminal", "desktop.output", REL_SHOWS, 0.9, None);
    e("command", "act.run", REL_AFFORDS, 0.95, None);
    e("command", "desktop.terminal", REL_REQUIRES, 0.5, Some(json!({"optional": true, "note": "a command runs in a terminal or a run dialog"})));
    // Window states a request may name.
    add("state.fullscreen", "fullscreen", "filling the whole screen", KIND_ABSTRACT, &[hidden(), aliases(["fullscreen"])]);
    e("state.fullscreen", "state", REL_IS_A, 0.95, None);
    add("state.tiled", "tiled", "placed beside another window, half the screen", KIND_ABSTRACT, &[hidden(), aliases(["tiled"])]);
    e("state.tiled", "state", REL_IS_A, 0.95, None);
    e("desktop.window", "state.fullscreen", REL_HAS_STATE, 0.2, None);
    e("desktop.window", "state.tiled", REL_HAS_STATE, 0.15, None);
    e("act.fullscreen", "state.fullscreen", REL_CAUSES, 0.9, None);
    // Sessions: logging out, restarting and powering off exist as concepts
    // but no way reaches them — they need a person's confirmation.
    // Sessions: logging out, restarting and powering off exist as concepts
    // but no way reaches them — they need a person's confirmation.
    for &(id, name, alias) in &[
        ("act.logout", "log out", "log out,logout,sign out"),
        ("act.restart", "restart", "restart,reboot"),
        (
            "act.shutdown",
            "shut down",
            "shut down,shutdown,power off,poweroff",
        ),
    ] {
        let mut al = vec![name.to_string()];
        for a in split_comma(alias) {
            if !a.is_empty() && !list_contains(&al, a) {
                al.push(a.to_string());
            }
        }
        add(
            id,
            name,
            "ends the session; only a person may confirm it",
            KIND_ACTION,
            &[aliases(&al)],
        );
        e(id, "action", REL_IS_A, 1.0, None);
    }
    e("desktop", "act.logout", REL_AFFORDS, 0.6, None);
    add("workspace", "workspace", "one of several virtual desktops, each with its own windows", KIND_DESKTOP, &[aliases(["workspace", "virtual desktop", "desktop space"]), taskable()]);
    // What one does with a workspace: go to another one. Its number (1-based)
    // names it; "another"/"next" is the one after the current.
    e("workspace", "act.switch-workspace", REL_AFFORDS, 0.95, None);
    // The switcher in the panel: a row of cells, one per workspace; the cell
    // of a workspace is clicked to go there (pixel.pager reads the cells).
    e("desktop.panel", "de.workspace-switcher", REL_HAS_PART, 0.6, Some(json!({"optional": true})));
    e("de.workspace-switcher", "workspace", REL_HAS_PART, 0.9, Some(json!({"count": -1, "note": "one cell per workspace, the current one shaded"})));
    e("de.workspace-switcher", "act.switch-workspace", REL_AFFORDS, 0.9, None);
    e("act.switch-workspace", "act.click", REL_MEANS, 0.9, Some(json!({"scope": "workspace", "target": "workspace", "note": "click the cell of the workspace to go to"})));
    e("act.switch-workspace", "command", REL_DONE_BY, 0.9, Some(json!({"cmd": "wmctrl -s {n} 2>/dev/null || xdotool set_desktop {n}", "note": "the window manager is told which desktop to show (0-based)"})));
    e("act.switch-workspace", "act.key", REL_MEANS, 0.6, Some(json!({"key": "ctrl+alt+right", "note": "Xfce's shortcut for the next workspace; left for the previous one"})));
    e("workspace", "state.current", REL_EXPECT, 0.8, Some(json!({"after": ["act.switch-workspace"], "minMs": 100, "maxMs": 2000, "spatial": "desktop-current", "note": "the window manager's current desktop is another one"})));
    e("workspace", "not-physical", REL_IS_A, 1.0, None);
    e("desktop-environment", "workspace", REL_HAS_PART, 0.7, Some(json!({"optional": true, "count": -1})));
    e("desktop.window", "rel.inside", REL_LOCATED, 0.8, Some(json!({"of": "workspace", "optional": true})));
    e("act.switch-window", "workspace", REL_REQUIRES, 0.0, None);
    add("keyboard", "keyboard", "the device that types; its keys name shortcuts", KIND_DESKTOP, &[aliases(["keyboard"])]);
    e("keyboard", "physical", REL_IS_A, 1.0, None);
    e("act.key", "keyboard", REL_USES, 0.95, None);
    add("shortcut", "shortcut", "a key combination that does something directly", KIND_DESKTOP, &[aliases(["shortcut", "hotkey", "key combination", "keybinding"])]);
    e("shortcut", "information", REL_IS_A, 0.9, None);
    e("act.key", "shortcut", REL_USES, 0.9, None);
}

/// seedReachingWhatIsNotOnScreen adds what the concept space knows about
/// reaching things that are not on screen yet, none of it specific to a
/// desktop: programs are named in the applications menu, which the
/// applications button opens; a command can be typed where the desktop runs
/// commands (its run dialog, opened with a key the desktop binds); a program
/// or a property is set by a command (a list of candidates, ordered by how
/// likely each is on this machine — learned from outcomes); windows are
/// moved by dragging their header; the desktop environment is recognized and
/// commands may depend on it.
fn seed_reaching_what_is_not_on_screen(g: &Graph) {
    let add = |id: &str, name: &str, desc: &str, kind: &str, opts: &[ConceptOpt]| {
        add_concept(g, id, name, desc, kind, opts);
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };

    // ---- Moving: a window goes where its header is dragged to ----------
    with_concept(g, "act.move", |c| {
        c.name = "move".into();
        c.description = "put something in another place (a window, the cursor)".into();
        c.aliases = strs(&["move", "reposition", "relocate", "shift", "drag", "hover", "point"]);
    });
    add("act.drag", "drag", "press, hold and move with the mouse", KIND_ACTION, &[aliases(["drag"]), hidden()]);
    add("act.run", "run a command", "have the computer execute a command line", KIND_ACTION, &[aliases(["run command", "execute"]), hidden()]);
    add("corner.top-left", "top-left corner", "the corner at the top and the left of the screen", KIND_RELATION, &[hidden()]);
    add("corner.top-right", "top-right corner", "the corner at the top and the right of the screen", KIND_RELATION, &[hidden()]);
    add("corner.bottom-left", "bottom-left corner", "the corner at the bottom and the left of the screen", KIND_RELATION, &[hidden()]);
    add("corner.bottom-right", "bottom-right corner", "the corner at the bottom and the right of the screen", KIND_RELATION, &[hidden()]);
    add("corner.center", "center", "the middle of the screen", KIND_RELATION, &[hidden(), aliases(["center", "middle"])]);
    e("act.resize", "act.drag", REL_MEANS, 0.75, Some(json!({"scope": "desktop.window", "grab": "bottom-right", "note": "any window is resized by dragging its bottom-right corner (width/height name the new size)"})));
    e("act.move", "act.drag", REL_MEANS, 0.85, Some(json!({"scope": "desktop.window", "target": "desktop.window-header", "note": "a window is carried by its header"})));
    e("act.move", "act.move", REL_MEANS, 0.9, Some(json!({"scope": "desktop.cursor", "note": "the cursor itself"})));
    e("desktop.window-header", "act.drag", REL_AFFORDS, 0.9, None);
    e("desktop.window", "coordinate", REL_HAS_COORDINATE, 0.95, None);

    // ---- The applications menu names the programs -----------------------
    add("desktop.applications-menu", "applications menu", "the menu that lists the installed programs, opened from the applications button", KIND_DESKTOP, &[aliases(["applications menu", "app menu", "apps menu", "start menu", "programs menu", "launcher menu", "application menu", "application launcher", "app launcher", "kickoff"]), taskable()]);
    e("desktop.applications-menu", C_MENU, REL_IS_A, 0.95, None);
    add("desktop.menu-entry", "menu entry", "one line of an open menu; its text names what clicking it opens", KIND_DESKTOP, &[aliases(["menu entry", "menu item", "entry", "item"]), taskable(), probes(["pixel.letters"])]);
    e("desktop.menu-entry", C_LABEL, REL_IS_A, 0.9, None);
    e("desktop.menu-entry", "rel.inside", REL_LOCATED, 0.95, Some(json!({"of": C_MENU})));
    e("desktop.menu-entry", C_ICON, REL_HAS_PART, 0.5, Some(json!({"optional": true})));
    e("desktop.menu-entry", C_ABSTRACT_ACT_CLICK, REL_AFFORDS, 0.95, None);
    e("desktop.menu-entry", "act.open", REL_AFFORDS, 0.9, None);
    e("desktop.applications-menu", "desktop.menu-entry", REL_HAS_PART, 0.9, Some(json!({"count": -1, "optional": true})));
    e("desktop.applications-menu", "act.close", REL_AFFORDS, 0.95, None);
    // The applications button opens the applications menu (below it).
    // The menu opens on the panel's side that faces the screen: under a top
    // panel (Xfce, GNOME, MATE), above a bottom one (Plasma).
    e(C_APPLICATIONS_BUTTON, "desktop.applications-menu", REL_EXPECT, 0.92, Some(json!({"group": "applications-button-opens", "after": [C_ABSTRACT_ACT_CLICK, "act.open"], "minMs": 150, "maxMs": 8000, "spatial": "rel.near"})));
    // Xfce's Application Finder: the panel's applications button may open
    // this window (a search field listing the installed programs by name)
    // instead of a menu. A program is started from it by typing its name
    // and pressing Enter — the way a person who does not know commands does.
    add("de.appfinder", "Application Finder", "Xfce's window with one search field that lists the installed programs by name as one types; Enter (or a double click) starts the one chosen", KIND_SOFTWARE, &[aliases(["application finder", "appfinder", "xfce4-appfinder", "app finder"]), taskable()]);
    e("de.appfinder", "program", REL_IS_A, 0.95, None);
    e("de.appfinder", "desktop.run-dialog", REL_IS_A, 0.85, Some(json!({"note": "a place where a program is started by typing its name"})));
    e("de.appfinder", "desktop.text-field", REL_HAS_PART, 0.9, None);
    e("de.appfinder", "command", REL_DONE_BY, 0.9, Some(json!({"cmd": "xfce4-appfinder", "requires": "xfce", "action": "act.open"})));
    e(C_APPLICATIONS_BUTTON, "de.appfinder", REL_EXPECT, 0.7, Some(json!({"group": "applications-button-opens", "after": [C_ABSTRACT_ACT_CLICK, "act.open"], "minMs": 300, "maxMs": 8000, "note": "on Xfce panels the applications button opens the Application Finder rather than a menu"})));
    if has(g, "xfce") {
        add_edge(g, "xfce", "de.appfinder", REL_HAS_PART, 0.8, None);
    }
    e("act.open", "act.type", REL_MEANS, 0.65, Some(json!({"scope": "program", "target": "de.appfinder", "text": "{name}", "enter": true, "note": "type the program's name into the application finder and press Enter"})));
    e(C_APPLICATIONS_BUTTON, "desktop.applications-menu", REL_EXPECT, 0.92, Some(json!({"group": "applications-button-opens", "after": [C_ABSTRACT_ACT_CLICK, "act.open"], "minMs": 150, "maxMs": 8000, "spatial": "rel.below", "de": ["xfce", "gnome", "mate", "cinnamon"], "scope": "de"})));
    e(C_APPLICATIONS_BUTTON, "desktop.applications-menu", REL_EXPECT, 0.92, Some(json!({"group": "applications-button-opens", "after": [C_ABSTRACT_ACT_CLICK, "act.open"], "minMs": 150, "maxMs": 8000, "spatial": "rel.above", "de": ["kde"], "scope": "kde"})));
    e("desktop.applications-button", "act.click", REL_AFFORDS, 0.95, None);
    e("act.open", "act.click", REL_MEANS, 0.6, Some(json!({"scope": "program", "target": "desktop.menu-entry", "requires": "", "note": "the program's entry in an open menu"})));
    e("act.open", "act.click", REL_MEANS, 0.75, Some(json!({"scope": "program", "target": "desktop.applications-menu", "requires": "", "note": "the applications menu, where programs are listed by name"})));

    // ---- Running a command where the desktop runs commands --------------
    add("desktop.run-dialog", "run dialog", "a small window with one text field, where a command can be typed to run a program", KIND_DESKTOP, &[aliases(["run dialog", "run box", "run command", "command dialog", "krunner"]), taskable(), prior(0.3), fpr(0.1)]);
    e("desktop.run-dialog", "desktop.dialog", REL_IS_A, 0.95, None);
    e("desktop.run-dialog", "desktop.text-field", REL_HAS_PART, 0.85, Some(json!({"optional": true})));
    e("desktop.run-dialog", "act.run", REL_AFFORDS, 0.95, None);
    e("desktop.run-dialog", "act.type", REL_AFFORDS, 0.9, None);
    e("desktop.run-dialog", "act.close", REL_AFFORDS, 0.9, None);
    e("desktop.run-dialog", "not-exist", REL_EXPECT, 0.9, Some(json!({"after": ["act.run", "act.key"], "minMs": 100, "maxMs": 3000, "gone": true})));
    e("act.close", "act.key", REL_MEANS, 0.8, Some(json!({"scope": "desktop.dialog", "key": "esc"})));
    // Every common desktop binds a key to its command runner.
    e("desktop", "desktop.run-dialog", REL_EXPECT, 0.8, Some(json!({"after": ["act.key"], "minMs": 300, "maxMs": 3000, "key": "alt+f2"})));
    e("act.key", "act.key", REL_MEANS, 0.9, Some(json!({"scope": "desktop", "key": "alt+f2", "note": "the desktop's run key"})));
    e("act.open", "act.run", REL_MEANS, 0.5, Some(json!({"scope": "program", "target": "desktop.run-dialog", "command": true, "note": "type its command where the desktop runs commands"})));
    e("act.open", "act.run", REL_MEANS, 0.5, Some(json!({"scope": "program", "host": true, "command": true, "note": "run its command on the computer"})));

    // ---- Commands: knowledge about programs and properties, ordered by
    // how likely each is on a Linux machine; outcomes reorder them here.
    // ---- Commands: knowledge about programs and properties, ordered by
    // how likely each is on a Linux machine; outcomes reorder them here.
    let cmd = |from: &str, cmd: &str, p: f64, requires: &str| {
        let mut meta = json!({"cmd": cmd});
        if !requires.is_empty() {
            meta["requires"] = json!(requires);
        }
        e(from, "command", REL_DONE_BY, p, Some(meta));
    };
    let terminal_cmds = [
        ("x-terminal-emulator", 0.75, ""),
        ("xfce4-terminal", 0.6, "xfce"),
        ("konsole", 0.6, "kde"),
        ("gnome-terminal", 0.6, "gnome"),
        ("xterm", 0.6, ""),
        ("mate-terminal", 0.5, "mate"),
        ("alacritty", 0.3, ""),
        ("kitty", 0.3, ""),
        ("tilix", 0.2, ""),
        ("terminator", 0.2, ""),
    ];
    for &(c_cmd, p, req) in &terminal_cmds {
        cmd("desktop.terminal", c_cmd, p, req);
    }
    let file_manager_cmds = [
        ("exo-open --launch FileManager", 0.7, "xfce"),
        ("thunar", 0.7, "xfce"),
        ("nautilus", 0.7, "gnome"),
        ("dolphin", 0.7, "kde"),
        ("pcmanfm", 0.5, ""),
        ("nemo", 0.4, ""),
        ("caja", 0.4, "mate"),
        ("xdg-open $HOME", 0.5, ""),
    ];
    for &(c_cmd, p, req) in &file_manager_cmds {
        cmd("desktop.file-manager", c_cmd, p, req);
    }
    let browser_cmds = [
        ("exo-open --launch WebBrowser", 0.7, "xfce"),
        ("firefox", 0.7, ""),
        ("chromium", 0.5, ""),
        ("google-chrome", 0.5, ""),
        ("xdg-open http://example.com", 0.4, ""),
        ("epiphany", 0.3, "gnome"),
        ("falkon", 0.3, "kde"),
    ];
    for &(c_cmd, p, req) in &browser_cmds {
        cmd("desktop.web-browser", c_cmd, p, req);
    }
    // A launcher that hands the job to the desktop's default ("exo-open …",
    // "xdg-open …") is not the program itself: its being on the computer
    // says nothing about a browser (or a file manager) being installed.
    for id in ["desktop.web-browser", "desktop.file-manager"] {
        map_edges_out(g, id, REL_DONE_BY, |e| {
            let cm = edge_meta_string(e, "cmd");
            if cm.starts_with("exo-open ") || cm.starts_with("xdg-open ") {
                edge_meta_set(e, "delegate", json!(true));
            }
        });
    }
    let editor_cmds = [
        ("mousepad", 0.6, "xfce"),
        ("gedit", 0.6, "gnome"),
        ("kate", 0.6, "kde"),
        ("xed", 0.3, ""),
        ("kwrite", 0.3, "kde"),
    ];
    for &(c_cmd, p, req) in &editor_cmds {
        cmd("desktop.text-editor", c_cmd, p, req);
    }
    let settings_cmds = [
        ("xfce4-settings-manager", 0.8, "xfce"),
        ("systemsettings", 0.8, "kde"),
        ("gnome-control-center", 0.8, "gnome"),
        ("mate-control-center", 0.7, "mate"),
        ("cinnamon-settings", 0.7, "cinnamon"),
    ];
    for &(c_cmd, p, req) in &settings_cmds {
        cmd("desktop.settings", c_cmd, p, req);
    }
    // A program's own name is its command more often than not.
    cmd("program", "{name}", 0.3, "");
    // The background's color: the desktop's own settings, by environment,
    // with a flat image of the color as the way that works anywhere. On Xfce
    // the backdrop is kept per RandR output and per workspace (several paths
    // can exist at once: monitor0, the connected output's name); a color set
    // only in color1 does not repaint over an image wallpaper, so every
    // backdrop holds the flat image of the color (image-style 5: zoomed to
    // fill), with color1 set too as the fallback behind it.
    let xfce_set = "for d in %s; do xfconf-query -c xfce4-desktop -p $d/last-image -s {image} --create -t string; xfconf-query -c xfce4-desktop -p $d/image-style -s 5 --create -t int; xfconf-query -c xfce4-desktop -p $d/color-style -s 0 --create -t int; xfconf-query -c xfce4-desktop -p $d/color1 -s '{color}' --create -t string; done";
    let xfce_existing = "$(xfconf-query -c xfce4-desktop -l 2>/dev/null | grep -E '^/backdrop/[^/]+/[^/]+/workspace[0-9]+/(last-image|image-style|color1|color2|color-style)$' | sed -E 's#/(last-image|image-style|color1|color2|color-style)$##' | sort -u)";
    let background_cmds: [(String, f64, &str); 11] = [
        (format!("{}{}", "mon=$(xrandr --query | awk '/ connected/{print $1; exit}'); ", sprintf1(xfce_set, format!("{}{}", xfce_existing, " /backdrop/screen0/monitor$mon/workspace0"))), 0.85, "xfce"),
        (sprintf1(xfce_set, xfce_existing), 0.6, "xfce"),
        (format!("{}{}", "mon=$(xrandr --query | awk '/ connected/{print $1; exit}'); ", sprintf1(xfce_set, "/backdrop/screen0/monitor0/workspace0 /backdrop/screen0/monitor$mon/workspace0 /backdrop/screen0/monitorscreen/workspace0")), 0.4, "xfce"),
        ("gsettings set org.gnome.desktop.background picture-options 'none' && gsettings set org.gnome.desktop.background primary-color '{color}'".to_string(), 0.8, "gnome"),
        ("gsettings set org.cinnamon.desktop.background picture-options 'none' && gsettings set org.cinnamon.desktop.background primary-color '{color}'".to_string(), 0.7, "cinnamon"),
        ("gsettings set org.mate.background picture-options 'none' && gsettings set org.mate.background primary-color '{color}'".to_string(), 0.6, "mate"),
        ("plasma-apply-wallpaperimage {image}".to_string(), 0.9, "kde"),
        ("qdbus6 org.kde.plasmashell /PlasmaShell org.kde.PlasmaShell.evaluateScript 'desktops().forEach(function(d){d.wallpaperPlugin=\"org.kde.color\";d.currentConfigGroup=[\"Wallpaper\",\"org.kde.color\",\"General\"];d.writeConfig(\"Color\",\"{color}\");})'".to_string(), 0.75, "kde"),
        ("kwriteconfig5 --file plasma-org.kde.plasma.desktop-appletsrc --group Containments --group 1 --group Wallpaper --key plugin org.kde.color && kwriteconfig5 --file plasma-org.kde.plasma.desktop-appletsrc --group Containments --group 1 --group Wallpaper --group org.kde.color --group General --key color '{color}' && qdbus org.kde.plasmashell /PlasmaShell org.kde.PlasmaShell.evaluateScript 'desktops().forEach(function(d){d.reloadConfig()})'".to_string(), 0.5, "kde"),
        ("gsettings set org.gnome.desktop.background picture-uri file://{image} && gsettings set org.gnome.desktop.background picture-uri-dark file://{image}".to_string(), 0.5, "gnome"),
        ("xsetroot -solid '{color}'".to_string(), 0.35, ""),
    ];

    for (c_cmd, p, req) in &background_cmds {
        cmd("background", c_cmd.as_str(), *p, *req);
    }
    e("act.set", "act.run", REL_MEANS, 0.75, Some(json!({"scope": "background", "host": true, "command": true, "note": "set it with the desktop's own settings command"})));
    // The way a person does it: the desktop's context menu has an entry that
    // opens the desktop's settings, where the background is chosen.
    add("desktop.background-settings", "desktop settings", "the entry of the desktop's context menu that opens the settings of the desktop, where its background is chosen", KIND_DESKTOP, &[aliases(["desktop settings", "background settings", "desktop preferences", "appearance settings", "configure desktop and wallpaper", "configure desktop", "desktop and wallpaper"]), taskable()]);
    e("desktop.background-settings", "desktop.menu-entry", REL_IS_A, 0.9, None);
    e("desktop.context-menu", "desktop.background-settings", REL_HAS_PART, 0.2, Some(json!({"optional": true, "note": "an entry of the desktop's context menu"})));
    e("desktop.background-settings", "desktop.settings", REL_CAUSES, 0.7, None);
    e("background", "act.set", REL_AFFORDS, 0.9, None);
    e("background", "act.run", REL_AFFORDS, 0.6, None);
    e("act.set", "change", REL_CAUSES, 0.95, None);

    // ---- Desktop environments: recognized, and what depends on them ----
    // ---- Desktop environments: recognized, and what depends on them ----
    for (id, p) in [
        ("xfce", 0.5),
        ("kde", 0.5),
        ("gnome", 0.5),
        ("mate", 0.4),
        ("cinnamon", 0.4),
    ] {
        let name = match id {
            "xfce" => "Xfce",
            "kde" => "KDE Plasma",
            "gnome" => "GNOME",
            "mate" => "MATE",
            "cinnamon" => "Cinnamon",
            _ => "",
        };
        if has(g, id) {
            with_concept(g, id, |c| {
                c.probers.push("x11.env".into());
                c.salient = true;
            });
            continue;
        }
        add(
            id,
            name,
            "a desktop environment",
            KIND_DESKTOP,
            &[prior(p), fpr(0.1), probes(["x11.env"]), salient()],
        );
    }
    for id in ["kde", "gnome", "mate", "cinnamon"] {
        if has(g, id) {
            e(id, "desktop-environment", REL_IS_A, 1.0, None);
            e(id, "linux", REL_REQUIRES, 0.95, None);
        }
    }
    // ---- The lock screen: a surface that hides the desktop and asks for a
    // password. The program that locks is known (x11.env); its look is not
    // needed. Getting past it: click it (the password field takes focus),
    // type the password when the desktop has one, confirm.
    with_concept(g, "de.lock-screen", |c| {
        c.probers.push("x11.env".into());
        c.probers.push("pixel.lock-screen".into());
        c.salient = true;
        c.aliases.push("locked screen".into());
        c.aliases.push("unlock screen".into());
        c.aliases.push("password prompt".into());
    });
    e("de.lock-screen", "desktop-environment", REL_COVERS, 0.98, None);
    e("de.lock-screen", "state.locked", REL_HAS_STATE, 0.95, None);
    e("de.lock-screen", "security.password", REL_REQUIRES, 0.7, Some(json!({"optional": true, "note": "an account without a password is let in by an empty one"})));
    e("de.lock-screen", "act.unlock", REL_AFFORDS, 0.95, None);
    add("act.unlock", "unlock", "get past the lock screen: type the password and confirm", KIND_ACTION, &[prior(0.9), fpr(0.05), aliases(["unlock", "unlock the screen", "unlock screen", "log in", "login"]), taskable()]);
    e("act.unlock", "act.click", REL_MEANS, 0.85, Some(json!({"scope": "lock", "target": "de.lock-screen", "requires": "de.lock-screen", "thenType": "password", "note": "click the lock screen (its password field takes focus), type the password if there is one, confirm"})));
    e("act.unlock", "de.lock-screen", REL_EXPECT, 0.95, Some(json!({"after": ["act.click"], "gone": true, "minMs": 300, "maxMs": 6000})));

    // Labels on screen that name the environment confirm it ("About Xfce").
    // Labels on screen that name the environment confirm it ("About Xfce").
    for id in ["xfce", "kde", "gnome"] {
        let alias = match id {
            "xfce" => "xfce",
            "kde" => "kde plasma",
            "gnome" => "gnome",
            _ => "",
        };
        with_concept(g, id, |c| c.aliases.push(alias.into()));
    }
    // Named things are found by their names on screen: a label that reads
    // like the concept's name is evidence for it. Reading is only done when
    // a named concept is looked for.
    for id in [
        "desktop.file-manager",
        "desktop.terminal",
        "desktop.web-browser",
        "desktop.text-editor",
        "desktop.settings",
        "file",
        "folder",
        "web-page",
        C_APPLICATIONS_BUTTON,
        "desktop.run-dialog",
        "desktop.wallpaper",
        "desktop.background-settings",
    ] {
        with_concept(g, id, |c| c.probers.push("pixel.letters".into()));
    }
    // The background prober names the color of the desktop itself.
    with_concept(g, "background", |c| {
        c.probers.push("pixel.screen".into());
        c.probers.push("pixel.background".into());
    });
    for c in g.concepts() {
        if c.kind == KIND_COLOR {
            with_concept(g, &c.id, |c| c.probers.push("pixel.color".into()));
        }
    }
}

/// seedDesktopWorld extends the concept space with everything a Linux desktop
/// is made of: programs and processes, the programs a desktop has, icons and
/// launchers, menus and context menus, window structure, the mouse and
/// coordinates, the actions the engine can perform, states, colors and the
/// background. Goals are actions; a goal is reached through `means` edges
/// (which primitive action achieves it, for which kind of target), never
/// through code specific to a concept.
fn seed_desktop_world(g: &Graph) {
    let add = |id: &str, name: &str, desc: &str, kind: &str, opts: &[ConceptOpt]| {
        add_concept(g, id, name, desc, kind, opts);
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };

    // ---- States: what goals want concepts to be in --------------------------
    let states = [
        ("state.running", "running", "a program being executed"),
        ("state.stopped", "stopped", "not running"),
        ("state.visible", "visible", "shown on the screen"),
        ("state.hidden", "hidden", "not shown but still there"),
        ("state.minimized", "minimized", "a window hidden from the screen, shown only as a button"),
        ("state.maximized", "maximized", "a window filling the screen"),
        ("state.open", "open", "shown and waiting for input"),
        ("state.closed", "closed", "no longer shown"),
        ("state.focused", "focused", "receiving keyboard input"),
        ("state.selected", "selected", "marked for the next action"),
        ("state.hovered", "hovered", "under the cursor"),
        ("state.pressed", "pressed", "held down by a mouse button"),
        ("state.crashed", "crashed", "a program or page that stopped working: its process died"),
    ];
    for &(id, name, desc) in &states {
        add(id, name, desc, KIND_ABSTRACT, &[hidden(), aliases([name])]);
        e(id, "state", REL_IS_A, 0.95, None);
    }

    // ---- Actions: goals and primitives -----------------------------------------
    // ---- Actions: goals and primitives -----------------------------------------
    add("act.open", "open", "make something start to exist on screen or run", KIND_ACTION, &[aliases(["open", "launch", "start", "run", "show", "display", "go to"])]);
    add("act.close", "close", "make something stop being shown", KIND_ACTION, &[aliases(["close", "dismiss", "hide", "cancel", "quit", "exit"])]);
    add("act.select", "select", "choose or highlight an item on screen", KIND_ACTION, &[aliases(["select", "pick", "choose", "highlight", "focus"])]);
    add("act.minimize", "minimize", "hide a window but keep its program running", KIND_ACTION, &[aliases(["minimize"])]);
    add("act.maximize", "maximize", "make a window fill the screen", KIND_ACTION, &[aliases(["maximize"])]);
    add("act.right-click", "right click", "press and release the right mouse button", KIND_ACTION, &[aliases(["right click", "right-click", "context"])]);
    add("act.double-click", "double click", "click twice quickly", KIND_ACTION, &[aliases(["double click", "double-click"])]);
    add("act.drag", "drag", "press, move and release to carry something to a new place", KIND_ACTION, &[aliases(["drag", "drop", "reposition"])]);
    add("act.scroll", "scroll", "turn the mouse wheel to see more", KIND_ACTION, &[aliases(["scroll", "swipe"])]);
    add("act.set", "set", "put something into a state, or give it a property value (a color, a size…)", KIND_ACTION, &[aliases(["set", "change", "turn"])]);
    for id in [
        "act.open",
        "act.close",
        "act.minimize",
        "act.maximize",
        "act.right-click",
        "act.double-click",
        "act.drag",
        "act.scroll",
        "act.set",
    ] {
        e(id, "action", REL_IS_A, 1.0, None);
    }
    e("act.set", "change", REL_CAUSES, 0.95, None);
    e("act.open", "state.open", REL_CAUSES, 0.95, None);
    e("act.close", "state.closed", REL_CAUSES, 0.95, None);
    e("act.minimize", "state.minimized", REL_CAUSES, 0.95, None);
    e("act.maximize", "state.maximized", REL_CAUSES, 0.95, None);
    e("act.click", "state.pressed", REL_CAUSES, 0.9, None);
    e("act.right-click", "change", REL_CAUSES, 0.9, None);
    e("act.drag", "change", REL_CAUSES, 0.95, None);
    e("act.scroll", "change", REL_CAUSES, 0.95, None);
    e("act.drag", "time", REL_REQUIRES, 1.0, None);
    e("act.double-click", "time.short", REL_DURATION, 0.9, Some(json!({"minMs": 50, "maxMs": 300})));
    e("act.right-click", "time.short", REL_DURATION, 0.9, Some(json!({"minMs": 50, "maxMs": 300})));
    e("act.open", "time.medium", REL_DURATION, 0.8, Some(json!({"minMs": 100, "maxMs": 4000})));
    e("act.close", "time.short", REL_DURATION, 0.8, Some(json!({"minMs": 50, "maxMs": 1500})));

    // How goals are reached. Scope limits a method to targets that are a kind
    // of the scope concept; methods without a scope are generic. The engine
    // tries the most probable method first and falls back to the next one.
    e("act.open", "act.click", REL_MEANS, 0.85, None);
    e("act.select", "act.click", REL_MEANS, 0.9, Some(json!({"note": "clicking an item selects it"})));
    e("desktop.icon", "act.select", REL_AFFORDS, 0.95, None);
    // An icon is carried by its picture or its label: press, move, release.
    e("desktop.icon", "act.move", REL_AFFORDS, 0.9, None);
    e("act.move", "act.drag", REL_MEANS, 0.85, Some(json!({"scope": "desktop.icon", "note": "an icon (its picture or its label) is dragged to where it should be"})));
    e("folder", "act.select", REL_AFFORDS, 0.9, None);
    e("file", "act.select", REL_AFFORDS, 0.9, None);
    e("desktop.window", "act.select", REL_AFFORDS, 0.85, None);
    e("desktop.button", "act.select", REL_AFFORDS, 0.8, None);
    e("desktop.icon", "change", REL_EXPECT, 0.85, Some(json!({"after": ["act.select", "act.click"], "minMs": 50, "maxMs": 1500})));
    e("act.open", "act.double-click", REL_MEANS, 0.6, Some(json!({"scope": "desktop.icon"})));
    e("act.close", "act.key", REL_MEANS, 0.9, Some(json!({"scope": "desktop.menu", "key": "esc"})));
    e("act.close", "act.click", REL_MEANS, 0.5, Some(json!({"scope": "desktop.menu", "where": "outside"})));
    e("act.close", "act.click", REL_MEANS, 0.8, Some(json!({"scope": "desktop.window", "target": "desktop.window-button.close"})));
    e("act.close", "act.key", REL_MEANS, 0.6, Some(json!({"scope": "desktop.window", "key": "alt+f4"})));
    e("act.minimize", "act.click", REL_MEANS, 0.8, Some(json!({"scope": "desktop.window", "target": "desktop.window-button.minimize"})));
    e("act.maximize", "act.click", REL_MEANS, 0.8, Some(json!({"scope": "desktop.window", "target": "desktop.window-button.maximize"})));
    e("act.move", "act.move", REL_MEANS, 0.9, None);
    e("act.type", "act.type", REL_MEANS, 0.9, None);

    // ---- Mouse, coordinates, cursor ------------------------------------------
    add("mouse", "mouse", "a physical device that moves the cursor; it has buttons and a wheel", KIND_DESKTOP, &[aliases(["mouse", "mice"])]);
    add("mouse.button", "mouse button", "a button of the mouse that can be pressed", KIND_DESKTOP, &[hidden()]);
    add("mouse.button.left", "left mouse button", "the mouse button used to click", KIND_DESKTOP, &[hidden()]);
    add("mouse.button.right", "right mouse button", "the mouse button used for context menus", KIND_DESKTOP, &[hidden()]);
    add("mouse.wheel", "mouse wheel", "the wheel between the mouse buttons, used to scroll", KIND_DESKTOP, &[hidden()]);
    add("coordinate", "coordinate", "a pair of numbers (x, y) naming a point of the screen", KIND_ABSTRACT, &[aliases(["coordinate", "coordinates", "position"])]);
    add("screen-point", "screen point", "a place on the display, named by a coordinate", KIND_DESKTOP, &[hidden()]);
    e("mouse", "physical", REL_IS_A, 1.0, None);
    e("mouse", "object", REL_IS_A, 1.0, None);
    e("mouse.button", "physical", REL_IS_A, 1.0, None);
    e("mouse", "mouse.button", REL_HAS_PART, 0.95, Some(json!({"hard": true})));
    e("mouse", "mouse.wheel", REL_HAS_PART, 0.7, None);
    for id in ["mouse.button.left", "mouse.button.right"] {
        e(id, "mouse.button", REL_IS_A, 0.95, None);
    }
    e("mouse.wheel", "physical", REL_IS_A, 1.0, None);
    e("mouse", "desktop.cursor", REL_CAUSES, 0.98, Some(json!({"note": "moving the mouse moves the cursor"})));
    e("act.click", "mouse.button.left", REL_USES, 0.95, None);
    e("act.double-click", "mouse.button.left", REL_USES, 0.95, None);
    e("act.right-click", "mouse.button.right", REL_USES, 0.95, None);
    e("act.scroll", "mouse.wheel", REL_USES, 0.8, None);
    e("act.drag", "mouse.button.left", REL_USES, 0.95, None);
    e("act.move", "mouse", REL_USES, 0.9, None);
    e("coordinate", "information", REL_IS_A, 0.9, None);
    e("coordinate", "number", REL_HAS_PART, 1.0, Some(json!({"count": 2, "note": "x and y"})));
    e("screen-point", "coordinate", REL_HAS_COORDINATE, 1.0, None);
    e("screen-point", "rel.inside", REL_LOCATED, 1.0, Some(json!({"of": "display"})));
    for id in [
        "desktop.cursor",
        "desktop.icon",
        "desktop.window",
        "desktop.menu",
        "desktop.button",
        "geo.dot",
    ] {
        e(id, "coordinate", REL_HAS_COORDINATE, 0.95, None);
    }
    e("desktop.cursor", "state.hovered", REL_CAUSES, 0.9, Some(json!({"note": "what is under the cursor is hovered"})));

    // ---- Programs and processes ------------------------------------------------
    add("program", "program", "software that does something for the user; it has to be started to run", KIND_SOFTWARE, &[aliases(["program", "application", "app", "software", "tool", "utility"]), taskable()]);
    add("process", "process", "a program being executed by the operating system", KIND_SOFTWARE, &[aliases(["process"]), taskable()]);
    e("program", "not-physical", REL_IS_A, 1.0, None);
    e("program", "information", REL_IS_A, 0.8, None);
    e("program", "operating-system", REL_REQUIRES, 1.0, Some(json!({"hard": true})));
    e("program", "act.open", REL_AFFORDS, 0.95, None);
    e("program", "file", REL_HAS_PART, 0.6, Some(json!({"optional": true, "note": "an executable file starts the program"})));
    e("program", "act.close", REL_AFFORDS, 0.9, None);
    e("program", "state.running", REL_HAS_STATE, 0.5, None);
    e("program", "state.stopped", REL_HAS_STATE, 0.5, None);
    e("program", "process", REL_HAS_PART, 0.5, Some(json!({"note": "only while it is running"})));
    e("program", "desktop.window", REL_EXPECT, 0.8, Some(json!({"after": ["act.open"], "minMs": 300, "maxMs": 8000})));
    // A program has a window only while it is running; an icon that stands
    // for it must not be penalized for the window being absent.
    e("program", "desktop.window", REL_HAS_PART, 0.5, Some(json!({"optional": true, "visualRoot": true, "note": "the window is what the observer sees of the program"})));
    e("process", "not-physical", REL_IS_A, 1.0, None);
    e("process", "program", REL_REQUIRES, 1.0, Some(json!({"hard": true})));
    e("process", "operating-system", REL_REQUIRES, 1.0, Some(json!({"hard": true})));
    e("process", "time", REL_REQUIRES, 0.9, None);
    e("process", "state.running", REL_HAS_STATE, 1.0, None);
    // A program is started by opening it: clicking an icon or launcher that
    // stands for it, or typing its command in a terminal.
    // Opening a program that is not on screen: act on something that
    // represents it. Which icon or launcher represents this particular
    // program is knowledge about the environment (learned or taught as pixel
    // patterns); the engine never guesses.
    e("act.open", "act.click", REL_MEANS, 0.6, Some(json!({"scope": "program", "target": "desktop.launcher", "requires": "desktop.launcher"})));
    e("act.open", "act.double-click", REL_MEANS, 0.55, Some(json!({"scope": "program", "target": "desktop.icon", "requires": "desktop.icon"})));
    e("act.open", "act.click", REL_MEANS, 0.4, Some(json!({"scope": "program", "target": "desktop.icon", "requires": "desktop.icon"})));
    e("act.open", "act.type", REL_MEANS, 0.4, Some(json!({"scope": "program", "target": "desktop.terminal", "requires": "desktop.terminal", "command": true, "note": "run its command in a terminal"})));
    e("act.close", "act.click", REL_MEANS, 0.6, Some(json!({"scope": "program", "target": "desktop.window-button.close"})));
    e("act.close", "act.key", REL_MEANS, 0.35, Some(json!({"scope": "program", "key": "ctrl+q"})));
    e("act.minimize", "act.click", REL_MEANS, 0.5, Some(json!({"scope": "program", "target": "desktop.window-button.minimize"})));
    e("act.maximize", "act.click", REL_MEANS, 0.5, Some(json!({"scope": "program", "target": "desktop.window-button.maximize"})));

    add("desktop.file-manager", "file manager", "a program that shows files and folders", KIND_SOFTWARE, &[aliases(["file manager", "files", "file browser"]), taskable(), fpr(0.05), probes(["pixel.prototype"])]);
    add("desktop.terminal", "terminal", "a program in which you type commands to the operating system", KIND_SOFTWARE, &[aliases(["terminal", "console", "command line", "shell"]), taskable(), fpr(0.05), probes(["pixel.prototype"])]);
    add("desktop.web-browser", "web browser", "a program that shows web pages", KIND_SOFTWARE, &[aliases(["browser", "web browser", "internet"]), taskable(), fpr(0.05), probes(["pixel.prototype"])]);
    add("desktop.text-editor", "text editor", "a program to write and change text files", KIND_SOFTWARE, &[aliases(["text editor", "editor", "notepad"]), taskable(), fpr(0.05), probes(["pixel.prototype"])]);
    add("desktop.settings", "settings", "the program where the desktop and its programs are configured", KIND_SOFTWARE, &[aliases(["settings", "preferences", "configuration", "system settings", "settings manager", "control center"]), taskable(), fpr(0.05), probes(["pixel.prototype"])]);
    for id in [
        "desktop.file-manager",
        "desktop.terminal",
        "desktop.web-browser",
        "desktop.text-editor",
        "desktop.settings",
    ] {
        e(id, "program", REL_IS_A, 0.95, None);
        e(id, "desktop.window", REL_EXPECT, 0.8, Some(json!({"after": ["act.open"], "minMs": 300, "maxMs": 8000})));
        e(id, "program", REL_HAS_PART, 0.9, Some(json!({"note": "it consists of the program that runs it"})));
    }
    // What programs show: naming a thing names the program that shows it.
    add("file", "file", "a named piece of information stored on a computer", KIND_SOFTWARE, &[aliases(["file", "document"]), taskable()]);
    add("folder", "folder", "a container for files and other folders", KIND_SOFTWARE, &[aliases(["folder", "directory", "dir", "subfolder", "home"]), taskable()]);
    add("web-page", "web page", "a page of a website shown by a browser", KIND_SOFTWARE, &[aliases(["web page", "website", "web site", "site", "page", "url", "internet"]), taskable()]);
    add("command", "command", "a line of text that tells the operating system to run a program", KIND_SOFTWARE, &[aliases(["command"]), taskable()]);
    e("file", "information", REL_IS_A, 0.9, None);
    e("folder", "not-physical", REL_IS_A, 0.8, None);
    e("folder", "file", REL_HAS_PART, 0.9, Some(json!({"count": -1, "note": "a folder holds files and folders"})));
    e("web-page", "information", REL_IS_A, 0.9, None);
    e("command", "information", REL_IS_A, 0.9, None);
    e("desktop.file-manager", "file", REL_SHOWS, 0.95, None);
    e("desktop.file-manager", "folder", REL_SHOWS, 0.95, None);
    e("desktop.web-browser", "web-page", REL_SHOWS, 0.95, None);
    e("desktop.terminal", "command", REL_SHOWS, 0.9, None);
    e("desktop.text-editor", "file", REL_SHOWS, 0.7, None);
    // A program's icon stands for the things it shows too.
    e("desktop.icon", "folder", REL_REPRESENTS, 0.5, None);
    add("desktop.text-area", "text area", "a region filled with lines of text", KIND_DESKTOP, &[attr("area", true)]);
    e("desktop.text-area", "image", REL_IS_A, 0.9, None);
    e("desktop.text-area", "desktop.label", REL_HAS_PART, 0.9, Some(json!({"count": -1, "note": "many lines"})));
    e("desktop.terminal", "desktop.text-area", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
    e("desktop.terminal", "act.type", REL_AFFORDS, 0.9, None);
    e("desktop.terminal", "act.open", REL_AFFORDS, 0.95, None);
    // What a terminal shows (prompts, commands, output) and clearing it.
    add("terminal.content", "terminal content", "the text a terminal shows: prompts, the commands typed and their output", KIND_DESKTOP, &[aliases(["terminal content", "terminal text", "terminal output", "screen content"])]);
    e("desktop.terminal", "terminal.content", REL_HAS_PART, 0.85, Some(json!({"optional": true, "note": "what the terminal shows; changes as commands run"})));
    e("terminal.content", "desktop.text-area", REL_IS_A, 0.85, None);
    add("act.clear", "clear", "wipe what a terminal (or a screen) shows: the text gone, a fresh prompt at the top", KIND_ACTION, &[aliases(["clear", "clear screen", "clear console", "clear shell", "clean terminal", "wipe terminal", "clear output", "clear it"])]);
    e("desktop.terminal", "act.clear", REL_AFFORDS, 0.9, None);
    e("terminal.content", "act.clear", REL_AFFORDS, 0.8, None);
    e("act.clear", "act.key", REL_MEANS, 0.85, Some(json!({"key": "ctrl+l", "scope": "desktop.terminal", "note": "Ctrl+L: the shell clears the screen and redraws the prompt at the top"})));
    e("act.clear", "act.type", REL_MEANS, 0.6, Some(json!({"scope": "desktop.terminal", "text": "clear", "enter": true, "note": "the clear command does the same where Ctrl+L does not"})));
    e("desktop.terminal", "terminal.content", REL_EXPECT, 0.85, Some(json!({"after": ["act.clear"], "spatial": "content-cleared", "minMs": 150, "maxMs": 2500, "note": "cleared: no text left in the terminal except the prompt line"})));
    add("desktop.text-field", "text field", "a box you type text into", KIND_DESKTOP, &[aliases(["text field", "input", "search box", "search field", "search bar"]), taskable()]);
    e("desktop.text-field", "not-physical", REL_IS_A, 1.0, None);
    e("desktop.text-field", "geo.rectangle", REL_REQUIRES, 0.9, Some(json!({"optional": true})));
    e("desktop.text-field", "act.type", REL_AFFORDS, 0.95, None);
    e("desktop.text-field", "act.click", REL_AFFORDS, 0.9, None);

    // ---- Icons and launchers ----------------------------------------------------
    e("desktop.icon", "desktop.label", REL_HAS_PART, 0.9, Some(json!({"optional": true, "note": "an icon usually has its name under it"})));
    e("desktop.icon", "rel.inside", REL_LOCATED, 0.6, Some(json!({"of": "desktop", "optional": true})));
    for id in ["desktop.icon", "desktop.launcher"] {
        e(id, "act.click", REL_AFFORDS, 0.9, None);
        e(id, "act.double-click", REL_AFFORDS, 0.8, None);
        e(id, "act.right-click", REL_AFFORDS, 0.9, None);
        e(id, "act.open", REL_AFFORDS, 0.9, None);
        e(id, "desktop.window", REL_EXPECT, 0.6, Some(json!({"after": ["act.open", "act.double-click"], "minMs": 300, "maxMs": 8000})));
        e(id, "desktop.context-menu", REL_EXPECT, 0.7, Some(json!({"after": ["act.right-click"], "minMs": 100, "maxMs": 1500, "spatial": "rel.near"})));
    }
    add("desktop.launcher", "launcher", "a panel or dock item that starts a program", KIND_DESKTOP, &[aliases(["launcher", "dock item"]), taskable(), salient()]);
    e("desktop.launcher", "desktop.panel-button", REL_IS_A, 0.95, None);
    e("desktop.launcher", "desktop.icon", REL_IS_A, 0.7, None);
    e("desktop.launcher", "program", REL_REPRESENTS, 0.9, None);
    // A launcher is a panel button: it rarely has a name under it, unlike an
    // icon lying on the desktop.
    e("desktop.launcher", "desktop.label", REL_HAS_PART, 0.1, Some(json!({"optional": true})));
    // What tells a launcher from other panel items (a clock, a tray): it shows an icon.
    e("desktop.launcher", "desktop.icon", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("desktop.launcher", "rel.inside", REL_LOCATED, 0.5, Some(json!({"of": "desktop.dock", "optional": true})));
    e("desktop.icon", "program", REL_REPRESENTS, 0.5, None);
    e("desktop.dock", "desktop.launcher", REL_HAS_PART, 0.8, Some(json!({"optional": true})));

    // A context menu is what a right click produces, wherever it is done:
    // the desktop, a panel, a window's content, an icon.
    e("desktop", "act.right-click", REL_AFFORDS, 0.8, None);
    for &(from, p) in &[
        ("desktop", 0.7),
        ("desktop.panel", 0.5),
        ("desktop.window-content", 0.6),
    ] {
        e(
            from,
            "desktop.context-menu",
            REL_EXPECT,
            p,
            Some(json!({"after": ["act.right-click"], "minMs": 100, "maxMs": 1500, "spatial": "rel.near"})),
        );
    }

    // ---- Menus: dropdowns and context menus ----------------------------------
    // ---- Menus: dropdowns and context menus ----------------------------------
    e("desktop.menu", "act.close", REL_AFFORDS, 0.95, None);
    e("desktop.menu", "desktop.label", REL_HAS_PART, 0.8, Some(json!({"optional": true, "count": -1, "note": "the menu entries"})));
    e("desktop.menu", "desktop.icon", REL_HAS_PART, 0.5, Some(json!({"optional": true})));
    e("desktop.menu", "state.open", REL_HAS_STATE, 0.5, None);
    e("desktop.menu", "not-exist", REL_EXPECT, 0.9, Some(json!({"after": ["act.close"], "minMs": 100, "maxMs": 1500, "gone": true})));
    add("desktop.context-menu", "context menu", "a menu that appears where you right-click, offering actions for that spot", KIND_DESKTOP, &[aliases(["context menu", "right click menu", "right-click menu", "popup menu"]), taskable()]);
    e("desktop.context-menu", "desktop.menu", REL_IS_A, 0.95, None);
    e("desktop.context-menu", "not-exist", REL_EXPECT, 0.9, Some(json!({"after": ["act.close"], "minMs": 100, "maxMs": 1500, "gone": true})));
    add("desktop.dropdown", "dropdown", "a menu that opens from a button or a field", KIND_DESKTOP, &[aliases(["dropdown", "dropdown menu", "combo box"]), taskable()]);
    e("desktop.dropdown", "desktop.menu", REL_IS_A, 0.95, None);
    for id in ["desktop.menu", "desktop.context-menu", "desktop.dropdown"] {
        e(id, "background", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
        e(id, "color.white", REL_HAS_COLOR, 0.6, Some(json!({"optional": true})));
        e(id, "color.grey", REL_HAS_COLOR, 0.2, Some(json!({"optional": true})));
    }

    // ---- Windows: their structure ---------------------------------------------
    // ---- Windows: their structure ---------------------------------------------
    add("desktop.window-content", "window content", "the area of a window below its header, where the program shows things", KIND_DESKTOP, &[hidden(), attr("area", true)]);
    add("desktop.window-title", "window title", "the text in a window header that names the window or its program", KIND_DESKTOP, &[hidden()]);
    add("desktop.window-border", "window border", "the frame around a window", KIND_DESKTOP, &[hidden()]);
    add("desktop.dialog", "dialog", "a small window that asks something or reports something", KIND_DESKTOP, &[aliases(["dialog", "dialog box", "popup"]), probes(["x11.windows"]), taskable()]);
    e("desktop.window-content", "image", REL_IS_A, 0.95, None);
    e("desktop.window", "desktop.window-content", REL_HAS_PART, 0.95, Some(json!({"optional": true})));
    e("desktop.window-content", "rel.below", REL_LOCATED, 0.9, Some(json!({"of": "desktop.window-header", "optional": true})));
    e("desktop.window-title", "desktop.label", REL_IS_A, 0.95, None);
    e("desktop.window-header", "desktop.window-title", REL_HAS_PART, 0.9, Some(json!({"optional": true})));
    e("desktop.window-title", "rel.left", REL_LOCATED, 0.8, Some(json!({"of": "desktop.window-header", "optional": true})));
    e("desktop.window-border", "not-physical", REL_IS_A, 1.0, None);
    e("desktop.window-border", "geo.rectangle", REL_HAS_SHAPE, 0.9, None);
    e("desktop.window", "desktop.window-border", REL_HAS_PART, 0.7, Some(json!({"optional": true})));
    e("desktop.dialog", "desktop.window", REL_IS_A, 0.9, None);
    for id in ["desktop.window", "desktop.dialog"] {
        e(id, "act.close", REL_AFFORDS, 0.9, None);
        e(id, "act.minimize", REL_AFFORDS, 0.7, None);
        e(id, "act.maximize", REL_AFFORDS, 0.7, None);
        e(id, "act.click", REL_AFFORDS, 0.9, None);
        e(id, "state.visible", REL_HAS_STATE, 0.9, None);
        e(id, "state.minimized", REL_HAS_STATE, 0.1, None);
        e(id, "state.maximized", REL_HAS_STATE, 0.2, None);
        e(id, "state.focused", REL_HAS_STATE, 0.3, None);
        e(id, "not-exist", REL_EXPECT, 0.9, Some(json!({"after": ["act.close"], "minMs": 100, "maxMs": 2500, "gone": true})));
        e(id, "change", REL_EXPECT, 0.8, Some(json!({"after": ["act.minimize", "act.maximize"], "minMs": 100, "maxMs": 2500})));
        e(id, "background", REL_HAS_PART, 0.8, Some(json!({"optional": true})));
        e(id, "color.white", REL_HAS_COLOR, 0.6, Some(json!({"optional": true})));
        e(id, "color.black", REL_HAS_COLOR, 0.25, Some(json!({"optional": true})));
    }
    e("desktop.window-header", "color.grey", REL_HAS_COLOR, 0.4, Some(json!({"optional": true})));
    e("desktop.window-header", "color.black", REL_HAS_COLOR, 0.3, Some(json!({"optional": true})));
    e("desktop.window-header", "color.white", REL_HAS_COLOR, 0.3, Some(json!({"optional": true})));
    e("desktop.window-button", "act.close", REL_AFFORDS, 0.9, None);
    for (id, al) in [
        ("desktop.window-button.close", &["close button", "x button"][..]),
        (
            "desktop.window-button.maximize",
            &["maximize button", "square button"][..],
        ),
        (
            "desktop.window-button.minimize",
            &["minimize button", "minus button"][..],
        ),
    ] {
        with_concept(g, id, |c| {
            c.aliases.extend(al.iter().map(|s| s.to_string()));
            c.taskable = true;
        });
    }

    // ---- Colors and background ---------------------------------------------------
    let colors = [
        ("color.black", "black", "the darkest color, no light", "#000000"),
        ("color.white", "white", "the lightest color, all light", "#ffffff"),
        ("color.grey", "grey", "between black and white", "#808080"),
        ("color.light-grey", "light grey", "a grey close to white", "#d0d0d0"),
        ("color.dark-grey", "dark grey", "a grey close to black", "#404040"),
        ("color.red", "red", "the color of blood and stop signs", "#e02020"),
        ("color.green", "green", "the color of plants and go", "#20a020"),
        ("color.blue", "blue", "the color of the sky and links", "#2060e0"),
        ("color.yellow", "yellow", "the color of the sun and warnings", "#f0e000"),
        ("color.orange", "orange", "between yellow and red", "#f08020"),
        ("color.purple", "purple", "between red and blue", "#8020c0"),
        ("color.brown", "brown", "the color of wood and earth", "#805020"),
    ];
    for &(id, name, desc, rgb) in &colors {
        add(id, name, desc, KIND_COLOR, &[attr("rgb", rgb), aliases([name])]);
        e(id, "color", REL_IS_A, 1.0, None);
    }
    add("background", "background", "what is behind everything else on a surface", KIND_DESKTOP, &[aliases(["background"]), taskable()]);
    e("background", "image", REL_IS_A, 0.9, None);
    e("desktop", "background", REL_IS_A, 0.95, None);
    // The background can be given a color; changing it is done through the
    // desktop's settings, a way the concept space does not know yet.
    // The background can be given a color; changing it is done through the
    // desktop's settings, a way the concept space does not know yet.
    for &(to, p) in &[("color.black", 0.5), ("color.blue", 0.2), ("color.orange", 0.05)] {
        e(
            "background",
            to,
            REL_HAS_COLOR,
            p,
            Some(json!({"optional": true, "settable": true})),
        );
    }
    add("desktop.wallpaper", "wallpaper", "the picture shown as the background of the desktop", KIND_DESKTOP, &[aliases(["wallpaper", "desktop background"]), taskable()]);
    e("desktop.wallpaper", "image", REL_IS_A, 1.0, None);
    e("desktop.wallpaper", "background", REL_IS_A, 0.9, None);
    e("desktop", "desktop.wallpaper", REL_HAS_PART, 0.6, Some(json!({"optional": true})));
    for &(to, p) in &[("color.black", 0.35), ("color.blue", 0.2), ("color.green", 0.1)] {
        e(
            "desktop",
            to,
            REL_HAS_COLOR,
            p,
            Some(json!({"optional": true})),
        );
    }
    for &(to, p) in &[
        ("color.grey", 0.5),
        ("color.black", 0.25),
        ("color.light-grey", 0.15),
        ("color.white", 0.1),
    ] {
        e(
            "desktop.panel",
            to,
            REL_HAS_COLOR,
            p,
            Some(json!({"optional": true})),
        );
    }
    for &(to, p) in &[
        ("color.black", 0.5),
        ("color.white", 0.4),
        ("color.dark-grey", 0.3),
    ] {
        e(
            "desktop.label",
            to,
            REL_HAS_COLOR,
            p,
            Some(json!({"optional": true})),
        );
    }
    e("desktop.button", "color.light-grey", REL_HAS_COLOR, 0.5, Some(json!({"optional": true})));
    e("desktop.button", "color.grey", REL_HAS_COLOR, 0.3, Some(json!({"optional": true})));
    // Everything on screen has a color; the regions probers report it.
    // Everything on screen has a color; the regions probers report it.
    for id in [
        "desktop.panel",
        "desktop.window",
        "desktop.window-header",
        "desktop.menu",
        "desktop.button",
    ] {
        e(id, "color", REL_HAS_COLOR, 0.98, None);
    }
}

/// seedWindowPlacement adds the ways a window is placed the way a person does
/// it: centered by moving its header to the middle of the screen, tiled to
/// half the screen beside another window, put over another window, and
/// maximized along one axis. The geometry is kept whole inside the work area
/// (the screen minus panels/taskbars); the window manager applies it exactly
/// and the resulting frame is read back and verified.
pub fn seed_window_placement(g: &Graph) {
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };
    if has(g, "desktop.window") {
        for a in [
            "act.center",
            "act.tile",
            "act.cover",
            "act.resize",
            "act.maximize",
        ] {
            if has(g, a) {
                e("desktop.window", a, REL_AFFORDS, 0.85, None);
            }
        }
    }
    if has(g, "act.center") {
        e(
            "act.center",
            "act.drag",
            REL_MEANS,
            0.85,
            Some(json!({
                "scope": "desktop.window", "target": "desktop.window-header", "corner": "center",
                "note": "a window is centered by dragging its header to the middle of the screen"})),
        );
    }
    if has(g, "act.tile") {
        e(
            "act.tile",
            "act.drag",
            REL_MEANS,
            0.85,
            Some(json!({
                "scope": "desktop.window", "target": "desktop.window-header",
                "note": "windows are placed side by side: each takes half the work area's width, one on the left and one on the right"})),
        );
    }
    if has(g, "act.cover") {
        e(
            "act.cover",
            "act.drag",
            REL_MEANS,
            0.8,
            Some(json!({
                "scope": "desktop.window", "target": "desktop.window-header",
                "note": "a window is put over another: moved and resized to cover half of the other window"})),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// The seeded graph, built once for every check here.
    fn seeded() -> Graph {
        seed_graph()
    }

    /// Go `TestWorldSize`: the seed graph has at least 1000 concepts (the
    /// counts are printed for the port's record).
    #[test]
    fn world_size() {
        let g = seeded();
        let n = g.concept_count();
        let edges = g.edges().len();
        eprintln!("concepts={n} edges={edges}");
        assert!(n >= 1000, "concept space has {n} concepts, want at least 1000");
    }

    /// The seed graph has the size the Go seed aims for (Go `TestWorldSize`:
    /// at least 1000 concepts) and every edge joins two concepts that exist.
    #[test]
    fn seed_graph_is_complete() {
        let g = seeded();
        let concepts = g.concepts();
        assert!(
            concepts.len() >= 1000,
            "concept space has {} concepts, want at least 1000",
            concepts.len()
        );
        let ids: HashSet<&str> = concepts.iter().map(|c| c.id.as_str()).collect();
        for c in &concepts {
            assert!(!c.id.is_empty());
            assert!(!c.name.is_empty(), "concept {} has no name", c.id);
            assert!(
                !c.description.is_empty(),
                "concept {} has no description",
                c.id
            );
            assert!(!c.kind.is_empty(), "concept {} has no kind", c.id);
            assert!(
                c.prior > 0.0 && c.prior <= 1.0,
                "concept {} prior {}",
                c.id,
                c.prior
            );
            assert!(
                c.false_positive > 0.0 && c.false_positive <= 1.0,
                "concept {} false-positive {}",
                c.id,
                c.false_positive
            );
        }
        let edges = g.edges();
        assert!(!edges.is_empty());
        let mut seen: HashSet<&str> = HashSet::new();
        let mut dangling: Vec<&str> = Vec::new();
        for e in &edges {
            if !ids.contains(e.from.as_str()) || !ids.contains(e.to.as_str()) {
                dangling.push(e.id.as_str());
            }
            assert!(seen.insert(e.id.as_str()), "duplicate edge id {}", e.id);
            assert!(
                (0.0..=1.0).contains(&e.p),
                "edge {} p out of range: {}",
                e.id,
                e.p
            );
        }

        // The sizes of the seeded graph (the Go seed builds the same catalog:
        // 10,448 concepts and 18,508 edges, with `seedRootRefusals` adding
        // VLC's refusal edge). Checked against the Go seed file by file:
        // every conceptual add, edge call and seed table matches
        // `backend/internal/execution-engine/concept-space/v1/seed*.go`.
        assert_eq!(concepts.len(), 10448, "seeded concept count");
        assert_eq!(edges.len(), 18508, "seeded edge count");

        // Go's `AddEdge` stores an edge whether or not its concepts exist, so
        // the seed leaves a known set of edges to concepts it never declares:
        // the terminal part vocabulary (its parent `terminal` is the desktop
        // program `desktop.terminal`), the state transitions of entities to
        // states no entity state list has (`es.*.unfocused`/`.unselected`), and
        // the few ids below. Anything else dangling is a seed bug.
        let known = |id: &str| {
            matches!(
                id,
                "act.verify"
                    | "desktop.popup"
                    | "not-clickable"
                    | "pixel.working-area"
                    | "human"
                    | "act.change-theme"
                    | "act.set-wallpaper"
                    | "operator"
                    | "state.current"
                    | "terminal"
            ) || (id.starts_with("es.")
                && (id.ends_with(".unfocused") || id.ends_with(".unselected")))
        };
        for e in &edges {
            if ids.contains(e.from.as_str()) && ids.contains(e.to.as_str()) {
                continue;
            }
            assert!(
                known(&e.from) || known(&e.to),
                "edge {} joins a concept the seed never declares: {} -{}-> {}",
                e.id,
                e.from,
                e.relation,
                e.to
            );
        }
        assert_eq!(dangling.len(), 217, "dangling edges");
    }

    /// Seeding is deterministic: two builds give the same concepts in the same
    /// order and the same edges.
    #[test]
    fn seed_graph_is_deterministic() {
        let a = seeded();
        let b = seeded();
        let ids_a: Vec<String> = a.concepts().iter().map(|c| c.id.clone()).collect();
        let ids_b: Vec<String> = b.concepts().iter().map(|c| c.id.clone()).collect();
        assert_eq!(ids_a, ids_b);
        let edges_a: Vec<String> = a.edges().iter().map(|e| e.id.clone()).collect();
        let edges_b: Vec<String> = b.edges().iter().map(|e| e.id.clone()).collect();
        assert_eq!(edges_a, edges_b);
        for c in a.concepts() {
            let other = b.get(&c.id).expect("same concept ids");
            assert_eq!(c.aliases, other.aliases, "aliases of {}", c.id);
            assert_eq!(c.probers, other.probers, "probers of {}", c.id);
            assert_eq!(c.prior, other.prior, "prior of {}", c.id);
            assert_eq!(c.attributes, other.attributes, "attributes of {}", c.id);
        }
    }

    /// The fundamental concepts and the desktop the seed derives from them.
    #[test]
    fn fundamental_concepts_exist() {
        let g = seeded();
        for id in [
            C_EXIST,
            "not-exist",
            "physical",
            "not-physical",
            "information",
            "action",
            "time",
            "color",
            C_WINDOW,
            C_PANEL,
            C_LABEL,
            C_ICON,
            C_MENU,
            C_ABSTRACT_ACT_CLICK,
        ] {
            assert!(g.get(id).is_some(), "concept {id} missing");
        }
        assert!(g.is_a("desktop.button", "not-physical"));
        assert!(g
            .out("desktop.calculator", REL_HAS_PART)
            .iter()
            .any(|e| e.to == C_WINDOW));
        assert!(g.is_a("app.vlc", "desktop.video-player"));
        assert!(g.is_a("browser.window", C_WINDOW));
        assert!(g.get("app.calculator").map(|c| c.taskable).unwrap_or(false));
    }

    /// The browser and the web are in the concept space as a connected
    /// hierarchy: parts, kinds, what acts on what, and what each action brings
    /// about (Go `TestBrowserAndWebConcepts`).
    #[test]
    fn browser_and_web_concepts() {
        let g = seeded();
        for id in [
            "browser.window", "browser.chrome", "browser.viewport", "browser.tab-bar", "browser.tab",
            "browser.tab-close", "browser.tab-new-button", "browser.tab-loading", "browser.tab-crashed",
            "browser.crash-page", "browser.crash-reload-button", "browser.tab-unresponsive",
            "browser.nav-toolbar", "browser.back-button", "browser.forward-button", "browser.reload-button",
            "browser.url-bar", "browser.url-field", "browser.url-security-indicator", "browser.url-star",
            "browser.url-suggestions", "browser.search-bar", "browser.menu-button", "browser.app-menu",
            "browser.tab-menu", "browser.page-menu", "browser.bookmarks-bar", "browser.find-bar",
            "browser.settings", "browser.settings.privacy", "browser.setting.default-search",
            "browser.internal-page", "browser.page.preferences", "browser.error-page",
            "browser.certificate-warning", "browser.devtools", "browser.scroll", "browser.scrollbar",
            "web.url", "web.domain", "web.tld", "web.url-path", "web.url-query", "web.url-fragment",
            "web.page", "web.page.header", "web.page.nav", "web.page.content", "web.page.link",
            "web.page.html", "web.error-page", "web.error.not-found", "web.error.connection-failed",
            "web.state.loading", "web.state.loaded", "web.state.failed", "web.state.crashed",
            "net.scheme", "net.scheme.https", "net.scheme.http", "net.scheme.about", "net.scheme.chrome",
            "net.http-method", "net.method.get", "net.method.post", "net.header", "net.body",
            "net.status.200", "net.status.404", "net.status.500", "net.redirect", "net.tls",
            "net.tls-handshake", "net.dns-query", "net.tcp-connection", "net.port.443",
            "net.user-agent", "net.session", "net.origin", "net.exchange",
        ] {
            assert!(g.get(id).is_some(), "concept {id:?} missing");
        }
        let has_edge = |from: &str, rel: &str, to: &str| g.out(from, rel).iter().any(|e| e.to == to);
        for (from, rel, to) in [
            ("browser.window", REL_IS_A, C_WINDOW),
            ("browser.tab", REL_IS_A, "desktop.tab"),
            ("browser.url-bar", REL_IS_A, "desktop.address-bar"),
            ("browser.url-bar", REL_HAS_PART, "browser.url-field"),
            ("browser.url-bar", REL_SHOWS, "net.url"),
            ("browser.viewport", REL_SHOWS, "web-page"),
            ("browser.tab-bar", REL_HAS_PART, "browser.tab"),
            ("browser.tab", REL_HAS_PART, "browser.tab-close"),
            ("browser.tab-crashed", REL_IS_A, "web.state.failed"),
            ("browser.crash-page", REL_HAS_PART, "browser.crash-reload-button"),
            ("browser.menu-button", REL_EXPECT, "browser.app-menu"),
            ("browser.app-menu", REL_IS_A, C_MENU),
            ("browser.url-bar", REL_EXPECT, "web-page"),
            ("browser.scroll", REL_IS_A, "act.scroll"),
            ("browser.viewport", REL_AFFORDS, "browser.scroll"),
            ("desktop.web-browser", REL_IS_A, "net.client"),
            ("desktop.web-browser", REL_SHOWS, "web-page"),
            ("web.url", REL_IS_A, "net.url"),
            ("web.url", REL_HAS_PART, "net.scheme"),
            ("web.url", REL_HAS_PART, "web.domain"),
            ("web.page", REL_IS_A, "web.document"),
            ("web.page", REL_HAS_PART, "web.page.content"),
            ("web.page.link", REL_AFFORDS, "act.click"),
            ("web.error.not-found", REL_REQUIRES, "net.status.404"),
            ("net.scheme.https", REL_REQUIRES, "net.tls"),
            ("net.https", REL_REQUIRES, "net.tls"),
            ("net.http", REL_REQUIRES, "net.tcp-connection"),
            ("net.request", REL_HAS_PART, "net.http-method"),
            ("net.response", REL_HAS_PART, "net.status-code"),
            ("net.client", REL_CAUSES, "net.request"),
            ("net.server", REL_CAUSES, "net.response"),
            ("net.exchange", REL_HAS_PART, "net.request"),
            ("net.exchange", REL_HAS_PART, "net.response"),
        ] {
            assert!(has_edge(from, rel, to), "missing edge {from} -{rel}-> {to}");
        }
        // Browser requests resolve to the browser concepts.
        for (text, concept, action) in [
            ("open browser settings", "browser.settings", "act.open"),
            ("open browser", "desktop.web-browser", "act.open"),
            ("type in the url bar", "desktop.address-bar", "act.type"),
        ] {
            let res = resolve_local(&g, text);
            assert!(
                res.as_ref().map(|r| r.concept_id == concept && r.action_id == action).unwrap_or(false),
                "{text:?} → {res:?}, want {concept}/{action}"
            );
        }
        // Requirements of a visual browser concept are ordered by probability.
        let reqs = g.requirements("browser.url-bar");
        assert!(!reqs.is_empty(), "browser.url-bar has no requirements");
        for i in 1..reqs.len() {
            assert!(reqs[i].p <= reqs[i - 1].p, "requirements not ordered by probability");
        }
    }

    /// Fixes for the bugs the corpus exposed: an action alias must not steal the
    /// start of an object's name, a wait has a duration and not a digit key,
    /// and a shift named with pixels is not a side to jump to (Go
    /// `TestResolverFixesFromTheCorpus`).
    #[test]
    fn resolver_fixes_from_the_corpus() {
        let g = seeded();
        let res = resolve_local(&g, "change the desktop background to red").expect("desktop background change");
        assert!(
            res.concept_id == "desktop.wallpaper"
                && res.action_id == "act.set"
                && res.params.get("value").and_then(|v| v.as_str()) == Some("color.red"),
            "desktop background change → {:?}",
            res
        );
        let res = resolve_local(&g, "wait for 5 minutes").expect("wait 5 minutes");
        assert!(
            res.action_id == "act.wait"
                && res.concept_id == "display"
                && res.params.get("ms").and_then(|v| v.as_i64()) == Some(300000),
            "wait 5 minutes → {:?}",
            res
        );
        let res = resolve_local(&g, "move the window to the left on 300 pixels").expect("move 300 pixels");
        assert!(
            res.action_id == "act.move" && res.params.get("dx").and_then(|v| v.as_i64()) == Some(-300),
            "move 300 pixels → {:?}",
            res
        );
        // A bare side is a place, not a shift.
        let res = resolve_local(&g, "move the terminal window to the left").expect("move to the left");
        assert!(
            res.params.get("corner").and_then(|v| v.as_str()) == Some("left-center")
                && res.params.get("dx").is_none(),
            "move to the left → {:?}",
            res
        );
        // A misspelling one slip away from a known word is read as that word.
        for (text, concept, action) in [
            ("open a mneu", C_MENU, "act.open"),
            ("close temirnal window", "desktop.terminal", "act.close"),
            ("open file manger", "desktop.file-manager", "act.open"),
            ("chnage workspace", "fn.switch-workspace", "act.switch-workspace"),
        ] {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("typo {text:?} → nil, want {concept}/{action}"));
            assert_eq!(res.action_id, action, "typo {text:?} → {res:?}, want {action}");
        }
        // Unknown words are not turned into something else.
        let res = resolve_local(&g, "open the blah").expect("unknown word mangled");
        assert_eq!(res.concept_id, "display", "unknown word mangled: {:?}", res);
        let res = resolve_local(&g, "change workspace").expect("change workspace");
        assert_eq!(res.action_id, "act.switch-workspace", "change workspace → {:?}", res);
        let res = resolve_local(&g, "open a menu").expect("open a menu");
        assert!(
            res.concept_id == C_MENU && res.action_id == "act.open",
            "open a menu → {:?}",
            res
        );
    }

    /// The file manager seed wires the functions to their ways and the file
    /// manager to its programs (Go `TestFileManagerConcepts`).
    #[test]
    fn file_manager_concepts() {
        let g = seeded();
        let has_edge = |from: &str, rel: &str, to: &str| {
            g.out(from, rel).iter().any(|e| e.to == to)
        };
        assert!(has_edge("app.thunar", REL_IS, "desktop.file-manager"));
        assert!(has_edge("app.thunar", REL_EXCLUDES, "fm.tab"));
        assert!(has_edge("app.dolphin", REL_SHOWS, "fm.dual-pane"));
        assert!(has_edge("app.nautilus", REL_SHOWS, "fm.tab-bar"));
        assert!(has_edge("fn.create-folder", REL_MEANS, "act.key"));
        let key_of = |goal: &str| {
            g.out(goal, REL_MEANS)
                .iter()
                .map(|e| e.meta_string("key"))
                .find(|k| !k.is_empty())
                .unwrap_or_default()
        };
        assert_eq!(key_of("fn.create-folder"), "ctrl+shift+n");
        assert_eq!(key_of("fn.rename-file"), "f2");
        assert_eq!(key_of("fn.delete-file"), "delete");
        assert_eq!(key_of("fn.search-files"), "ctrl+f");
        assert_eq!(key_of("fn.toggle-hidden"), "ctrl+h");
    }

    /// `sprintf1`/`sprintf2` replace only the template's own placeholders: a
    /// `%s` inside an argument stays literal (Go's `fmt.Sprintf`).
    #[test]
    fn sprintf_leaves_arguments_literal() {
        assert_eq!(sprintf1("for d in %s; do x; done", "a b"), "for d in a b; do x; done");
        assert_eq!(sprintf2("Neovim: %s — %s", ":%s/pat/rep/g", "replaces"), "Neovim: :%s/pat/rep/g — replaces");
        assert_eq!(sprintf2("%s/%s", "%s", "x"), "%s/x");
        assert_eq!(sprintf1("100%% %s", "ok"), "100% ok");
        assert_eq!(sprintf1("no verb", "x"), "no verb");
    }

    /// Dumps the seeded graph as JSON to the path in `$TH_DUMP_SEED` for a
    /// diff against the Go seed (the audit scaffold). No-op without the env
    /// var.
    #[test]
    fn dump_seed_graph() {
        let Ok(path) = std::env::var("TH_DUMP_SEED") else { return };
        let g = seeded();
        let opt_list = |l: &Vec<String>| -> serde_json::Value {
            if l.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::json!(l)
            }
        };
        let mut concepts = Vec::new();
        for c in g.concepts() {
            concepts.push(serde_json::json!({
                "id": c.id,
                "name": c.name,
                "description": c.description,
                "kind": c.kind,
                "aliases": opt_list(&c.aliases),
                "probers": opt_list(&c.probers),
                "prior": c.prior,
                "falsePositive": c.false_positive,
                "assumed": c.assumed,
                "salient": c.salient,
                "taskable": c.taskable,
                "passive": c.passive,
                "hidden": c.hidden,
                "attributes": if c.attributes.is_empty() { serde_json::Value::Null } else { serde_json::json!(c.attributes) },
                "entropy": match &c.entropy { None => serde_json::Value::Null, Some(v) => serde_json::json!(v) },
                "geometry": match &c.geometry { None => serde_json::Value::Null, Some(v) => serde_json::json!(v) },
            }));
        }
        let mut edges = Vec::new();
        for e in g.edges() {
            edges.push(serde_json::json!({
                "id": e.id,
                "from": e.from,
                "to": e.to,
                "relation": e.relation,
                "p": e.p,
                "optional": e.optional,
                "meta": if e.meta.is_empty() { serde_json::Value::Null } else { serde_json::json!(e.meta) },
            }));
        }
        let out = serde_json::json!({"concepts": concepts, "edges": edges});
        std::fs::write(&path, serde_json::to_string_pretty(&out).unwrap()).unwrap();
        eprintln!("wrote {}", path);
    }
}
