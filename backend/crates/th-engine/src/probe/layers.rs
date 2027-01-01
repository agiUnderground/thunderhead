//! Port of `backend/internal/execution-engine/concept-space/v1/layers.go`.
//!
//! A desktop is a stack of layers: the desktop at the bottom, then panels and
//! icons, application windows and dialogs, and menus, popups and the cursor
//! over everything. The layers are not just a list of rectangles: the visible
//! part of each one is what remains after the opaque layers above it are
//! subtracted. A dialog with a window in front of its middle therefore has two
//! disconnected visible fragments, not one rectangle in the middle of the
//! screen.
//!
//! The model is built from two independent sources:
//!   - the X11 window manager's list (geometry, stacking order, transient
//!     parents, window types and states), when available;
//!   - the probers' pixel evidence (windows, dialogs, menus, panels, icons).
//!
//! Either source alone is enough. X11 contributes true stacking order and
//! hidden windows; pixels contribute what the window manager does not know
//! (client-side menus, browser tabs replacing content, an occluded dialog
//! reconstructed from its fragments). The model never mutates the screen.

use crate::*;

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The kind of a layer: its role in the scene (`LAYER_*`).
pub type LayerKind = String;

/// The screen's background surface.
pub const LAYER_DESKTOP: &str = "desktop";
/// A panel or dock at a screen edge.
pub const LAYER_PANEL: &str = "panel";
/// An icon on the desktop.
pub const LAYER_ICON: &str = "icon";
/// An application window.
pub const LAYER_WINDOW: &str = "window";
/// A dialog.
pub const LAYER_DIALOG: &str = "dialog";
/// A menu.
pub const LAYER_MENU: &str = "menu";
/// A right-click menu.
pub const LAYER_CONTEXT_MENU: &str = "context-menu";
/// A window's own menu (menu bar dropdown).
pub const LAYER_WINDOW_MENU: &str = "window-menu";
/// A popup.
pub const LAYER_POPUP: &str = "popup";
/// A tooltip or notification.
pub const LAYER_TOOLTIP: &str = "tooltip";
/// The mouse cursor.
pub const LAYER_CURSOR: &str = "cursor";

/// One stackable object on screen. `rect` is its full geometric extent;
/// `visible_rects` is the exact (disjoint) part of `rect` not covered by an
/// opaque layer above it; `visible_fragments` are the connected components of
/// that visible part (their bounding boxes). A split layer has two or more
/// fragments — e.g. a dialog behind a window crossing its middle.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Layer {
    pub id: String,
    pub kind: LayerKind,
    /// for menus: context-menu, window-menu, dropdown, menu
    #[serde(skip_serializing_if = "String::is_empty")]
    pub role: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub concept_id: String,
    pub rect: Rect,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub visible_rects: Vec<Rect>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub visible_fragments: Vec<Rect>,
    pub visible_area: i32,
    pub occlusion: f64,
    pub split: bool,
    pub fully_occluded: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub inferred: bool,
    pub opaque: bool,
    pub z: i32,
    #[serde(skip_serializing_if = "is_zero")]
    pub stack_rank: i32,

    #[serde(skip_serializing_if = "String::is_empty")]
    pub parent_id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub covers: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub covered_by: Vec<String>,

    #[serde(skip_serializing_if = "is_zero")]
    pub window_id: u32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub class: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub instance: String,
    #[serde(rename = "type", skip_serializing_if = "String::is_empty")]
    pub type_: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub confidence: f64,

    // Window geometry inside the layer. The working area is what remains
    // below the title bar, menu bar/toolbar and browser chrome.
    #[serde(skip_serializing_if = "is_zero")]
    pub chrome_height: i32,
    #[serde(skip_serializing_if = "Rect::is_empty")]
    pub chrome: Rect,
    #[serde(skip_serializing_if = "Rect::is_empty")]
    pub working_area: Rect,
    #[serde(skip_serializing_if = "is_false")]
    pub overlay: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub covers_working_area: bool,
    #[serde(skip_serializing_if = "is_zero")]
    pub working_area_coverage: f64,

    // Content change is measured against the previous frame: a browser tab
    // switch replaces the working area while the chrome stays put. That is a
    // new content layer inside the same window, not a new window.
    #[serde(skip_serializing_if = "is_false")]
    pub content_changed: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub tab_switch: bool,
    #[serde(skip_serializing_if = "is_zero")]
    pub working_area_changed: f64,
    #[serde(skip_serializing_if = "is_zero")]
    pub chrome_changed: f64,

    // Internal build data.
    /// Build order (semantic tier + index) before Z is numbered.
    #[serde(skip)]
    pub(crate) order: i32,
    /// The evidence this layer was built from.
    #[serde(skip)]
    #[allow(dead_code)]
    evidence: Vec<Arc<Evidence>>,
    #[serde(skip)]
    concepts: Vec<String>,
    #[serde(skip)]
    probers: Vec<String>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero<T: PartialEq + Default + Copy>(v: &T) -> bool {
    *v == T::default()
}

/// The per-frame stack, sorted bottom to top.
#[derive(Debug, Default)]
pub struct LayerModel {
    pub w: i32,
    pub h: i32,
    /// The layers, bottom to top.
    pub layers: Vec<Layer>,
    /// Index into `layers` by layer id.
    by_id: HashMap<String, usize>,
    /// Index into `layers` by X11 window id.
    by_window: HashMap<u32, usize>,
}

/// The lazily built layer model of an observation (cached until new evidence
/// arrives); kept behind the observation's `layers_cache` mutex.
#[derive(Debug, Default)]
pub struct LayersCache {
    pub model: Option<Arc<LayerModel>>,
    pub at: i64,
    pub announced: bool,
}

impl Observation {
    /// The layer model of this observation (built lazily and cached until new
    /// evidence arrives).
    pub fn layers(&self) -> Arc<LayerModel> {
        if self.w <= 0 || self.h <= 0 {
            return Arc::new(LayerModel::default());
        }
        let cache = self.layers_cache.lock().unwrap_or_else(|e| e.into_inner());
        let seq = self.evidence_seq();
        if let Some(m) = &cache.model
            && cache.at == seq
        {
            return m.clone();
        }
        // The build reads evidence (which takes the observation's own lock):
        // the cache lock is not held across it.
        drop(cache);
        let m = Arc::new(build_layer_model(self, true, 0));
        let mut cache = self.layers_cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.model = Some(m.clone());
        cache.at = seq;
        m
    }

    /// Builds the layer model, annotates the evidence of this frame with layer
    /// facts (visibility, fragments, occlusion, overlays) and publishes the
    /// layer evidence once. It is called after a full observation; probers and
    /// evaluators can also call [`Observation::layers`] without publishing
    /// anything.
    pub fn refresh_layers(&self, _s: Option<&Space>) -> Arc<LayerModel> {
        if self.w <= 0 || self.h <= 0 {
            return Arc::new(LayerModel::default());
        }
        let m = Arc::new(build_layer_model(self, true, 0));
        self.annotate_layer_evidence(&m);
        let mut cache = self.layers_cache.lock().unwrap_or_else(|e| e.into_inner());
        if !cache.announced {
            cache.announced = true;
            drop(cache);
            for ev in self.layer_evidence(&m) {
                if ev.conf > 0.0 {
                    self.add(ev);
                }
            }
            cache = self.layers_cache.lock().unwrap_or_else(|e| e.into_inner());
        }
        cache.at = self.evidence_seq();
        cache.model = Some(m.clone());
        m
    }
}

// ---------- geometry ----------

/// Removes `cover` from `r`, splitting `r` into up to four disjoint
/// rectangles.
pub fn subtract_rect(r: Rect, cover: Rect) -> Vec<Rect> {
    if r.is_empty() || cover.is_empty() || !r.overlaps(&cover) {
        return vec![r];
    }
    let mut out: Vec<Rect> = Vec::with_capacity(4);
    if cover.y0 > r.y0 {
        out.push(Rect::new(r.x0, r.y0, r.x1, r.y1.min(cover.y0)));
    }
    if cover.y1 < r.y1 {
        out.push(Rect::new(r.x0, r.y0.max(cover.y1), r.x1, r.y1));
    }
    let (my0, my1) = (r.y0.max(cover.y0), r.y1.min(cover.y1));
    if my1 > my0 {
        if cover.x0 > r.x0 {
            out.push(Rect::new(r.x0, my0, r.x1.min(cover.x0), my1));
        }
        if cover.x1 < r.x1 {
            out.push(Rect::new(r.x0.max(cover.x1), my0, r.x1, my1));
        }
    }
    out.into_iter().filter(|q| q.area() > 0).collect()
}

/// Removes every cover from `r` in order, returning disjoint visible
/// rectangles.
pub fn subtract_rects(r: Rect, covers: &[Rect]) -> Vec<Rect> {
    let mut cur = vec![r];
    for c in covers {
        if c.is_empty() {
            continue;
        }
        let mut next: Vec<Rect> = Vec::with_capacity(cur.len() + 2);
        for q in &cur {
            next.extend(subtract_rect(*q, *c));
        }
        cur = next;
        if cur.is_empty() {
            break;
        }
    }
    cur
}

/// Reports whether two rectangles share an area or a positive length of edge
/// (4-connectivity). Corner-only contact is not connected.
fn rects_touch(a: &Rect, b: &Rect) -> bool {
    if a.intersection(&b).area() > 0 {
        return true;
    }
    if (a.x1 == b.x0 || b.x1 == a.x0) && a.y1.min(b.y1) > a.y0.max(b.y0) {
        return true;
    }
    if (a.y1 == b.y0 || b.y1 == a.y0) && a.x1.min(b.x1) > a.x0.max(b.x0) {
        return true;
    }
    false
}

/// Groups disjoint visible rectangles into connected fragments and returns
/// their bounding boxes (largest first).
fn fragments_of_visible(rects: &[Rect]) -> Vec<Rect> {
    if rects.is_empty() {
        return Vec::new();
    }
    let mut parent: Vec<usize> = (0..rects.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for i in 0..rects.len() {
        for j in i + 1..rects.len() {
            if rects_touch(&rects[i], &rects[j]) {
                let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                if a != b {
                    parent[b] = a;
                }
            }
        }
    }
    let mut boxes: HashMap<usize, Rect> = HashMap::new();
    let mut areas: HashMap<usize, i32> = HashMap::new();
    for (i, r) in rects.iter().enumerate() {
        let root = find(&mut parent, i);
        let b = boxes.entry(root).or_insert(*r);
        if r.x0 < b.x0 {
            b.x0 = r.x0;
        }
        if r.y0 < b.y0 {
            b.y0 = r.y0;
        }
        if r.x1 > b.x1 {
            b.x1 = r.x1;
        }
        if r.y1 > b.y1 {
            b.y1 = r.y1;
        }
        *areas.entry(root).or_insert(0) += r.area();
    }
    let mut out: Vec<Rect> = boxes
        .into_iter()
        .filter(|(root, _b)| areas.get(root).copied().unwrap_or(0) > 0)
        .map(|(_root, b)| b)
        .collect();
    out.sort_by(|a, b| b.area().cmp(&a.area()));
    out
}

// ---------- layer model methods ----------

impl LayerModel {
    fn index_of(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    /// A layer by id (none when absent).
    pub fn find(&self, id: &str) -> Option<&Layer> {
        self.index_of(id).map(|i| &self.layers[i])
    }

    /// The layer of an X11 window id (none when absent).
    pub fn find_window(&self, id: u32) -> Option<&Layer> {
        self.by_window.get(&id).map(|i| &self.layers[*i])
    }

    /// The layers of one kind, bottom to top.
    pub fn layers_of_kind(&self, k: &str) -> Vec<&Layer> {
        self.layers.iter().filter(|l| l.kind == k).collect()
    }

    /// The topmost layer containing (x,y), or none.
    pub fn top_at(&self, x: i32, y: i32) -> Option<&Layer> {
        self.layers.iter().rev().find(|l| l.rect.contains_point(x, y))
    }

    /// The topmost opaque layer containing (x,y), or none.
    pub fn top_opaque_at(&self, x: i32, y: i32) -> Option<&Layer> {
        self.layers.iter().rev().find(|l| l.opaque && l.rect.contains_point(x, y))
    }

    /// The opaque layers above `above_z` that overlap `r`, topmost first.
    pub fn covering(&self, r: Rect, above_z: i32) -> Vec<&Layer> {
        if r.is_empty() {
            return Vec::new();
        }
        self.layers
            .iter()
            .rev()
            .filter(|l| {
                // the base surface never occludes anything above it
                l.kind != LAYER_DESKTOP && l.z > above_z && l.opaque && l.rect.overlaps(&r)
            })
            .collect()
    }

    /// The visible pieces of `r` when every opaque layer above `above_z` is
    /// subtracted, and the fraction of `r` they hide.
    pub fn visibility(&self, r: Rect, above_z: i32) -> (Vec<Rect>, f64) {
        let r = r.clamp(self.w, self.h);
        if r.is_empty() {
            return (Vec::new(), 1.0);
        }
        let covers = self.covering(r, above_z);
        let rects: Vec<Rect> = covers.iter().map(|c| c.rect).collect();
        let vis = subtract_rects(r, &rects);
        let area: i32 = vis.iter().map(|v| v.area()).sum();
        (vis, clamp01(1.0 - area as f64 / r.area() as f64))
    }

    /// A clickable point inside `r` that is not covered by an opaque layer
    /// above `above_z`. When `prefer` is given and visible, it is kept;
    /// otherwise the centre of the largest visible piece is used.
    pub fn visible_point(&self, r: Rect, above_z: i32, prefer: Option<Point>) -> Option<Point> {
        let r = r.clamp(self.w, self.h);
        if r.is_empty() {
            return None;
        }
        let (vis, _) = self.visibility(r, above_z);
        let mut best = Rect::default();
        for q in &vis {
            if q.area() <= 0 {
                continue;
            }
            if let Some(p) = prefer
                && q.contains_point(p.x, p.y)
            {
                return Some(p);
            }
            if q.area() > best.area() {
                best = *q;
            }
        }
        if best.area() <= 0 {
            return None;
        }
        let (mut cx, mut cy) = best.center();
        // Stay off a one-pixel sliver edge when the piece is big enough.
        if best.w() >= 6 {
            cx = (best.x0 + 2).max((best.x1 - 3).min(cx));
        }
        if best.h() >= 6 {
            cy = (best.y0 + 2).max((best.y1 - 3).min(cy));
        }
        Some(Point::new(cx, cy))
    }

    /// The layer an arbitrary rectangle belongs to: an exact layer first, else
    /// the lowest layer containing its centre (the object the target is part
    /// of, rather than an overlay covering it), else the desktop.
    pub fn owner(&self, r: Rect) -> Option<&Layer> {
        if r.is_empty() {
            return None;
        }
        let mut exact: Option<usize> = None;
        let mut containing: Option<usize> = None;
        let mut best_iou = 0.0;
        for (i, l) in self.layers.iter().enumerate() {
            if l.kind == LAYER_DESKTOP || l.kind == LAYER_CURSOR {
                continue;
            }
            let iou = l.rect.iou(&r);
            if iou > best_iou && iou >= 0.6 {
                best_iou = iou;
                exact = Some(i);
            }
            let (cx, cy) = r.center();
            if l.rect.contains_point(cx, cy)
                && containing.is_none_or(|c| l.z < self.layers[c].z)
            {
                containing = Some(i);
            }
        }
        if let Some(i) = exact {
            return Some(&self.layers[i]);
        }
        if let Some(i) = containing {
            return Some(&self.layers[i]);
        }
        self.layers.iter().find(|l| l.kind == LAYER_DESKTOP)
    }

    /// [`LayerModel::owner`] with the target concept's kind as a hint. A menu
    /// entry belongs to the menu it is in, a window button to the window it is
    /// on, and a dialog to the dialog layer (never to the window covering it).
    pub fn owner_for_concept(&self, r: Rect, concept_id: &str) -> Option<&Layer> {
        if r.is_empty() {
            return None;
        }
        let cid = concept_id.to_lowercase();
        let is_menu = cid == C_MENU
            || cid == "desktop.context-menu"
            || cid == "desktop.dropdown"
            || cid == "desktop.applications-menu"
            || cid == "ui.window-menu"
            || cid == "desktop.menu-entry"
            || cid.contains("menu")
            || cid.contains("dropdown");
        let is_icon = cid == C_ICON || cid.contains("launcher");
        let is_panel = cid == C_PANEL
            || cid == "desktop.dock"
            || cid.contains("panel-button")
            || cid == C_APPLICATIONS_BUTTON
            || cid.contains("applications-button");
        let is_dialog = cid == "desktop.dialog";
        let is_window = cid == C_WINDOW
            || cid == "desktop.window-header"
            || cid == "desktop.window-content"
            || cid == "fm.working-area"
            || cid.contains("window-button")
            || cid.contains("window-title")
            || cid.contains("window-border");
        let (cx, cy) = r.center();
        if is_menu {
            let mut best: Option<usize> = None;
            for (i, l) in self.layers.iter().enumerate() {
                if l.kind != LAYER_MENU && l.kind != LAYER_CONTEXT_MENU && l.kind != LAYER_WINDOW_MENU && l.kind != LAYER_POPUP {
                    continue;
                }
                if l.rect.contains_rect(&r) || l.rect.contains_point(cx, cy) {
                    if best.is_none_or(|b| l.z > self.layers[b].z) {
                        best = Some(i);
                    }
                }
            }
            if let Some(i) = best {
                return Some(&self.layers[i]);
            }
        } else if is_icon {
            let mut best: Option<usize> = None;
            for (i, l) in self.layers.iter().enumerate() {
                if l.kind != LAYER_ICON {
                    continue;
                }
                if (l.rect.iou(&r) >= 0.5 || l.rect.contains_point(cx, cy))
                    && best.is_none_or(|b| l.rect.iou(&r) > self.layers[b].rect.iou(&r))
                {
                    best = Some(i);
                }
            }
            if let Some(i) = best {
                return Some(&self.layers[i]);
            }
        } else if is_panel {
            for l in &self.layers {
                if l.kind == LAYER_PANEL && (l.rect.contains_rect(&r) || l.rect.contains_point(cx, cy)) {
                    return Some(l);
                }
            }
        } else if is_dialog || is_window {
            let mut best: Option<usize> = None;
            let mut best_score = 0.0;
            for (i, l) in self.layers.iter().enumerate() {
                if is_dialog && l.kind != LAYER_DIALOG {
                    continue;
                }
                if is_window && l.kind != LAYER_WINDOW && l.kind != LAYER_DIALOG {
                    continue;
                }
                let mut score = l.rect.iou(&r);
                if l.rect.contains_rect(&r) {
                    score = score.max(0.4 + 0.4 * r.area() as f64 / 1.max(l.rect.area()) as f64);
                }
                if score > best_score {
                    best_score = score;
                    best = Some(i);
                }
            }
            if let Some(i) = best {
                return Some(&self.layers[i]);
            }
        } else if cid == "desktop" || cid == "background" {
            if let Some(l) = self.layers.iter().find(|l| l.kind == LAYER_DESKTOP) {
                return Some(l);
            }
        }
        self.owner(r)
    }

    /// The layer a recognized instance belongs to: the layer its evidence was
    /// annotated with when the layer model read the frame (the window the text
    /// was read from), else the window the manager lists by its id, else for a
    /// thing read from pixels the topmost window whose pixels are at its place
    /// (stacked windows share a rectangle: a browser's address bar lies in the
    /// browser window, not in the terminal under it), else the owner of its
    /// rectangle for its concept.
    pub fn owner_of_instance(&self, inst: &Instance) -> Option<&Layer> {
        if let Some(anchor) = inst.anchor.as_ref()
            && let Some(Value::String(lid)) = anchor.details.get("layerId")
            && !lid.is_empty()
        {
            // A pixel layer inferred inside the page (a shape the probers
            // took for a window) lies under the real window and must not
            // own the browser's own chrome: only a real (non-inferred) layer
            // the evidence was read from owns the rectangle.
            if let Some(l) = self.find(lid)
                && l.kind != LAYER_DESKTOP
                && !l.inferred
            {
                return Some(l);
            }
        }
        let wid = x11_window_id_of(inst);
        if wid != 0
            && let Some(l) = self.find_window(wid)
        {
            return Some(l);
        }
        if !layer_owned_by_concept(&inst.concept_id) {
            let (cx, cy) = inst.rect.center();
            if let Some(l) = self.top_window_at(cx, cy) {
                return Some(l);
            }
        }
        self.owner_for_concept(inst.rect, &inst.concept_id)
    }

    /// The highest window or dialog layer that contains the point: the window
    /// whose pixels are at that point when windows are stacked.
    fn top_window_at(&self, x: i32, y: i32) -> Option<&Layer> {
        let mut best: Option<&Layer> = None;
        for l in &self.layers {
            if l.kind != LAYER_WINDOW && l.kind != LAYER_DIALOG {
                continue;
            }
            if l.rect.contains_point(x, y) && best.is_none_or(|b| l.z > b.z) {
                best = Some(l);
            }
        }
        best
    }

    /// A visible click target inside `r`, subtracting the layers above
    /// `owner`. With `owner` none, the rectangle's own layer (if any) is used,
    /// else every opaque layer counts as above it.
    pub fn click_point_for(&self, r: Rect, owner: Option<&Layer>, prefer: Option<Point>) -> Option<Point> {
        let mut above_z = -1;
        let owner = match owner {
            Some(o) => Some(o),
            None => self.owner(r),
        };
        if let Some(o) = owner {
            above_z = o.z;
        }
        self.visible_point(r, above_z, prefer)
    }

    /// The layer with the highest IoU >= `min_iou` for `r`.
    pub fn layer_at(&self, r: Rect, min_iou: f64) -> Option<&Layer> {
        if r.is_empty() {
            return None;
        }
        let mut best: Option<&Layer> = None;
        let mut best_score = min_iou;
        for l in &self.layers {
            if l.kind == LAYER_DESKTOP || l.kind == LAYER_CURSOR {
                continue;
            }
            let mut score = l.rect.iou(&r);
            if l.rect.contains_rect(&r) {
                score = score.max(0.75 * r.area() as f64 / 1.max(l.rect.area()) as f64);
            }
            if score > best_score {
                best_score = score;
                best = Some(l);
            }
        }
        best
    }

    /// The opaque layers above `owner` that cover part of `r`.
    pub fn occluders(&self, r: Rect, owner: Option<&Layer>) -> Vec<&Layer> {
        let above_z = owner.map_or(-1, |o| o.z);
        self.covering(r, above_z)
    }

    /// The layer of the previous frame that is the same object as `l`: the
    /// same window id, else a compatible kind with nearly the same rectangle.
    fn match_layer(&self, l: &Layer) -> Option<&Layer> {
        if l.window_id != 0
            && let Some(x) = self.find_window(l.window_id)
        {
            return Some(x);
        }
        self.layers.iter().find(|x| {
            layer_kinds_compatible(&x.kind, &l.kind)
                && (x.rect.iou(&l.rect) >= 0.80
                    || x.rect.iou(&l.rect) >= 0.6 && (x.rect.x0 - l.rect.x0).abs() <= 8 && (x.rect.y0 - l.rect.y0).abs() <= 8)
        })
    }

    /// Rebuilds the id and window indexes after `layers` was reordered or
    /// filtered.
    fn reindex(&mut self) {
        self.by_id.clear();
        self.by_window.clear();
        for (i, l) in self.layers.iter().enumerate() {
            self.by_id.insert(l.id.clone(), i);
            if l.window_id != 0 {
                self.by_window.insert(l.window_id, i);
            }
        }
    }

    fn add_model_layer(&mut self, l: Layer) {
        if l.id.is_empty() {
            return;
        }
        if let Some(&i) = self.by_id.get(&l.id) {
            // Same id: merge into the existing layer.
            merge_layer_data(&mut self.layers[i], l);
            return;
        }
        self.by_id.insert(l.id.clone(), self.layers.len());
        self.layers.push(l);
    }

    /// The layer of this (partly built) model a previous-frame layer is the
    /// same object as; the index into `layers`.
    fn match_layer_index(&self, l: &Layer) -> Option<usize> {
        if l.window_id != 0
            && let Some(&i) = self.by_window.get(&l.window_id)
        {
            return Some(i);
        }
        self.layers.iter().position(|x| {
            layer_kinds_compatible(&x.kind, &l.kind)
                && (x.rect.iou(&l.rect) >= 0.80
                    || x.rect.iou(&l.rect) >= 0.6 && (x.rect.x0 - l.rect.x0).abs() <= 8 && (x.rect.y0 - l.rect.y0).abs() <= 8)
        })
    }

    fn sort_by_order(&mut self) {
        self.layers.sort_by(|a, b| {
            a.order.cmp(&b.order)
                .then_with(|| layer_kind_priority(&a.kind).cmp(&layer_kind_priority(&b.kind)))
                .then_with(|| a.stack_rank.cmp(&b.stack_rank))
                .then_with(|| a.id.cmp(&b.id))
        });
        self.reindex();
    }
}

/// Reports whether a concept names the layer it is part of (a window, a
/// dialog, a menu, an icon, a panel): those are matched to their own kind of
/// layer by [`LayerModel::owner_for_concept`]. Every other thing (a label, a
/// button, a page link, a browser's address bar) lies in whatever window is on
/// top of its place.
fn layer_owned_by_concept(concept_id: &str) -> bool {
    let cid = concept_id.to_lowercase();
    cid == C_MENU
        || cid == "desktop.context-menu"
        || cid == "desktop.dropdown"
        || cid == "desktop.applications-menu"
        || cid == "ui.window-menu"
        || cid == "desktop.menu-entry"
        || cid.contains("menu")
        || cid.contains("dropdown")
        || cid == C_ICON
        || cid.contains("launcher")
        || cid == C_PANEL
        || cid == "desktop.dock"
        || cid.contains("panel-button")
        || cid == C_APPLICATIONS_BUTTON
        || cid.contains("applications-button")
        || cid == "desktop.dialog"
        || cid == C_WINDOW
        || cid == "desktop.window-header"
        || cid == "desktop.window-content"
        || cid == "fm.working-area"
        || cid.contains("window-button")
        || cid.contains("window-title")
        || cid.contains("window-border")
}

// ---------- building ----------

/// Builds the layer model of a frame. `with_prev` compares with the previous
/// frame (content changes, temporal occlusion); `depth` bounds the recursion
/// into previous frames.
fn build_layer_model(o: &Observation, with_prev: bool, depth: i32) -> LayerModel {
    let mut m = LayerModel { w: o.w, h: o.h, ..Default::default() };
    if o.w <= 0 || o.h <= 0 {
        return m;
    }
    let (cur_desktop, _) = x11_desktops(o);
    let ws = x11_windows_of(o);

    // 1. The window manager's layers, carrying its true stacking order.
    let mut x11_idx = 0;
    for w in &ws {
        if w.minimized || w.width < 20 || w.height < 20 {
            continue;
        }
        if w.desktop >= 0 && cur_desktop >= 0 && w.desktop != cur_desktop {
            continue; // on another virtual desktop
        }
        if !w.override_redirect && w.class.is_empty() && w.instance.is_empty() && w.title.trim().is_empty() {
            continue; // a WM frame or an unnamed helper, not a visible window
        }
        let r = w.rect().clamp(o.w, o.h);
        if r.is_empty() {
            continue;
        }
        let kind = x11_layer_kind(w);
        if kind == LAYER_DESKTOP {
            continue; // the screen's background is added below
        }
        let mut l = Layer {
            id: format!("x11:{}", w.id),
            kind: kind.clone(),
            concept_id: layer_concept_for_kind(&kind).to_string(),
            rect: r,
            window_id: w.id,
            title: w.title.clone(),
            class: w.class.clone(),
            instance: w.instance.clone(),
            type_: w.type_.clone(),
            stack_rank: w.stack_rank,
            source: "x11".to_string(),
            confidence: 0.95,
            opaque: !(w.opacity_known && w.opacity < 0.98),
            ..Default::default()
        };
        if kind == LAYER_PANEL && !w.below {
            // A panel sits above the windows and dialogs on the desktop (a
            // maximized window's work area ends at the panel; the panel is
            // never covered by it). Menus, tooltips and the cursor open above
            // the panel. The panel window manager rect may include a shadow
            // reaching past the work area: cut it to the work area edge so the
            // visible panel band is the layer.
            l.rect = trim_panel_to_work_area(o, l.rect);
            l.order = 8500 + x11_idx;
        } else if w.stack_rank > 0 {
            l.order = 1000 + w.stack_rank * 10;
        } else if w.above {
            l.order = 15000 + x11_idx; // always-on-top hint
        } else if w.fullscreen {
            l.order = 1500 + x11_idx;
        } else if w.below {
            l.order = 450 + x11_idx;
        } else {
            l.order = layer_semantic_order(&kind, x11_idx);
        }
        m.add_model_layer(l);
        if w.id != 0
            && let Some(&i) = m.by_id.get(&format!("x11:{}", w.id))
        {
            m.by_window.insert(w.id, i);
        }
        x11_idx += 1;
    }

    // Link the WM prober's evidence to the layers it describes (this gives
    // menu popups their concept/flags before role classification).
    for cid in [C_WINDOW, "desktop.dialog", C_MENU, "desktop.context-menu", C_PANEL] {
        for e in o.evidence(cid) {
            if e.prober_id != "x11.windows" {
                continue;
            }
            if let Some(i) = x11_layer_for_evidence(&m, &e) {
                attach_layer_evidence(&mut m.layers[i], &e);
            }
        }
    }

    // 2. Pixel-probed objects. They fill what the WM does not list and refine
    // what it does; they never replace an X11 window's geometry.
    for pl in build_pixel_layers(o) {
        if let Some(i) = match_x11_layer(&m, &pl) {
            merge_pixel_layer(&mut m.layers[i], pl);
            continue;
        }
        m.add_model_layer(pl);
    }

    // 3. The screen itself, always the bottom layer.
    let desktop = Layer {
        id: "screen:desktop".to_string(),
        kind: LAYER_DESKTOP.to_string(),
        concept_id: "desktop".to_string(),
        rect: Rect::new(0, 0, o.w, o.h),
        order: -1000,
        source: "screen".to_string(),
        confidence: 1.0,
        opaque: true,
        ..Default::default()
    };
    m.add_model_layer(desktop);

    // 4. Parent relationships, window working areas and menu roles.
    m.sort_by_order();
    resolve_parents(o, &mut m, &ws);
    let mut indices: Vec<usize> = (0..m.layers.len()).collect();
    for &i in &indices {
        ensure_layer_working_area(o, &mut m.layers[i]);
    }
    classify_menus(o, &mut m);
    // Working area may have changed for menus after parent resolution.
    indices = (0..m.layers.len()).collect();
    for i in indices {
        let is_menu = {
            let l = &m.layers[i];
            l.kind == LAYER_MENU || l.kind == LAYER_CONTEXT_MENU || l.kind == LAYER_WINDOW_MENU || l.kind == LAYER_POPUP
        };
        if is_menu {
            classify_menu_coverage(o, &mut m, i);
        }
    }

    // 5. Content/tab changes and temporal occlusion compare with the previous
    // frame. Its layer model is built once (without recursing further).
    let mut prev_model: Option<LayerModel> = None;
    let mut prev_obs: Option<Arc<Observation>> = None;
    if let Some(ref_) = o.prev()
        && ref_.w == o.w && ref_.h == o.h
    {
        prev_obs = Some(ref_);
        if with_prev && depth < 2 {
            prev_model = Some(build_layer_model(&prev_obs.as_ref().unwrap(), false, depth + 1));
        }
    }
    if let Some(pm) = prev_model.as_ref() {
        let ref_ = prev_obs.as_ref().unwrap();
        detect_content_changes(o, ref_, &mut m, pm);
    }

    // 6. Reconstruct an object split around an occluder from its two visible
    // pixel fragments (pixel-only fallback when X11 geometry is unavailable).
    infer_split_layers(o, &mut m);

    // 7. Temporal occlusion: a window/dialog that was visible in the previous
    // frame and is now mostly covered by a new top layer still exists; do not
    // confuse being covered with being closed.
    if let Some(pm) = prev_model.as_ref() {
        infer_occluded_from_prev(prev_obs.as_ref().unwrap(), o, &mut m, pm);
    }

    m.finalize();
    m
}

/// The kind of layer a window the manager lists is.
pub fn x11_layer_kind(w: &X11Window) -> LayerKind {
    let t = w.type_.to_lowercase();
    let t = t.strip_prefix("_net_wm_window_type_").unwrap_or(&t);
    if t.contains("desktop") {
        LAYER_DESKTOP.to_string()
    } else if t.contains("dock") || t.contains("panel") {
        LAYER_PANEL.to_string()
    } else if t.contains("tooltip") || t.contains("notification") {
        LAYER_TOOLTIP.to_string()
    } else if t.contains("menu") || t.contains("popup") || t.contains("dropdown") || t.contains("combo") {
        // A popup menu is a menu even when it is transient for its panel or
        // its application (KDE's applet popups, a right-click menu).
        LAYER_MENU.to_string()
    } else if t.contains("dialog") || t.contains("utility") || w.modal || w.transient_for != 0 {
        LAYER_DIALOG.to_string()
    } else if w.override_redirect {
        LAYER_MENU.to_string()
    } else {
        LAYER_WINDOW.to_string()
    }
}

/// The concept a layer of a kind is an instance of.
pub fn layer_concept_for_kind(k: &str) -> &'static str {
    match k {
        LAYER_DESKTOP => "desktop",
        LAYER_PANEL => C_PANEL,
        LAYER_ICON => C_ICON,
        LAYER_DIALOG => "desktop.dialog",
        LAYER_MENU | LAYER_CONTEXT_MENU | LAYER_WINDOW_MENU | LAYER_POPUP => C_MENU,
        LAYER_CURSOR => "desktop.cursor",
        LAYER_TOOLTIP => "ui.toast",
        _ => C_WINDOW,
    }
}

/// The semantic stacking tier of a kind, offset by the layer's index.
pub fn layer_semantic_order(k: &str, idx: i32) -> i32 {
    let base = match k {
        LAYER_DESKTOP => -1000,
        LAYER_ICON => 100,
        // a panel is above the windows, below menus/dialogs' overlays
        LAYER_PANEL => 8500,
        LAYER_WINDOW => 500,
        LAYER_DIALOG => 8000,
        LAYER_MENU | LAYER_CONTEXT_MENU | LAYER_WINDOW_MENU | LAYER_POPUP => 9000,
        LAYER_TOOLTIP => 9500,
        LAYER_CURSOR => 10000,
        _ => 500,
    };
    base + idx
}

/// Cuts a panel layer to the work area edge: the window manager's panel
/// window can include a shadow band reaching into the work area (KDE: panel
/// y=1024..1080 with _NET_WORKAREA 0,0,1920,1040); a window maximized to the
/// work area must not "cover" the panel band.
pub fn trim_panel_to_work_area(o: &Observation, r: Rect) -> Rect {
    let Some(wa) = x11_work_area(o) else {
        return r;
    };
    if wa.is_empty() || r.is_empty() {
        return r;
    }
    let mut out = r;
    // Bottom panel (its bottom at the screen's bottom): its top is the work
    // area's bottom edge when the rect reaches up past it.
    if out.y1 >= o.h - 2 && out.y0 < wa.y1 && wa.y1 < out.y1 && out.y0 >= wa.y1 - 60 {
        out.y0 = wa.y1;
    } else if out.y0 <= 2 && out.y1 > wa.y0 && wa.y0 > out.y0 && out.y1 <= wa.y0 + 60 {
        out.y1 = wa.y0; // top panel
    } else if out.x1 >= o.w - 2 && out.x0 < wa.x1 && wa.x1 < out.x1 && out.x0 >= wa.x1 - 60 {
        out.x0 = wa.x1; // right panel
    } else if out.x0 <= 2 && out.x1 > wa.x0 && wa.x0 > out.x0 && out.x1 <= wa.x0 + 60 {
        out.x1 = wa.x0; // left panel
    }
    if out.is_empty() {
        return r;
    }
    out
}

/// Stack priority of a kind for layers of equal order.
pub fn layer_kind_priority(k: &str) -> i32 {
    match k {
        LAYER_DESKTOP => 0,
        LAYER_ICON => 1,
        LAYER_PANEL => 2,
        LAYER_WINDOW => 3,
        LAYER_DIALOG => 4,
        LAYER_MENU | LAYER_POPUP => 5,
        LAYER_CONTEXT_MENU | LAYER_WINDOW_MENU => 6,
        LAYER_TOOLTIP => 7,
        LAYER_CURSOR => 8,
        _ => 3,
    }
}

/// How specific a kind is when two layers of compatible kinds merge.
pub fn layer_specificity(k: &str) -> i32 {
    match k {
        LAYER_WINDOW => 1,
        LAYER_DIALOG => 2,
        LAYER_MENU | LAYER_POPUP => 3,
        LAYER_CONTEXT_MENU | LAYER_WINDOW_MENU => 4,
        LAYER_PANEL => 2,
        LAYER_ICON => 2,
        _ => 0,
    }
}

/// Reports whether a layer of kind `a` may take the kind `b` (all menus are
/// alike, so are windows and dialogs).
pub fn layer_kinds_compatible(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let menu = |k: &str| k == LAYER_MENU || k == LAYER_CONTEXT_MENU || k == LAYER_WINDOW_MENU || k == LAYER_POPUP;
    if menu(a) && menu(b) {
        return true;
    }
    let win = |k: &str| k == LAYER_WINDOW || k == LAYER_DIALOG;
    win(a) && win(b)
}

/// The index of the X11 layer whose rectangle matches WM evidence.
fn x11_layer_for_evidence(m: &LayerModel, e: &Evidence) -> Option<usize> {
    let mut best: Option<usize> = None;
    let mut best_iou = 0.0;
    for (i, l) in m.layers.iter().enumerate() {
        if l.window_id == 0 {
            continue;
        }
        let iou = l.rect.iou(&e.rect);
        if iou > best_iou && iou >= 0.75 {
            best_iou = iou;
            best = Some(i);
        }
    }
    best
}

/// Merges what `src` knows into `dst` (the same layer).
fn merge_layer_data(dst: &mut Layer, src: Layer) {
    if src.confidence > dst.confidence {
        dst.confidence = src.confidence;
    }
    dst.evidence.extend(src.evidence.iter().cloned());
    for c in src.concepts {
        add_unique_string(&mut dst.concepts, &c);
    }
    for p in src.probers {
        add_unique_string(&mut dst.probers, &p);
    }
    if !src.source.is_empty() && dst.source != src.source {
        if dst.source == "x11" && src.source == "pixels" {
            dst.source = "x11+pixels".to_string();
        } else if dst.source.is_empty() {
            dst.source = src.source;
        }
    }
    if layer_specificity(&src.kind) > layer_specificity(&dst.kind) && layer_kinds_compatible(&dst.kind, &src.kind) {
        dst.kind = src.kind.clone();
        if !src.concept_id.is_empty() {
            dst.concept_id = src.concept_id;
        }
    }
    if src.window_id != 0 {
        dst.window_id = src.window_id;
    }
}

fn is_menu_kind(k: &str) -> bool {
    k == LAYER_MENU || k == LAYER_CONTEXT_MENU || k == LAYER_WINDOW_MENU || k == LAYER_POPUP
}

fn is_window_kind(k: &str) -> bool {
    k == LAYER_WINDOW || k == LAYER_DIALOG
}

/// Turns prober evidence into pixel-only layer candidates. Menus are gathered
/// first: a window candidate that is exactly a menu must not win over the
/// menu, while a menu *inside* a larger window stays its own overlay layer.
fn build_pixel_layers(o: &Observation) -> Vec<Layer> {
    // Min sizes guard against seeds, glyphs and other small evidence.
    struct Spec {
        concept: &'static str,
        kind: &'static str,
        min_w: i32,
        min_h: i32,
    }
    let specs = [
        Spec { concept: "desktop.context-menu", kind: LAYER_CONTEXT_MENU, min_w: 40, min_h: 24 },
        Spec { concept: "desktop.dropdown", kind: LAYER_MENU, min_w: 40, min_h: 24 },
        Spec { concept: "desktop.applications-menu", kind: LAYER_MENU, min_w: 80, min_h: 40 },
        Spec { concept: C_MENU, kind: LAYER_MENU, min_w: 40, min_h: 24 },
        Spec { concept: "desktop.dialog", kind: LAYER_DIALOG, min_w: 80, min_h: 50 },
        Spec { concept: C_WINDOW, kind: LAYER_WINDOW, min_w: 80, min_h: 50 },
        Spec { concept: C_PANEL, kind: LAYER_PANEL, min_w: 80, min_h: 12 },
        Spec { concept: "desktop.dock", kind: LAYER_PANEL, min_w: 40, min_h: 40 },
        Spec { concept: C_ICON, kind: LAYER_ICON, min_w: 16, min_h: 16 },
        Spec { concept: "desktop.cursor", kind: LAYER_CURSOR, min_w: 1, min_h: 1 },
    ];
    let mut out: Vec<Layer> = Vec::new();
    for sp in &specs {
        for e in o.evidence(sp.concept) {
            // WM layers are built above; layer-published evidence is derived,
            // not a new object
            if e.rect.is_empty() || e.prober_id == "x11.windows" || e.prober_id == "pixel.layers" {
                continue;
            }
            let r = e.rect.clamp(o.w, o.h);
            if r.w() < sp.min_w || r.h() < sp.min_h {
                continue;
            }
            if sp.concept == C_WINDOW && r.area() >= o.w * o.h * 95 / 100 {
                continue; // the whole screen is the desktop, not a window
            }
            if sp.concept == C_PANEL && e.detail_bool("partial") {
                continue;
            }
            let mut cand = Layer {
                id: pixel_layer_id(sp.kind, r),
                kind: sp.kind.to_string(),
                concept_id: sp.concept.to_string(),
                rect: r,
                order: layer_semantic_order(sp.kind, 0),
                source: "pixels".to_string(),
                confidence: e.conf,
                opaque: sp.kind != LAYER_CURSOR,
                ..Default::default()
            };
            // A panel item (dock icon) is not a desktop icon.
            if sp.kind == LAYER_ICON {
                let mut in_panel = false;
                for pn in o.evidence(C_PANEL) {
                    if pn.rect.intersection(&r).area() * 2 >= r.area() {
                        in_panel = true;
                        break;
                    }
                }
                if in_panel {
                    continue;
                }
            }
            attach_layer_evidence(&mut cand, &e);
            let mut merged = false;
            for l in out.iter_mut() {
                // A window candidate that essentially IS an already-found
                // menu (a popup over the desktop) is the menu, not a window.
                if is_menu_kind(&l.kind) && is_window_kind(&cand.kind) {
                    let (mut small, mut big) = (l.rect, cand.rect);
                    if small.area() > big.area() {
                        std::mem::swap(&mut small, &mut big);
                    }
                    if l.rect.iou(&cand.rect) >= 0.45
                        || (big.contains_rect(&small) && small.area() as f64 / 1.max(big.area()) as f64 >= 0.55)
                    {
                        attach_layer_evidence(l, &e);
                        l.confidence = l.confidence.max(e.conf);
                        merged = true;
                        break;
                    }
                }
                if !layer_kinds_compatible(&l.kind, &cand.kind) {
                    continue;
                }
                // Same object: high overlap, or a menu/window candidate with
                // nearly identical bounds. A menu inside a big window is NOT
                // the same thing (it is an overlay on it).
                let mut same = l.rect.iou(&cand.rect) >= 0.45;
                if !same
                    && layer_kinds_compatible(&l.kind, &cand.kind)
                    && is_window_kind(&l.kind)
                    && is_window_kind(&cand.kind)
                {
                    let (mut small, mut big) = (l.rect, cand.rect);
                    if small.area() > big.area() {
                        std::mem::swap(&mut small, &mut big);
                    }
                    if big.contains_rect(&small) && small.area() as f64 / 1.max(big.area()) as f64 >= 0.55 {
                        same = true;
                    }
                }
                if !same {
                    continue;
                }
                // Prefer the candidate's rect only when its prober is at least
                // as precise as the best one that already placed this layer.
                let mut best_prec = 0;
                for p in &l.probers {
                    let prec = pixel_rect_precision(p);
                    if prec > best_prec {
                        best_prec = prec;
                    }
                }
                let prec = pixel_rect_precision(&e.prober_id);
                if prec >= best_prec && (prec > best_prec || e.conf >= l.confidence) {
                    l.rect = r;
                }
                if layer_specificity(&cand.kind) > layer_specificity(&l.kind) {
                    l.kind = cand.kind.clone();
                    l.concept_id = cand.concept_id.clone();
                }
                attach_layer_evidence(l, &e);
                l.confidence = l.confidence.max(e.conf);
                merged = true;
                break;
            }
            if !merged {
                out.push(cand);
            }
        }
    }
    // Assign orders in semantic tier order now that indices have changed.
    for (i, l) in out.iter_mut().enumerate() {
        l.order = layer_semantic_order(&l.kind, i as i32);
    }
    out
}

/// The id of a pixel-probed layer: its kind and rectangle.
pub fn pixel_layer_id(k: &str, r: Rect) -> String {
    format!("px:{}:{}_{}_{}_{}", k, r.x0, r.y0, r.x1, r.y1)
}

/// Records on `l` the evidence it was built from.
fn attach_layer_evidence(l: &mut Layer, e: &Arc<Evidence>) {
    l.evidence.push(e.clone());
    add_unique_string(&mut l.concepts, &e.concept_id);
    add_unique_string(&mut l.probers, &e.prober_id);
}

fn add_unique_string(list: &mut Vec<String>, s: &str) {
    if s.is_empty() {
        return;
    }
    if !list.iter().any(|x| x == s) {
        list.push(s.to_string());
    }
}

/// How precisely a prober places a rectangle (the more precise prober's rect
/// wins when two describe one layer).
pub fn pixel_rect_precision(prober: &str) -> i32 {
    match prober {
        "x11.windows" => 100,
        "pixel.titlebar" => 90,
        "pixel.header" => 85,
        "pixel.frame" => 80,
        "pixel.cover" => 70,
        "pixel.desktop-delta" => 65,
        "pixel.delta-window" => 60,
        "pixel.regions" => 50,
        "pixel.popup" | "pixel.menu" => 85,
        "pixel.desktop-icon" => 75,
        _ => 40,
    }
}

/// Finds the WM layer a pixel-only layer belongs to (its index). Menu overlays
/// only match real WM popups: a client-side menu inside a window is its own
/// layer above the window, not the window itself.
fn match_x11_layer(m: &LayerModel, pl: &Layer) -> Option<usize> {
    let mut best: Option<usize> = None;
    let mut best_score = 0.0;
    for (i, xl) in m.layers.iter().enumerate() {
        if xl.kind == LAYER_DESKTOP || xl.kind == LAYER_CURSOR {
            continue;
        }
        if is_menu_kind(&pl.kind) {
            // Only an X11 popup/menu should match a pixel menu; matching the
            // parent window would erase the overlay and its working-area
            // coverage.
            if !is_menu_kind(&xl.kind) {
                continue;
            }
        } else if pl.kind == LAYER_WINDOW || pl.kind == LAYER_DIALOG {
            if xl.kind != LAYER_WINDOW && xl.kind != LAYER_DIALOG {
                // A pixel "window" that is the popup menu the window manager
                // lists (the applications menu reads as a window by the
                // pixels) is that menu, not a window behind it: kept apart it
                // sat under the menu layer and every label inside the menu
                // counted as covered by the menu itself (an unreadable menu).
                if !is_menu_kind(&xl.kind) || xl.rect.iou(&pl.rect) < 0.7 {
                    continue;
                }
            }
        } else if pl.kind == LAYER_PANEL {
            if xl.kind != LAYER_PANEL {
                continue;
            }
        } else {
            continue;
        }
        let mut score = xl.rect.iou(&pl.rect);
        if score < 0.45 {
            let (mut small, mut big) = (xl.rect, pl.rect);
            if small.area() > big.area() {
                std::mem::swap(&mut small, &mut big);
            }
            if big.contains_rect(&small) {
                let ratio = small.area() as f64 / 1.max(big.area()) as f64;
                if ratio >= 0.55 {
                    score = 0.45 + 0.2 * ratio;
                }
            }
        }
        if score >= 0.45 && score > best_score {
            best_score = score;
            best = Some(i);
        }
    }
    best
}

/// Folds a pixel-probed layer into the WM layer it belongs to.
fn merge_pixel_layer(xl: &mut Layer, pl: Layer) {
    // The WM's geometry and stack rank win for windows; keep the pixel
    // evidence and let a stronger dialog/menu classification refine it.
    if layer_specificity(&pl.kind) > layer_specificity(&xl.kind) && layer_kinds_compatible(&pl.kind, &xl.kind) {
        if pl.kind == LAYER_DIALOG && xl.kind == LAYER_WINDOW {
            xl.kind = LAYER_DIALOG.to_string();
            xl.concept_id = "desktop.dialog".to_string();
        } else if pl.kind == LAYER_CONTEXT_MENU || pl.kind == LAYER_WINDOW_MENU {
            xl.kind = pl.kind.clone();
            xl.concept_id = pl.concept_id.clone();
        }
    }
    merge_layer_data(xl, pl);
}

/// Links menus and dialogs to their parent window (the WM's transient
/// relation first, else the smallest window containing them).
fn resolve_parents(_o: &Observation, m: &mut LayerModel, ws: &[X11Window]) {
    // Explicit WM transient parents first.
    let mut transient: HashMap<u32, u32> = HashMap::new();
    for w in ws {
        if w.transient_for != 0 {
            transient.insert(w.id, w.transient_for);
        }
    }
    let mut parents: Vec<Option<usize>> = vec![None; m.layers.len()];
    for (i, l) in m.layers.iter().enumerate() {
        if l.window_id == 0 {
            continue;
        }
        if let Some(&pid) = transient.get(&l.window_id)
            && let Some(&p) = m.by_window.get(&pid)
            && p != i
        {
            parents[i] = Some(p);
        }
    }
    for (i, p) in parents.iter().enumerate() {
        if let Some(p) = p {
            let pid = m.layers[*p].id.clone();
            m.layers[i].parent_id = pid;
        }
    }
    let desktop: Option<usize> = m.layers.iter().position(|l| l.kind == LAYER_DESKTOP);
    // Geometric parents for menus and dialogs with no explicit transient.
    for i in 0..m.layers.len() {
        let l = &m.layers[i];
        let is_menu = l.kind == LAYER_MENU || l.kind == LAYER_CONTEXT_MENU || l.kind == LAYER_WINDOW_MENU || l.kind == LAYER_POPUP;
        if !is_menu && l.kind != LAYER_DIALOG {
            continue;
        }
        if !l.parent_id.is_empty() {
            continue;
        }
        let mut best: Option<usize> = None;
        let (cx, cy) = l.rect.center();
        // An X11 popup usually carries the owner app's class; prefer the
        // window of that class over another window that merely contains it.
        if !l.class.is_empty() {
            for (pi, p) in m.layers.iter().enumerate() {
                if pi == i || !is_window_kind(&p.kind) || !p.class.eq_ignore_ascii_case(&l.class) {
                    continue;
                }
                if p.rect.contains_point(cx, cy) || p.rect.containment_of(&l.rect) >= 0.5 {
                    if best.is_none_or(|b| p.rect.area() < m.layers[b].rect.area()) {
                        best = Some(pi);
                    }
                }
            }
        }
        if best.is_none() {
            for (pi, p) in m.layers.iter().enumerate() {
                if pi == i || (p.kind != LAYER_WINDOW && p.kind != LAYER_DIALOG && p.kind != LAYER_PANEL) {
                    continue;
                }
                let inside = p.rect.contains_point(cx, cy) || p.rect.containment_of(&l.rect) >= 0.5;
                if !inside {
                    continue;
                }
                if best.is_none_or(|b| p.rect.area() < m.layers[b].rect.area()) {
                    best = Some(pi);
                }
            }
        }
        let parent = match best {
            Some(b) => Some(m.layers[b].id.clone()),
            None if is_menu => desktop.map(|d| m.layers[d].id.clone()),
            None => None,
        };
        if let Some(pid) = parent {
            m.layers[i].parent_id = pid;
        }
    }
}

/// Names the menus (context menu, window menu, dropdown) from their parent
/// and the pointer's place.
fn classify_menus(o: &Observation, m: &mut LayerModel) {
    for i in 0..m.layers.len() {
        {
            let l = &m.layers[i];
            if !is_menu_kind(&l.kind) {
                continue;
            }
        }
        m.layers[i].overlay = true;
        let parent = m.index_of(&m.layers[i].parent_id).map(|p| &m.layers[p]);
        let is_window_parent = parent.is_some_and(|p| is_window_kind(&p.kind));
        let was_context = m.layers[i].kind == LAYER_CONTEXT_MENU || has_concept(&m.layers[i], "desktop.context-menu");
        // A right-click opens the menu under the pointer (inside it); a menu
        // bar opens its dropdown below the clicked row, so the pointer is
        // above the menu, not in it. Menus in the top third of a window are
        // treated as window menus unless the pointer says otherwise.
        let l = &m.layers[i];
        let under_pointer = o.has_cursor() && l.rect.contains_point(o.cursor_x(), o.cursor_y());
        let near_pointer = o.has_cursor() && l.rect.pad(48).contains_point(o.cursor_x(), o.cursor_y());
        let mut top_limit = 0;
        if let Some(p) = parent {
            top_limit = p.rect.y0 + (p.chrome_height + 60).max(p.rect.h() * 35 / 100);
        }
        let l = &mut m.layers[i];
        if is_window_parent && was_context {
            set_menu_role(l, LAYER_CONTEXT_MENU, "context-menu", "desktop.context-menu");
        } else if is_window_parent && under_pointer {
            set_menu_role(l, LAYER_CONTEXT_MENU, "context-menu", "desktop.context-menu");
        } else if is_window_parent && l.rect.y0 <= top_limit {
            set_menu_role(l, LAYER_WINDOW_MENU, "window-menu", "ui.window-menu");
        } else if is_window_parent && near_pointer {
            set_menu_role(l, LAYER_CONTEXT_MENU, "context-menu", "desktop.context-menu");
        } else if is_window_parent {
            set_menu_role(l, LAYER_MENU, "dropdown", "desktop.menu");
        } else if was_context || (o.has_cursor() && l.rect.pad(48).contains_point(o.cursor_x(), o.cursor_y())) {
            set_menu_role(l, LAYER_CONTEXT_MENU, "context-menu", "desktop.context-menu");
        } else {
            set_menu_role(l, LAYER_MENU, "menu", "desktop.menu");
        }
    }
}

fn set_menu_role(l: &mut Layer, kind: &str, role: &str, concept: &str) {
    l.kind = kind.to_string();
    l.role = role.to_string();
    l.concept_id = concept.to_string();
}

/// Measures how much of the parent window's working area a menu covers.
fn classify_menu_coverage(o: &Observation, m: &mut LayerModel, i: usize) {
    if !m.layers[i].overlay {
        return;
    }
    let pid = m.layers[i].parent_id.clone();
    let Some(p) = m.index_of(&pid) else {
        return;
    };
    if m.layers[p].kind != LAYER_WINDOW && m.layers[p].kind != LAYER_DIALOG {
        return;
    }
    ensure_layer_working_area(o, &mut m.layers[p]);
    let wa = m.layers[p].working_area;
    if wa.area() > 0 {
        let inter = m.layers[i].rect.intersection(&wa);
        m.layers[i].working_area_coverage = clamp01(inter.area() as f64 / wa.area() as f64);
        m.layers[i].covers_working_area = inter.area() * 50 >= wa.area();
    }
}

fn has_concept(l: &Layer, id: &str) -> bool {
    l.concepts.iter().any(|c| c == id)
}

/// Computes the chrome and working area of a window or dialog. The working
/// area is what a menu can cover and where a browser tab replaces its page.
pub fn ensure_layer_working_area(o: &Observation, l: &mut Layer) {
    if l.working_area.area() > 0 || (l.kind != LAYER_WINDOW && l.kind != LAYER_DIALOG) {
        return;
    }
    let r = l.rect.clamp(o.w, o.h);
    if r.w() < 60 || r.h() < 60 {
        l.working_area = r;
        l.chrome = r;
        return;
    }
    // Title bar: the header prober's strip when it lies at the top of this
    // window, else a conservative default.
    let mut header_h = 0;
    for h in o.evidence("desktop.window-header") {
        let hr = h.rect;
        if hr.x0 < r.x0 - 12 || hr.x1 > r.x1 + 12 || hr.y0 < r.y0 - 4 || hr.y0 > r.y0 + 36 || hr.y1 > r.y0 + 90 {
            continue;
        }
        let d = hr.y1 - r.y0;
        if d > header_h {
            header_h = d;
        }
    }
    if header_h <= 0 {
        header_h = 22.max(36.min(r.h() / 12));
    }
    let mut chrome_h = header_h;
    if is_browser_layer(l) {
        // Title bar + tab strip + address bar + toolbar/bookmarks.
        chrome_h = (header_h + 44).max(130.min(r.h() / 9));
    } else if l.kind == LAYER_WINDOW && r.h() > 180 {
        // Most applications have a menu bar/toolbar below the title bar.
        chrome_h = (header_h + 14).max(72.min(header_h + r.h() / 28));
    }
    if l.kind == LAYER_DIALOG {
        chrome_h = header_h;
    }
    chrome_h = chrome_h.min(r.h() * 2 / 3);
    chrome_h = chrome_h.max(0);
    l.chrome_height = chrome_h;
    l.chrome = Rect::new(r.x0, r.y0, r.x1, r.y1.min(r.y0 + chrome_h));
    l.working_area = Rect::new(r.x0, r.y1.min(r.y0 + chrome_h), r.x1, r.y1);
    // The file manager's own working area is better than the generic guess.
    for e in o.evidence("fm.working-area") {
        if e.rect.x0 >= r.x0
            && e.rect.x1 <= r.x1
            && e.rect.y0 >= r.y0
            && e.rect.y1 <= r.y1
            && e.rect.area() > l.working_area.area() / 4
        {
            l.working_area = e.rect;
            break;
        }
    }
}

/// Reports whether a layer is a web browser window (by its concept, title,
/// class or instance).
pub fn is_browser_layer(l: &Layer) -> bool {
    let hay = format!("{} {} {} {}", l.concept_id, l.title, l.class, l.instance).to_lowercase();
    [
        "browser", "firefox", "chromium", "chrome", "brave", "epiphany", "webkit", "opera", "vivaldi", "librewolf",
        "edge",
    ]
    .iter()
    .any(|name| hay.contains(name))
}

fn has_tab_evidence(o: &Observation, chrome: Rect) -> bool {
    for id in ["desktop.tab", "browser.tabs", "browser.tab"] {
        for e in o.evidence(id) {
            if e.rect.intersection(&chrome).area() > 0 {
                return true;
            }
        }
    }
    false
}

/// Recognizes a tab switch or page replacement inside a window whose chrome
/// and geometry stayed the same.
fn detect_content_changes(o: &Observation, ref_: &Observation, m: &mut LayerModel, ref_model: &LayerModel) {
    for i in 0..m.layers.len() {
        {
            let l = &m.layers[i];
            if l.kind != LAYER_WINDOW && l.kind != LAYER_DIALOG {
                continue;
            }
            if l.working_area.area() < 4000 {
                continue;
            }
        }
        let Some(pl) = ref_model.match_layer(&m.layers[i]) else {
            continue; // new window
        };
        if m.layers[i].rect.iou(&pl.rect) < 0.85 {
            continue; // new window, moved/resized window
        }
        let (wa, chrome) = (m.layers[i].working_area, m.layers[i].chrome);
        let wa_changed = changed_fraction(o, Some(ref_), wa, 6);
        let chrome_changed = changed_fraction(o, Some(ref_), chrome, 4);
        if wa_changed >= 0.30 && chrome_changed <= 0.20 {
            let l = &mut m.layers[i];
            l.content_changed = true;
            l.working_area_changed = round(wa_changed, 3.0);
            l.chrome_changed = round(chrome_changed, 3.0);
            if is_browser_layer(l) || has_tab_evidence(o, l.chrome) || (wa_changed >= 0.55 && chrome_changed <= 0.12) {
                l.tab_switch = true;
            }
        }
    }
}

/// The fraction of the samples of `r` that differ between two frames
/// (0 when the frames cannot be compared). Reads the frame buffers directly:
/// a comparison is not a prober's read.
pub fn changed_fraction(a: &Observation, b: Option<&Observation>, r: Rect, step: i32) -> f64 {
    let Some(b) = b else {
        return 0.0;
    };
    if a.w != b.w || a.h != b.h || (a.pix.len() as i32) < a.w * a.h || (b.pix.len() as i32) < b.w * b.h {
        return 0.0;
    }
    let r = r.clamp(a.w, a.h);
    if r.area() == 0 {
        return 0.0;
    }
    let step = step.max(2);
    let (mut changed, mut total) = (0i32, 0i32);
    let mut y = r.y0 + step / 2;
    while y < r.y1 {
        let mut x = r.x0 + step / 2;
        while x < r.x1 {
            total += 1;
            if dist(a.pix[(y * a.w + x) as usize], b.pix[(y * b.w + x) as usize]) > 28 {
                changed += 1;
            }
            x += step;
        }
        y += step;
    }
    if total == 0 {
        return 0.0;
    }
    changed as f64 / total as f64
}

/// [`changed_fraction`] over several rectangles.
pub fn changed_fraction_rects(a: &Observation, b: &Observation, rects: &[Rect], step: i32) -> f64 {
    if a.w != b.w || a.h != b.h || (a.pix.len() as i32) < a.w * a.h || (b.pix.len() as i32) < b.w * b.h {
        return 0.0;
    }
    let (mut changed, mut total) = (0i32, 0i32);
    for r in rects {
        if r.is_empty() {
            continue;
        }
        let r = r.clamp(a.w, a.h);
        let step = step.max(2);
        let mut y = r.y0 + step / 2;
        while y < r.y1 {
            let mut x = r.x0 + step / 2;
            while x < r.x1 {
                total += 1;
                if dist(a.pix[(y * a.w + x) as usize], b.pix[(y * b.w + x) as usize]) > 28 {
                    changed += 1;
                }
                x += step;
            }
            y += step;
        }
    }
    if total == 0 {
        return 0.0;
    }
    changed as f64 / total as f64
}

/// Reconstructs one underlying window/dialog from two pixel fragments on
/// opposite sides of an occluder. This is the pixel-only fallback for the
/// split-dialog case when X11 geometry is not available.
fn infer_split_layers(o: &Observation, m: &mut LayerModel) {
    if m.layers.len() < 3 {
        return;
    }
    let base: Vec<usize> = m
        .layers
        .iter()
        .enumerate()
        .filter(|(_, l)| is_window_kind(&l.kind) && l.source == "pixels" && !l.inferred)
        .map(|(i, _)| i)
        .collect();
    if base.len() < 2 {
        return;
    }
    let occluders: Vec<usize> = m
        .layers
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            is_window_kind(&l.kind) || is_menu_kind(&l.kind) || l.kind == LAYER_CONTEXT_MENU || l.kind == LAYER_WINDOW_MENU || l.kind == LAYER_PANEL
        })
        .map(|(i, _)| i)
        .collect();
    let mut used: Vec<bool> = vec![false; m.layers.len()];
    let mut added = Vec::new();
    for &a in &base {
        if used[a] {
            continue;
        }
        for &b in &base {
            if b == a || used[b] {
                continue;
            }
            let (la, lb) = (&m.layers[a], &m.layers[b]);
            if la.kind != lb.kind {
                continue;
            }
            if (la.rect.y0 - lb.rect.y0).abs() > 8 || (la.rect.y1 - lb.rect.y1).abs() > 8 {
                continue;
            }
            if la.rect.h() < 60 || lb.rect.h() < 60 || la.rect.w() < 20 || lb.rect.w() < 20 {
                continue;
            }
            // a is left of b.
            if la.rect.x1 > lb.rect.x0 {
                continue;
            }
            let (ca, cb) = (layer_region_color(o, la.rect), layer_region_color(o, lb.rect));
            if dist(ca, cb) > 22 {
                continue;
            }
            let mut occ: Option<usize> = None;
            for &oc in &occluders {
                if oc == a || oc == b {
                    continue;
                }
                let loc = &m.layers[oc];
                if !loc.opaque {
                    continue;
                }
                if (loc.rect.x0 - la.rect.x1).abs() <= 8
                    && (loc.rect.x1 - lb.rect.x0).abs() <= 8
                    && loc.rect.y0 <= la.rect.y0.min(lb.rect.y0) + 12
                    && loc.rect.y1 >= la.rect.y1.max(lb.rect.y1) - 12
                    && loc.rect.w() >= 20
                {
                    occ = Some(oc);
                    break;
                }
            }
            let Some(occ) = occ else {
                continue;
            };
            let rect = Rect::new(
                la.rect.x0,
                la.rect.y0.min(lb.rect.y0),
                lb.rect.x1,
                la.rect.y1.max(lb.rect.y1),
            );
            let mut nl = Layer {
                id: format!("inferred:{}", pixel_layer_id(&la.kind, rect)),
                kind: la.kind.clone(),
                concept_id: la.concept_id.clone(),
                rect,
                order: m.layers[occ].order - 1,
                source: "inferred".to_string(),
                confidence: la.confidence.min(lb.confidence) * 0.8,
                inferred: true,
                opaque: true,
                ..Default::default()
            };
            nl.evidence.extend(la.evidence.iter().cloned());
            nl.evidence.extend(lb.evidence.iter().cloned());
            nl.concepts.extend(la.concepts.iter().cloned());
            nl.concepts.extend(lb.concepts.iter().cloned());
            nl.probers.extend(la.probers.iter().cloned());
            nl.probers.extend(lb.probers.iter().cloned());
            used[a] = true;
            used[b] = true;
            added.push(nl);
            break;
        }
    }
    if !added.is_empty() {
        // Keep the fragments' place in the stack: the inferred layer replaces
        // the first of them, the other is dropped.
        for nl in added {
            m.add_model_layer(nl);
        }
        let mut kept: Vec<Layer> = Vec::with_capacity(m.layers.len());
        for (i, l) in m.layers.drain(..).enumerate() {
            if i < used.len() && used[i] {
                continue;
            }
            kept.push(l);
        }
        m.layers = kept;
        m.reindex();
    }
}

/// The dominant color of a region of the frame, read from the buffer
/// directly (not a prober's read).
fn layer_region_color(o: &Observation, r: Rect) -> Rgb {
    if (o.pix.len() as i32) < o.w * o.h {
        return Rgb::default();
    }
    let r = r.clamp(o.w, o.h);
    if r.area() == 0 {
        return Rgb::default();
    }
    const STEP: i32 = 8;
    let mut samples: Vec<Rgb> = Vec::with_capacity(64);
    let mut y = r.y0 + STEP / 2;
    while y < r.y1 {
        let mut x = r.x0 + STEP / 2;
        while x < r.x1 {
            samples.push(o.pix[(y * o.w + x) as usize]);
            x += STEP;
        }
        y += STEP;
    }
    dominant_of(&samples, 24).color
}

/// Keeps a previously visible window/dialog that is now mostly covered by a
/// current top layer. A covered dialog is not a closed dialog; its visible
/// fragments are recomputed against the new occluder.
fn infer_occluded_from_prev(ref_: &Observation, o: &Observation, m: &mut LayerModel, prev: &LayerModel) {
    if prev.layers.is_empty() {
        return;
    }
    for pl in &prev.layers {
        if pl.kind != LAYER_WINDOW && pl.kind != LAYER_DIALOG && pl.kind != LAYER_ICON && pl.kind != LAYER_PANEL {
            continue;
        }
        if pl.inferred && pl.kind != LAYER_ICON && pl.kind != LAYER_PANEL {
            continue; // one frame of certainty for windows/dialogs, not a self-perpetuating ghost
        }
        if m.match_layer_index(pl).is_some() {
            continue;
        }
        let mut rects: Vec<Rect> = Vec::new();
        let mut cover_orders: Vec<i32> = Vec::new();
        for cl in &m.layers {
            if !cl.opaque
                || (cl.kind != LAYER_WINDOW
                    && cl.kind != LAYER_DIALOG
                    && !is_menu_kind(&cl.kind)
                    && cl.kind != LAYER_PANEL)
            {
                continue;
            }
            if cl.rect.overlaps(&pl.rect) {
                cover_orders.push(cl.order);
                rects.push(cl.rect);
            }
        }
        if rects.is_empty() {
            continue;
        }
        let vis = subtract_rects(pl.rect, &rects);
        let vis_area: i32 = vis.iter().map(|v| v.area()).sum();
        let covered = 1.0 - vis_area as f64 / 1.max(pl.rect.area()) as f64;
        if covered < 0.25 {
            continue; // hardly covered: a real disappearance, not occlusion
        }
        // If some of the object is still visible, it must still look like the
        // same object on the uncovered fragments; otherwise it was closed or
        // replaced rather than merely covered.
        if vis_area > 0 {
            let visible_changed = changed_fraction_rects(ref_, o, &vis, 6);
            if visible_changed > 0.38 {
                continue;
            }
        }
        let min_order = cover_orders.into_iter().min().unwrap_or(0);
        let mut nl = pl.clone();
        nl.id = format!("inferred:{}", pl.id);
        nl.source = "inferred".to_string();
        nl.inferred = true;
        nl.confidence = pl.confidence * 0.65;
        nl.order = min_order - 1;
        nl.evidence = Vec::new();
        m.add_model_layer(nl);
    }
}

impl LayerModel {
    /// Sorts the stack, numbers Z from bottom to top and computes every
    /// layer's visible region and covering relationships.
    fn finalize(&mut self) {
        // Deduplicate by id, keeping the first (X11 layer) when an inference
        // collided with an existing one.
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        self.layers.retain(|l| !l.id.is_empty() && seen.insert(l.id.clone()));
        self.sort_by_order();
        let n = self.layers.len();
        for i in 0..n {
            let l = &mut self.layers[i];
            l.z = i as i32;
            l.visible_rects = Vec::new();
            l.visible_fragments = Vec::new();
            l.visible_area = 0;
            l.occlusion = 0.0;
            l.split = false;
            l.fully_occluded = false;
            l.covers = Vec::new();
            l.covered_by = Vec::new();
        }
        // Occluders above each layer, subtracted from its full rectangle.
        for i in 0..n {
            let mut covers: Vec<Rect> = Vec::new();
            for j in (i + 1..n).rev() {
                let up = &self.layers[j];
                if up.opaque && up.rect.overlaps(&self.layers[i].rect) {
                    covers.push(up.rect);
                }
            }
            let vis = subtract_rects(self.layers[i].rect, &covers);
            let area: i32 = vis.iter().map(|v| v.area()).sum();
            let l = &mut self.layers[i];
            l.visible_rects = vis;
            l.visible_area = area;
            if let a = l.rect.area()
                && a > 0
            {
                l.occlusion = round(clamp01(1.0 - area as f64 / a as f64), 4.0);
            }
            l.fully_occluded = area == 0;
            l.visible_fragments = fragments_of_visible(&l.visible_rects);
            l.split = l.visible_fragments.len() >= 2;
        }
        // Pairwise covering relations (only significant overlaps).
        for i in 0..n {
            let (lo_id, lo_rect) = (self.layers[i].id.clone(), self.layers[i].rect);
            for j in i + 1..n {
                let hi_rect = self.layers[j].rect;
                let inter = lo_rect.intersection(&hi_rect);
                if inter.area() <= 0 {
                    continue;
                }
                if inter.area() * 50 < 1.max(lo_rect.area()) {
                    continue; // less than 2%: noise
                }
                let hi_id = self.layers[j].id.clone();
                add_unique_string(&mut self.layers[j].covers, &lo_id);
                add_unique_string(&mut self.layers[i].covered_by, &hi_id);
            }
        }
    }
}

/// Reports whether the changed rectangle `r` is inside an already-existing
/// window and the change is a content/tab replacement rather than a newly
/// opened window. The window's chrome (title bar, tab strip, address bar,
/// toolbar) stayed the same while its working area changed.
pub fn content_only_change(obs: &Observation, ref_: &Observation, r: Rect) -> bool {
    if obs.w != ref_.w || obs.h != ref_.h || r.is_empty() {
        return false;
    }
    // The smallest X11 window containing r decides: if that window existed in
    // the previous frame, this is a change inside it; if it is new, it is a
    // new window (do not suppress).
    let ws = x11_windows_of(obs);
    let mut cur: Option<&X11Window> = None;
    for w in &ws {
        if !w.app() || w.minimized || w.width < 80 || w.height < 60 {
            continue;
        }
        let wr = w.rect().clamp(obs.w, obs.h);
        if !wr.contains_rect(&r) && wr.intersection(&r).area() * 10 < r.area() * 7 {
            continue;
        }
        if cur.is_none_or(|c| wr.area() < c.rect().area()) {
            cur = Some(w);
        }
    }
    let ref_ws = x11_windows_of(ref_);
    if let Some(cur) = cur {
        let mut same = false;
        let mut ref_ids: std::collections::HashSet<u32> = std::collections::HashSet::new();
        for rw in &ref_ws {
            ref_ids.insert(rw.id);
            if rw.id == cur.id || (rw.app() && rw.rect().iou(&cur.rect()) >= 0.8) {
                same = true;
            }
        }
        if !same {
            return false; // a new window appeared over an existing one
        }
        // The changed rectangle is inside a window that already existed. With
        // a WM list, a genuinely new window inside it would be listed with a
        // new id; without one, it would be a resize/content/menu change, not
        // a new window.
        for nw in &ws {
            if !nw.app() || nw.minimized || ref_ids.contains(&nw.id) {
                continue;
            }
            if nw.rect().intersection(&r).area() * 2 >= r.area() {
                return false; // a new window now overlaps the changed area
            }
        }
        return true;
    }
    // No WM list: use static pixel window evidence present in both frames.
    let mut ref_rects: Vec<Rect> = Vec::new();
    for e in ref_.raw_evidence().get(C_WINDOW).into_iter().flatten() {
        if e.prober_id != "pixel.delta-window" && e.prober_id != "pixel.desktop-delta" && !ref_rects.contains(&e.rect) {
            ref_rects.push(e.rect);
        }
    }
    for e in obs.raw_evidence().get(C_WINDOW).into_iter().flatten() {
        if e.prober_id == "pixel.delta-window" || e.prober_id == "pixel.desktop-delta" {
            continue;
        }
        if !e.rect.contains_rect(&r) && e.rect.intersection(&r).area() * 10 < r.area() * 7 {
            continue;
        }
        if !ref_rects.iter().any(|rr| rr.iou(&e.rect) >= 0.8) {
            continue;
        }
        let mut l = Layer { kind: LAYER_WINDOW.to_string(), rect: e.rect, ..Default::default() };
        ensure_layer_working_area(obs, &mut l);
        if l.working_area.area() == 0 {
            continue;
        }
        let wa = changed_fraction(obs, Some(ref_), l.working_area, 5);
        let ch = changed_fraction(obs, Some(ref_), l.chrome, 4);
        if wa >= 0.30 && ch <= 0.20 {
            return true;
        }
    }
    false
}

// ---------- evidence annotation and publication ----------

impl Observation {
    /// Writes layer facts onto the existing prober evidence (window, dialog,
    /// menu, header, content, icons) without changing its rect or confidence.
    fn annotate_layer_evidence(&self, m: &LayerModel) {
        for e in self.all_evidence() {
            if e.rect.is_empty() {
                continue;
            }
            let Some(l) = m.layer_for_evidence(&e) else {
                continue;
            };
            self.update_evidence(&e.id, |ev| {
                ev.set_detail("layerId", json!(l.id));
                ev.set_detail("layerKind", json!(l.kind));
                ev.set_detail("z", json!(l.z));
                ev.set_detail("occlusion", json!(l.occlusion));
                ev.set_detail("visibleArea", json!(l.visible_area));
                ev.set_detail("visibleFragments", json!(l.visible_fragments.len()));
                ev.set_detail("split", json!(l.split));
                ev.set_detail("fullyOccluded", json!(l.fully_occluded));
                ev.set_detail("opaque", json!(l.opaque));
                if l.overlay {
                    ev.set_detail("overlay", json!(true));
                }
                if !l.role.is_empty() {
                    ev.set_detail("layerRole", json!(l.role));
                }
                if !l.covered_by.is_empty() {
                    ev.set_detail("coveredBy", json!(l.covered_by));
                }
                if !l.parent_id.is_empty() {
                    ev.set_detail("parentLayer", json!(l.parent_id));
                }
                if l.covers_working_area {
                    ev.set_detail("coversWorkingArea", json!(true));
                    ev.set_detail("workingAreaCoverage", json!(l.working_area_coverage));
                }
                if l.content_changed {
                    ev.set_detail("contentChanged", json!(true));
                    ev.set_detail("workingAreaChanged", json!(l.working_area_changed));
                    ev.set_detail("chromeChanged", json!(l.chrome_changed));
                }
                if l.tab_switch {
                    ev.set_detail("tabSwitch", json!(true));
                }
            });
        }
    }

    /// Publishes what the layer model understands as concept-space evidence:
    /// layers, occlusion, visible fragments, overlays and content/tab
    /// changes. Existing evidence is annotated separately.
    fn layer_evidence(&self, m: &LayerModel) -> Vec<Evidence> {
        let at = self.at;
        let add = |cid: &str, conf: f64, r: Rect, details: Details| -> Option<Evidence> {
            if r.is_empty() || conf <= 0.0 {
                return None;
            }
            let mut e = ev(cid, "pixel.layers", round(clamp(conf, 0.05, 0.98), 2.0), r.clamp(self.w, self.h), serde_json::Value::Object(details.into_iter().collect()));
            e.at = at;
            Some(e)
        };
        let mut out: Vec<Evidence> = Vec::new();
        for l in &m.layers {
            if l.kind == LAYER_DESKTOP && m.layers.len() > 1 {
                // Keep the desktop layer itself in the model, but do not flood
                // the evidence list with a whole-screen layer on every frame.
                continue;
            }
            let base = details(json!({
                "layerId": l.id, "layerKind": l.kind, "role": l.role, "z": l.z,
                "occlusion": l.occlusion, "visibleArea": l.visible_area, "visibleFragments": l.visible_fragments.len(),
                "split": l.split, "fullyOccluded": l.fully_occluded, "overlay": l.overlay,
                "source": l.source, "opaque": l.opaque, "parentId": l.parent_id,
                "windowId": l.window_id, "title": l.title, "class": l.class,
                "workingAreaCoverage": l.working_area_coverage, "contentChanged": l.content_changed, "tabSwitch": l.tab_switch,
            }));
            if let Some(f) = add("ui.layer", l.confidence, l.rect, base.clone()) {
                out.push(f);
            }
            if l.occlusion > 0.02 {
                let d = copy_details(&base, &[("coveredBy", json!(l.covered_by))]);
                if let Some(f) = add("ui.occluded", 0.55 + 0.4 * l.occlusion, l.rect, d) {
                    out.push(f);
                }
            }
            for (i, fr) in l.visible_fragments.iter().enumerate() {
                if l.visible_fragments.len() < 2 && !l.fully_occluded {
                    break;
                }
                let d = copy_details(
                    &base,
                    &[("fragment", json!(i)), ("fragments", json!(l.visible_fragments.len())), ("of", json!(l.concept_id))],
                );
                if let Some(f) = add("ui.visible-fragment", l.confidence, *fr, d) {
                    out.push(f);
                }
            }
            if l.overlay {
                let d = copy_details(
                    &base,
                    &[
                        ("parentId", json!(l.parent_id)),
                        ("role", json!(l.role)),
                        ("coversWorkingArea", json!(l.covers_working_area)),
                        ("workingAreaCoverage", json!(l.working_area_coverage)),
                    ],
                );
                if let Some(f) = add("ui.overlay", l.confidence, l.rect, d.clone()) {
                    out.push(f);
                }
                if (l.kind == LAYER_WINDOW_MENU || l.role == "window-menu")
                    && let Some(f) = add("ui.window-menu", l.confidence, l.rect, d.clone())
                {
                    out.push(f);
                }
                if l.kind == LAYER_CONTEXT_MENU || l.role == "context-menu" {
                    // Annotate as a context menu when the pixel/other probers
                    // did not already provide one at this rect.
                    let exists = self.evidence("desktop.context-menu").iter().any(|e| e.rect.iou(&l.rect) >= 0.5);
                    if !exists
                        && let Some(f) = add("desktop.context-menu", l.confidence, l.rect, d)
                    {
                        out.push(f);
                    }
                }
            }
            if l.content_changed || l.tab_switch {
                let d = copy_details(
                    &base,
                    &[
                        ("of", json!(l.id)),
                        ("windowId", json!(l.window_id)),
                        ("workingAreaChanged", json!(l.working_area_changed)),
                        ("chromeChanged", json!(l.chrome_changed)),
                    ],
                );
                if let Some(f) = add("desktop.window-content", l.confidence, l.working_area, d.clone()) {
                    out.push(f);
                }
                if l.tab_switch
                    && let Some(f) = add("ui.tab-content", l.confidence, l.working_area, d)
                {
                    out.push(f);
                }
            }
            if l.inferred && (l.kind == LAYER_WINDOW || l.kind == LAYER_DIALOG || l.kind == LAYER_ICON || l.kind == LAYER_PANEL) {
                // Being covered is not being closed: keep the hidden window/dialog
                // (or covered desktop icon/panel) visible to the concept graph as
                // an inferred occluded instance.
                let cid = match l.kind.as_str() {
                    LAYER_DIALOG => "desktop.dialog",
                    LAYER_ICON => C_ICON,
                    LAYER_PANEL => C_PANEL,
                    _ => C_WINDOW,
                };
                let conf = l.confidence * 0.8;
                let mut d = copy_details(&base, &[("inferred", json!(true)), ("occluded", json!(true)), ("visible", json!(l.visible_area > 0))]);
                for (i, fr) in l.visible_fragments.iter().enumerate() {
                    d.insert(format!("fragment{i}"), crate::probe::probers::rect_details(*fr));
                }
                if let Some(f) = add(cid, conf, l.rect, d) {
                    out.push(f);
                }
            }
        }
        out
    }
}

impl LayerModel {
    /// The layer an evidence item was read from.
    fn layer_for_evidence(&self, e: &Evidence) -> Option<&Layer> {
        let cid = e.concept_id.as_str();
        let kind_ok = |l: &Layer| match cid {
            C_WINDOW => l.kind == LAYER_WINDOW || l.kind == LAYER_DIALOG,
            "desktop.dialog" => l.kind == LAYER_DIALOG,
            C_MENU | "desktop.context-menu" | "desktop.dropdown" | "desktop.applications-menu" => is_menu_kind(&l.kind),
            C_PANEL | "desktop.dock" => l.kind == LAYER_PANEL,
            C_ICON => l.kind == LAYER_ICON,
            "desktop.window-header" | "desktop.window-content" | "desktop.window-button" => {
                l.kind == LAYER_WINDOW || l.kind == LAYER_DIALOG
            }
            "desktop.cursor" => l.kind == LAYER_CURSOR,
            _ => l.kind != LAYER_DESKTOP && l.kind != LAYER_CURSOR,
        };
        let mut best: Option<&Layer> = None;
        let mut best_score = 0.0;
        for l in &self.layers {
            if !kind_ok(l) {
                continue;
            }
            let mut score = l.rect.iou(&e.rect);
            if l.rect.contains_rect(&e.rect) {
                score = score.max(0.5 + 0.5 * e.rect.area() as f64 / 1.max(l.rect.area()) as f64);
            }
            if score < 0.35 {
                continue;
            }
            // Stacked windows share one rectangle (a maximised browser over the
            // terminals it covers): their scores tie, and the pixels read there
            // are the topmost window's — what the evidence was read from. The
            // layer with the higher z wins a tie, never the first layer listed.
            if best.is_none_or(|b| score > best_score + 1e-9 || (score >= best_score - 1e-9 && l.z > b.z)) {
                best_score = score;
                best = Some(l);
            }
        }
        best
    }
}

/// Exposes the layer model to the concept graph: when any layer concept
/// (ui.layer, occlusion, overlay, split fragments, tab content) is looked
/// for, the current evidence is gathered and the layer facts are published
/// once. The model itself is also used directly by the engine for click
/// points and verification, without needing this prober.
pub struct LayerProber;

impl Prober for LayerProber {
    fn id(&self) -> &str {
        "pixel.layers"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Builds the z-ordered layer model: which window/dialog/menu covers which, what remains visible (split fragments), working-area coverage and tab-content changes."
    }

    fn needs(&self) -> Vec<String> {
        Vec::new()
    }

    fn probe(&self, ctx: &Ctx, obs: &Observation, px: &Pixels, scope: &Scope) -> anyhow::Result<Vec<Evidence>> {
        if let Some(s) = scope.space.as_deref() {
            for cid in [C_WINDOW, "desktop.dialog", C_MENU, "desktop.context-menu", C_PANEL, C_ICON] {
                if let Err(e) = s.ensure_evidence(ctx, px.obs(), cid, 0)
                    && ctx.is_done()
                {
                    return Err(e);
                }
            }
        }
        obs.refresh_layers(scope.space.as_deref());
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// An in-memory concept space with the seeded catalog (Go `newTestSpace`).
    fn layer_test_space() -> Arc<Space> {
        let store = open_sqlite_store_shared(":memory:").expect("in-memory store");
        Space::new_space_with(Some(store), "1920x1080", default_config(), false).expect("concept space")
    }

    // ---- synthetic screens (a local copy of Go's synth_test.go helpers) ----

    const PANEL_COLOR: [u8; 3] = [0xf6, 0xf5, 0xf4];
    const BORDER_COLOR: [u8; 3] = [0xb2, 0xac, 0xa6];
    const TEXT_DARK: [u8; 3] = [0x22, 0x22, 0x22];
    const WINDOW_BODY: [u8; 3] = [0xf0, 0xf0, 0xf0];
    const WINDOW_HEADER: [u8; 3] = [0xc4, 0xc4, 0xc4];
    const BUTTON_FACE: [u8; 3] = [0xe4, 0xe4, 0xe4];
    const MENU_COLOR: [u8; 3] = [0xf7, 0xf7, 0xf7];
    const ICON_BLUE: [u8; 3] = [0x00, 0xaa, 0xde];
    const LIGHT_TEXT: [u8; 3] = [0xdc, 0xdc, 0xdc];
    const ICON_GREEN: [u8; 3] = [0x30, 0xb0, 0x50];
    const ICON_ORANGE: [u8; 3] = [0xf0, 0x90, 0x20];

    /// Paints a popup: a light panel with a left column of small icons and
    /// rows of text-like bars, like an application menu (Go `drawMenu`).
    fn draw_menu(img: &mut Frame, r: Rect) {
        fill(img, r, MENU_COLOR);
        let mut i = 0;
        while r.y0 + 60 + i * 26 < r.y1 - 20 {
            let y = r.y0 + 60 + i * 26;
            fill(img, Rect::new(r.x0 + 8, y, r.x0 + 22, y + 14), ICON_BLUE);
            fill(img, Rect::new(r.x0 + 28, y + 2, r.x0 + 28 + 60 + (i % 3) * 12, y + 12), TEXT_DARK);
            i += 1;
        }
    }

    fn fill(img: &mut Frame, r: Rect, c: [u8; 3]) {
        let b = img.bounds();
        let (x0, y0) = (r.x0.max(b.x0), r.y0.max(b.y0));
        let (x1, y1) = (r.x1.min(b.x1), r.y1.min(b.y1));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        for y in y0..y1 {
            for x in x0..x1 {
                img.set(x, y, [c[0], c[1], c[2], 255]);
            }
        }
    }

    /// A simplified XFCE-like screen: black desktop, a light top panel, a
    /// window with a header and three buttons.
    struct SynthScreen {
        img: Frame,
    }

    impl SynthScreen {
        fn new(w: i32, h: i32) -> SynthScreen {
            let mut img = Frame::new(w as u32, h as u32);
            fill(&mut img, Rect::new(0, 0, w, h), [0, 0, 0]);
            SynthScreen { img }
        }

        /// A colourful icon with its name below it (Go `withDesktopIcon`).
        fn with_desktop_icon(mut self, r: Rect) -> SynthScreen {
            fill(&mut self.img, r, ICON_GREEN);
            fill(&mut self.img, Rect::new(r.x0 + 8, r.y0 + 8, r.x1 - 8, r.y1 - 8), ICON_ORANGE);
            for i in 0..4 {
                let x = r.x0 + i * 12;
                fill(&mut self.img, Rect::new(x, r.y1 + 4, x + 8, r.y1 + 15), LIGHT_TEXT);
            }
            self
        }

        fn with_panel(mut self) -> SynthScreen {
            fill(&mut self.img, Rect::new(0, 0, 1920, 26), PANEL_COLOR);
            fill(&mut self.img, Rect::new(0, 26, 1920, 27), BORDER_COLOR);
            self
        }

        /// A window with a header, a title and window buttons at the right end
        /// of the header; the close button is the rightmost.
        fn with_window(mut self, r: Rect) -> SynthScreen {
            fill(&mut self.img, r, WINDOW_BODY);
            fill(&mut self.img, Rect::new(r.x0, r.y0, r.x1, r.y0 + 28), WINDOW_HEADER);
            for i in 0..6 {
                let x = r.x0 + 12 + i * 7;
                fill(&mut self.img, Rect::new(x, r.y0 + 9, x + 4, r.y0 + 20), TEXT_DARK);
            }
            for (i, bx) in [r.x1 - 96, r.x1 - 64, r.x1 - 32].into_iter().enumerate() {
                fill(&mut self.img, Rect::new(bx, r.y0 + 2, bx + 28, r.y0 + 26), BUTTON_FACE);
                let (gx, gy) = (bx + 9, r.y0 + 9);
                match i {
                    0 => fill(&mut self.img, Rect::new(gx, gy + 8, gx + 10, gy + 10), TEXT_DARK),
                    1 => {
                        fill(&mut self.img, Rect::new(gx, gy, gx + 10, gy + 2), TEXT_DARK);
                        fill(&mut self.img, Rect::new(gx, gy + 8, gx + 10, gy + 10), TEXT_DARK);
                        fill(&mut self.img, Rect::new(gx, gy, gx + 2, gy + 10), TEXT_DARK);
                        fill(&mut self.img, Rect::new(gx + 8, gy, gx + 10, gy + 10), TEXT_DARK);
                    }
                    _ => {
                        for d in 0..10 {
                            fill(&mut self.img, Rect::new(gx + d, gy + d, gx + d + 1, gy + d + 1), TEXT_DARK);
                            fill(&mut self.img, Rect::new(gx + 9 - d, gy + d, gx + 10 - d, gy + d + 1), TEXT_DARK);
                        }
                    }
                }
            }
            self
        }
    }

    fn layer_test_x11(ws: &[X11Window]) -> String {
        let ws: Vec<X11Window> = ws
            .iter()
            .map(|w| {
                let mut w = w.clone();
                if w.desktop == 0 {
                    w.desktop = -2;
                }
                w
            })
            .collect();
        json!({"windows": ws, "desktop": 0, "desktops": 1}).to_string()
    }

    fn layer_test_obs(img: Frame, windows: &str, cursor: (i32, i32)) -> Arc<Observation> {
        let obs = Observation::new(1, Some(Arc::new(img)), None);
        obs.set_windows(windows);
        obs.set_cursor(cursor.0, cursor.1, true);
        Arc::new(obs)
    }

    fn win(id: u32, title: &str, class: &str, type_: &str, x: i32, y: i32, w: i32, h: i32, stack_rank: i32) -> X11Window {
        X11Window {
            id,
            title: title.to_string(),
            class: class.to_string(),
            type_: type_.to_string(),
            x,
            y,
            width: w,
            height: h,
            stack_rank,
            ..Default::default()
        }
    }

    fn layer_by_window<'a>(m: &'a LayerModel, id: u32) -> &'a Layer {
        m.find_window(id).unwrap_or_else(|| panic!("no layer for window {id}; layers={:?}", layer_summary(m)))
    }

    fn layer_summary(m: &LayerModel) -> Vec<String> {
        m.layers.iter().map(|l| format!("{}({},z={})", l.id, l.kind, l.z)).collect()
    }

    fn ev(cid: &str, pid: &str, conf: f64, rect: Rect) -> Evidence {
        Evidence::new(cid, pid, conf, rect)
    }

    fn sum_area(rs: &[Rect]) -> i32 {
        rs.iter().map(|r| r.area()).sum()
    }

    fn dialog_and_cover(dialog_rank: i32, cover_rank: i32) -> String {
        layer_test_x11(&[
            win(10, "Dialog", "app", "dialog", 300, 200, 600, 400, dialog_rank),
            win(11, "Covering window", "app", "normal", 500, 100, 200, 600, cover_rank),
        ])
    }

    // ---- tests ----

    /// Go `TestLayerGeometryFragments`.
    #[test]
    fn layer_geometry_fragments() {
        let r = Rect::new(300, 200, 900, 600);
        // A window crossing the dialog from top to bottom leaves two pieces.
        let occ = Rect::new(500, 150, 700, 650);
        let vis = subtract_rects(r, &[occ]);
        assert_eq!(vis.len(), 2, "visible rects = {vis:?}, want 2");
        let frags = fragments_of_visible(&vis);
        assert_eq!(frags.len(), 2, "fragments = {frags:?}, want 2");
        let area: i32 = vis.iter().map(|v| v.area()).sum();
        assert_eq!(area, 160000, "visible area = {area}, want 160000");
        assert!(
            vis[0].x0 == 300 && vis[0].x1 == 500 && vis[1].x0 == 700 && vis[1].x1 == 900,
            "fragments are not the left/right wings: {vis:?}"
        );

        // An occluder inside the dialog leaves a connected ring, not a split.
        let ring_vis = subtract_rects(r, &[Rect::new(500, 300, 700, 500)]);
        let ring = fragments_of_visible(&ring_vis);
        assert_eq!(ring.len(), 1, "ring fragments = {ring:?}, want one connected fragment");
        assert_eq!(sum_area(&ring_vis), 240000 - 40000, "ring visible area");

        // Fully covered.
        let full = subtract_rects(r, &[Rect::new(200, 100, 1000, 700)]);
        assert!(full.is_empty() && fragments_of_visible(&full).is_empty(), "fully covered visible = {full:?}");
    }

    /// Go `TestX11WindowParsingStackingMetadata`.
    #[test]
    fn x11_window_parsing_stacking_metadata() {
        let wj = r#"{"windows":[{"id":7,"title":"Dlg","class":"app","type":"dialog","x":10,"y":20,"width":300,"height":200,"stackRank":4,"transientFor":3,"desktop":1,"modal":true,"opacity":0.8}],"desktop":1}"#;
        let obs = Observation::new(1, None, None);
        obs.set_windows(wj);
        let ws = x11_windows_of(&obs);
        assert_eq!(ws.len(), 1, "windows = {ws:?}");
        let w = &ws[0];
        assert!(
            w.stack_rank == 4 && w.transient_for == 3 && w.desktop == 1 && w.modal && w.opacity == 0.8,
            "parsed metadata = {w:?}"
        );
        assert_eq!(w.rect(), Rect::new(10, 20, 310, 220), "rect = {:?}", w.rect());
        assert_eq!(x11_layer_kind(w), LAYER_DIALOG, "kind = {}", x11_layer_kind(w));
    }

    /// Go `TestLayerModelSplitDialogFromX11Stacking`.
    #[test]
    fn layer_model_split_dialog_from_x11_stacking() {
        let img = SynthScreen::new(1920, 1080).img;
        let obs = layer_test_obs(img.clone(), &dialog_and_cover(1, 2), (10, 10));
        let m = obs.layers();
        let dialog = layer_by_window(&m, 10);
        let cover = layer_by_window(&m, 11);
        assert_eq!(dialog.kind, LAYER_DIALOG, "dialog kind = {}", dialog.kind);
        assert!(
            dialog.split && dialog.visible_fragments.len() == 2,
            "dialog should be split into 2 visible parts: split={} fragments={:?}",
            dialog.split,
            dialog.visible_fragments
        );
        assert!(!dialog.fully_occluded, "dialog must not be fully occluded");
        assert!((0.32..=0.35).contains(&dialog.occlusion), "dialog occlusion = {:.3}, want ~0.333", dialog.occlusion);
        assert!(
            dialog.covered_by.iter().any(|c| c == &cover.id) && cover.covers.iter().any(|c| c == &dialog.id),
            "covering relation missing: dialog coveredBy={:?} cover covers={:?}",
            dialog.covered_by,
            cover.covers
        );
        assert!(cover.z > dialog.z, "stacking wrong: dialog z={} cover z={}", dialog.z, cover.z);

        // The centre of the dialog (and a control in the covered middle) must not
        // be clicked through the covering window.
        let center = Point::new(600, 400);
        if cover.rect.contains_point(center.x, center.y) {
            let pt = m.click_point_for(dialog.rect, Some(dialog), Some(center)).expect("no clickable point in the split dialog");
            assert!(
                !cover.rect.contains_point(pt.x, pt.y) && dialog.rect.contains_point(pt.x, pt.y),
                "click point {pt:?} is not in a visible dialog wing (cover {:?}, dialog {:?})",
                cover.rect,
                dialog.rect
            );
        }
        let hidden_button = Rect::new(520, 300, 680, 500);
        if let Some(pt) = m.click_point_for(hidden_button, Some(dialog), Some(Point::new(600, 400))) {
            panic!("clicked hidden button at {pt:?}");
        }

        // Reversing the stacking order puts the dialog above the window: it is
        // fully visible again.
        let obs2 = layer_test_obs(img.clone(), &dialog_and_cover(2, 1), (10, 10));
        let m2 = obs2.layers();
        let d2 = layer_by_window(&m2, 10);
        assert!(
            d2.occlusion == 0.0 && !d2.split && d2.opaque,
            "dialog above window should be fully visible: occlusion={:.3} split={}",
            d2.occlusion,
            d2.split
        );
        assert!(d2.z > layer_by_window(&m2, 11).z, "dialog should be above window in stack");

        // A window covering the whole dialog hides it completely, but it still
        // exists in the model.
        let wj3 = layer_test_x11(&[
            win(10, "Dialog", "app", "dialog", 300, 200, 600, 400, 1),
            win(11, "Big window", "app", "normal", 200, 100, 800, 700, 2),
        ]);
        let m3 = layer_test_obs(img, &wj3, (10, 10)).layers();
        let d3 = layer_by_window(&m3, 10);
        assert!(
            d3.fully_occluded && d3.visible_area == 0 && d3.visible_fragments.is_empty(),
            "fully covered dialog: fully={} area={} frags={:?}",
            d3.fully_occluded,
            d3.visible_area,
            d3.visible_fragments
        );
        if let Some(pt) = m3.click_point_for(d3.rect, Some(d3), Some(Point::new(600, 400))) {
            panic!("fully covered dialog got click point {pt:?}");
        }
    }

    /// Go `TestLayerWindowMenuCoversWorkingAreaAndContextMenuCoversIcons`.
    #[test]
    fn layer_window_menu_covers_working_area_and_context_menu_covers_icons() {
        let img = SynthScreen::new(1920, 1080).with_panel().with_window(Rect::new(200, 100, 1200, 900)).img;
        let wj = layer_test_x11(&[win(20, "File Manager", "thunar", "normal", 200, 100, 1000, 800, 1)]);
        let obs = layer_test_obs(img, &wj, (300, 150));
        obs.add(ev("desktop.window-header", "pixel.header", 0.9, Rect::new(200, 100, 1200, 132)));
        let mut menu_ev = ev(C_MENU, "pixel.menu", 0.85, Rect::new(250, 200, 550, 600));
        menu_ev.set_detail("static", json!(true));
        menu_ev.set_detail("lines", json!(8));
        obs.add(menu_ev);

        let m = obs.layers();
        let win_layer = layer_by_window(&m, 20);
        assert!(
            win_layer.working_area.y0 >= 150 && win_layer.working_area.y1 == 900,
            "working area = {:?}, want below chrome to window bottom",
            win_layer.working_area
        );
        let menu = m.layer_at(Rect::new(250, 200, 550, 600), 0.5).unwrap_or_else(|| panic!("menu layer not found; layers={:?}", layer_summary(&m)));
        assert!(menu.kind == LAYER_WINDOW_MENU && menu.role == "window-menu", "menu kind={} role={}, want window-menu", menu.kind, menu.role);
        assert!(menu.parent_id == win_layer.id && menu.overlay, "menu parent={:?} overlay={}, want {}", menu.parent_id, menu.overlay, win_layer.id);
        assert!(
            menu.covers_working_area && menu.working_area_coverage >= 0.15,
            "menu should cover working area: covers={} coverage={:.3}",
            menu.covers_working_area,
            menu.working_area_coverage
        );
        // A right-click point under the menu must move to a visible part of the
        // working area, not click the menu.
        let pt = m.click_point_for(win_layer.working_area, Some(win_layer), Some(Point::new(400, 400))).expect("no visible point in working area");
        assert!(
            !menu.rect.contains_point(pt.x, pt.y) && win_layer.working_area.contains_point(pt.x, pt.y),
            "working-area click point {pt:?} landed under the menu {:?}",
            menu.rect
        );

        // Context menu over desktop icons.
        let obs2 = layer_test_obs(SynthScreen::new(1920, 1080).img, "", (140, 140));
        obs2.add(ev(C_ICON, "pixel.desktop-icon", 0.8, Rect::new(100, 220, 148, 268)));
        obs2.add(ev(C_ICON, "pixel.desktop-icon", 0.8, Rect::new(150, 200, 190, 240))); // fully under menu
        obs2.add(ev("desktop.context-menu", "pixel.menu", 0.9, Rect::new(140, 140, 400, 500)));
        let m2 = obs2.layers();
        let ctx = m2.layer_at(Rect::new(140, 140, 400, 500), 0.5).expect("context menu layer missing");
        assert!(ctx.kind == LAYER_CONTEXT_MENU && ctx.role == "context-menu", "context menu layer = {ctx:?}");
        let icons = m2.layers_of_kind(LAYER_ICON);
        assert_eq!(icons.len(), 2, "icons = {:?}", layer_summary(&m2));
        for ic in icons {
            assert!(ctx.covers.iter().any(|c| c == &ic.id), "context menu should cover icon {}: covers={:?}", ic.id, ctx.covers);
            if ic.rect.x0 == 150 {
                assert!(ic.fully_occluded && ic.visible_area == 0, "icon under menu should be fully occluded: {ic:?}");
                assert!(m2.click_point_for(ic.rect, Some(ic), None).is_none(), "fully covered icon got a click point");
            } else {
                assert!(ic.visible_area != 0, "partially covered icon should keep a visible part: {ic:?}");
            }
        }
    }

    /// Go `TestLayerBrowserTabSwitchReplacesWorkingAreaOnly`.
    #[test]
    fn layer_browser_tab_switch_replaces_working_area_only() {
        let win_rect = Rect::new(200, 100, 1400, 900);
        let make = |body: [u8; 3], bar_x: i32, bar_w: i32, bar_color: [u8; 3]| -> Frame {
            let mut sc = SynthScreen::new(1920, 1080).with_panel().with_window(win_rect);
            fill(&mut sc.img, Rect::new(210, 200, 1390, 890), body);
            for i in 0..8 {
                let y = 260 + i * 60;
                fill(&mut sc.img, Rect::new(bar_x, y, bar_x + bar_w, y + 18), bar_color);
            }
            sc.img
        };
        let ref_img = make([30, 60, 150], 260, 500, [220, 220, 240]);
        let cur_img = make([40, 150, 70], 300, 800, [230, 240, 200]);
        let wj = layer_test_x11(&[win(30, "Mozilla Firefox", "firefox", "normal", 200, 100, 1200, 800, 1)]);
        let ref_obs = layer_test_obs(ref_img, &wj, (10, 10));
        let cur_obs = Observation::new(2, Some(Arc::new(cur_img)), Some(ref_obs));
        cur_obs.set_windows(wj);
        cur_obs.set_cursor(10, 10, true);
        let m = cur_obs.layers();
        let win_layer = layer_by_window(&m, 30);
        assert!(
            win_layer.content_changed && win_layer.tab_switch,
            "tab switch not detected: content={} tab={} wa={:.3} chrome={:.3}",
            win_layer.content_changed,
            win_layer.tab_switch,
            win_layer.working_area_changed,
            win_layer.chrome_changed
        );
        assert!(
            win_layer.working_area_changed >= 0.5 && win_layer.chrome_changed <= 0.12,
            "change stats: working={:.3} chrome={:.3}",
            win_layer.working_area_changed,
            win_layer.chrome_changed
        );
        assert_eq!(m.layers_of_kind(LAYER_WINDOW).len(), 1, "tab switch created extra window layers: {:?}", layer_summary(&m));
    }

    /// Go `TestLayerPixelSplitInferenceAroundOccluder`.
    #[test]
    fn layer_pixel_split_inference_around_occluder() {
        let mut img = SynthScreen::new(1920, 1080).img;
        // Two same-colored visible wings of a dialog behind a central window.
        fill(&mut img, Rect::new(300, 200, 500, 600), [210, 220, 235]);
        fill(&mut img, Rect::new(700, 200, 900, 600), [210, 220, 235]);
        fill(&mut img, Rect::new(500, 150, 700, 650), [90, 120, 160]);
        let obs = layer_test_obs(img, "", (10, 10));
        obs.add(ev(C_WINDOW, "pixel.frame", 0.65, Rect::new(300, 200, 500, 600)));
        obs.add(ev(C_WINDOW, "pixel.frame", 0.65, Rect::new(700, 200, 900, 600)));
        obs.add(ev(C_WINDOW, "pixel.frame", 0.8, Rect::new(500, 150, 700, 650)));
        let m = obs.layers();
        let inferred = m.layers.iter().find(|l| l.inferred && l.rect == Rect::new(300, 200, 900, 600)).unwrap_or_else(|| panic!("split object was not reconstructed; layers={:?}", layer_summary(&m)));
        assert!(
            inferred.split && inferred.visible_fragments.len() == 2 && !inferred.fully_occluded,
            "inferred split layer = {inferred:?}"
        );
        assert!((0.30..=0.40).contains(&inferred.occlusion), "inferred occlusion = {:.3}, want ~0.333", inferred.occlusion);
    }

    /// Go `TestLayerTemporalOcclusionKeepsSplitDialog`.
    #[test]
    fn layer_temporal_occlusion_keeps_split_dialog() {
        let mut prev_img = SynthScreen::new(1920, 1080).img;
        let mut cur_img = SynthScreen::new(1920, 1080).img;
        // A dialog is visible in the previous frame.
        fill(&mut prev_img, Rect::new(300, 200, 900, 600), [215, 220, 230]);
        fill(&mut cur_img, Rect::new(300, 200, 500, 600), [215, 220, 230]);
        fill(&mut cur_img, Rect::new(700, 200, 900, 600), [215, 220, 230]);
        fill(&mut cur_img, Rect::new(500, 150, 700, 650), [60, 80, 120]);

        let prev = layer_test_obs(prev_img, "", (10, 10));
        prev.add(ev(C_WINDOW, "pixel.frame", 0.7, Rect::new(300, 200, 900, 600)));
        let cur = Observation::new(2, Some(Arc::new(cur_img)), Some(prev));
        cur.set_cursor(10, 10, true);
        // Only the covering window is detected by the pixels now.
        cur.add(ev(C_WINDOW, "pixel.frame", 0.8, Rect::new(500, 150, 700, 650)));

        let m = cur.layers();
        let kept = m.layers.iter().find(|l| l.inferred && l.rect == Rect::new(300, 200, 900, 600)).unwrap_or_else(|| panic!("covered dialog was forgotten; layers={:?}", layer_summary(&m)));
        assert!(kept.split && kept.visible_fragments.len() == 2, "temporally preserved dialog should still be split: {kept:?}");
        assert!(!kept.fully_occluded, "dialog with two wings marked fully occluded");
    }

    /// Go `TestPanelItemOwnerIsItsPanel` (the owner part).
    #[test]
    fn panel_item_owner_is_its_panel() {
        let img = SynthScreen::new(1920, 1080).img;
        let wj = layer_test_x11(&[win(3, "plasmashell", "plasmashell", "dock", 0, 1024, 1920, 56, 0)]);
        let obs = layer_test_obs(img, &wj, (10, 10));
        obs.add(ev(C_PANEL, "pixel.panel", 0.9, Rect::new(0, 1024, 1920, 1080)));
        obs.add(ev(C_WINDOW, "pixel.regions", 0.8, Rect::new(24, 536, 1920, 1080)));
        let lm = obs.layers();
        let owner = lm.owner_for_concept(Rect::new(17, 1032, 44, 1072), C_APPLICATIONS_BUTTON).expect("no owner");
        assert_eq!(owner.kind, LAYER_PANEL, "applications button owner = {owner:?}, want the panel layer");
        // The panel is not a cover over its own buttons.
        let (vis, hidden) = lm.visibility(Rect::new(17, 1032, 44, 1072), owner.z);
        assert_eq!(hidden, 0.0, "panel button reported covered: {vis:?}");
    }

    /// Go `TestTemporalOcclusionRetainsIconUnderContextMenu` (the evidence the
    /// probers would have found is added directly).
    #[test]
    fn temporal_occlusion_retains_icon_under_context_menu() {
        let icon = Rect::new(100, 100, 148, 148);
        let before = SynthScreen::new(1920, 1080).img;
        let mut after = SynthScreen::new(1920, 1080).img;
        // A context menu opens directly over the icon, hiding all of it.
        fill(&mut after, Rect::new(80, 80, 400, 400), [247, 247, 247]);
        let ref_ = layer_test_obs(before, "", (150, 150));
        ref_.add(ev(C_ICON, "pixel.desktop-icon", 0.8, icon));
        let cur = Observation::new(2, Some(Arc::new(after)), Some(ref_));
        cur.set_cursor(150, 150, true);
        let mut menu = ev(C_MENU, "pixel.menu", 0.9, Rect::new(80, 80, 400, 400));
        menu.set_detail("static", json!(true));
        cur.add(menu);
        let m = cur.layers();
        let menu = m.layer_at(Rect::new(80, 80, 400, 400), 0.5).unwrap_or_else(|| panic!("context menu layer missing (layers={:?})", layer_summary(&m)));
        assert_eq!(menu.kind, LAYER_CONTEXT_MENU, "context menu layer = {menu:?}");
        let icon_layer = m.layers.iter().find(|l| l.kind == LAYER_ICON && l.rect.iou(&icon) >= 0.6).unwrap_or_else(|| panic!("icon under the context menu was forgotten; layers={:?}", layer_summary(&m)));
        assert!(
            icon_layer.fully_occluded || icon_layer.occlusion >= 0.9,
            "icon should be (almost) fully covered: {icon_layer:?}"
        );
        assert!(
            menu.covers.iter().any(|c| c == &icon_layer.id) || icon_layer.covered_by.iter().any(|c| c == &menu.id),
            "covering relation missing: menu covers={:?} icon coveredBy={:?}",
            menu.covers,
            icon_layer.covered_by
        );
    }

    /// Go `TestContextMenuOverDesktopProbers` (with the menu evidence added
    /// directly) and Go `TestLayerEvidenceDoesNotFeedBackIntoTheModel`.
    #[test]
    fn layer_evidence_does_not_feed_back_into_the_model() {
        // A menu over the desktop must not produce a phantom window layer of its
        // own size, and its parent is the desktop.
        let obs = layer_test_obs(SynthScreen::new(1920, 1080).img, "", (150, 130));
        let mut menu = ev(C_MENU, "pixel.menu", 0.9, Rect::new(110, 110, 380, 450));
        menu.set_detail("static", json!(true));
        obs.add(menu);
        let m = obs.refresh_layers(None);
        let menu = m
            .layers
            .iter()
            .find(|l| (l.kind == LAYER_CONTEXT_MENU || l.kind == LAYER_MENU) && l.rect.iou(&Rect::new(110, 110, 380, 450)) >= 0.5)
            .unwrap_or_else(|| panic!("no context menu layer; layers={:?}", layer_summary(&m)));
        assert!(menu.kind == LAYER_CONTEXT_MENU && menu.role == "context-menu", "menu classified as {}/{}, want context-menu", menu.kind, menu.role);
        for w in m.layers_of_kind(LAYER_WINDOW) {
            assert!(w.rect.iou(&menu.rect) < 0.45, "context menu produced a phantom window layer: {w:?}");
        }
        let parent = m.find(&menu.parent_id).unwrap_or_else(|| panic!("context menu parent = {:?}, want desktop", menu.parent_id));
        assert_eq!(parent.kind, LAYER_DESKTOP, "context menu parent = {:?}, want desktop", menu.parent_id);
        // The layer facts were published once, as evidence of their own.
        assert!(obs.evidence("ui.layer").iter().any(|e| e.detail_string("layerKind") == LAYER_DESKTOP || e.rect == menu.rect));
        assert!(!obs.evidence("ui.overlay").is_empty(), "overlay evidence published");

        // Adding any evidence invalidates the model cache; the derived inferred
        // window published by refresh_layers must not be re-read as a pixel window.
        let mut prev_img = SynthScreen::new(1920, 1080).img;
        let mut cur_img = SynthScreen::new(1920, 1080).img;
        fill(&mut prev_img, Rect::new(300, 200, 900, 600), [215, 220, 230]);
        fill(&mut cur_img, Rect::new(300, 200, 500, 600), [215, 220, 230]);
        fill(&mut cur_img, Rect::new(700, 200, 900, 600), [215, 220, 230]);
        fill(&mut cur_img, Rect::new(500, 150, 700, 650), [60, 80, 120]);
        let ref_ = layer_test_obs(prev_img, "", (10, 10));
        ref_.add(ev(C_WINDOW, "pixel.frame", 0.7, Rect::new(300, 200, 900, 600)));
        let cur = Observation::new(2, Some(Arc::new(cur_img)), Some(ref_));
        cur.add(ev(C_WINDOW, "pixel.frame", 0.8, Rect::new(500, 150, 700, 650)));
        cur.refresh_layers(None);
        cur.add(ev("desktop.label", "pixel.text", 0.6, Rect::new(10, 10, 100, 30)));
        let m = cur.layers();
        let (inferred, real) = m.layers.iter().filter(|l| l.kind == LAYER_WINDOW).fold((0, 0), |(i, r), l| if l.inferred { (i + 1, r) } else { (i, r + 1) });
        assert_eq!((inferred, real), (1, 1), "inferred={} real={} layers={:?}", inferred, real, layer_summary(&m));
    }

    #[test]
    fn subtract_rect_splits_and_keeps_disjoint_pieces() {
        let r = Rect::new(0, 0, 10, 10);
        // No overlap: the rectangle itself.
        assert_eq!(subtract_rect(r, Rect::new(10, 0, 20, 10)), vec![r]);
        // A cover crossing the whole height leaves the left and right wings.
        let pieces = subtract_rect(r, Rect::new(4, -5, 6, 50));
        assert_eq!(pieces, vec![Rect::new(0, 0, 4, 10), Rect::new(6, 0, 10, 10)]);
        let (vis, hidden) = (subtract_rects(r, &[Rect::new(0, 0, 10, 5)]), 0.5);
        assert_eq!(sum_area(&vis) as f64 / r.area() as f64, 1.0 - hidden);
    }

    #[test]
    fn layer_kinds_and_orders() {
        assert_eq!(layer_concept_for_kind(LAYER_DESKTOP), "desktop");
        assert_eq!(layer_concept_for_kind(LAYER_PANEL), C_PANEL);
        assert_eq!(layer_concept_for_kind(LAYER_WINDOW_MENU), C_MENU);
        assert_eq!(layer_semantic_order(LAYER_DESKTOP, 3), -997);
        assert_eq!(layer_semantic_order(LAYER_CURSOR, 3), 10003);
        assert!(layer_kind_priority(LAYER_TOOLTIP) > layer_kind_priority(LAYER_MENU));
        assert!(layer_specificity(LAYER_WINDOW_MENU) > layer_specificity(LAYER_MENU));
        assert!(layer_kinds_compatible(LAYER_MENU, LAYER_POPUP));
        assert!(layer_kinds_compatible(LAYER_WINDOW, LAYER_DIALOG));
        assert!(!layer_kinds_compatible(LAYER_PANEL, LAYER_WINDOW));
        assert_eq!(pixel_rect_precision("x11.windows"), 100);
        assert_eq!(pixel_rect_precision("pixel.unknown"), 40);
        assert_eq!(pixel_layer_id(LAYER_MENU, Rect::new(1, 2, 3, 4)), "px:menu:1_2_3_4");
    }

    #[test]
    fn browser_layer_by_name() {
        let mut l = Layer { kind: LAYER_WINDOW.to_string(), ..Default::default() };
        assert!(!is_browser_layer(&l));
        l.class = "Firefox".to_string();
        assert!(is_browser_layer(&l));
        l.class = String::new();
        l.title = "File Manager".to_string();
        assert!(!is_browser_layer(&l));
    }

    /// Go `TestDeltaWindowSuppressedOnTabSwitch`.
    #[test]
    fn delta_window_suppressed_on_tab_switch() {
        let s = layer_test_space();
        let win_rect = Rect::new(200, 100, 1400, 900);
        let make_frame = |body: [u8; 3], bar_x: i32| -> Frame {
            let mut sc = SynthScreen::new(1920, 1080).with_panel().with_window(win_rect);
            fill(&mut sc.img, Rect::new(210, 190, 1390, 890), body);
            for i in 0..8 {
                let y = 250 + i * 60;
                fill(&mut sc.img, Rect::new(bar_x, y, bar_x + 500, y + 18), [240, 240, 240]);
            }
            sc.img
        };
        let ref_img = make_frame([30, 60, 150], 260);
        let cur_img = make_frame([40, 150, 70], 300);
        let wj = layer_test_x11(&[win(30, "Mozilla Firefox", "firefox", "normal", 200, 100, 1200, 800, 1)]);
        let ref_obs = s.new_observation(Some(Arc::new(ref_img.clone())), &wj, Point::new(10, 10), true, Duration::ZERO);
        let cur = s.new_observation(Some(Arc::new(cur_img.clone())), &wj, Point::new(10, 10), true, Duration::ZERO);
        if !content_only_change(&cur, &ref_obs, Rect::new(210, 190, 1390, 890)) {
            panic!("contentOnlyChange did not see the tab switch");
        }
        let px = Pixels::new(cur.clone(), DeltaWindowProber.id());
        let scope = Scope { space: Some(s.clone()), ..Default::default() };
        let evs = DeltaWindowProber.probe(&Ctx::background(), &cur, &px, &scope).expect("probe");
        for e in &evs {
            if e.concept_id == C_WINDOW {
                panic!("tab switch produced a ghost window: {:?}", e.rect);
            }
        }
        // The same change with no window present in the previous frame IS a new
        // window and must not be suppressed.
        let empty = s.new_observation(
            Some(Arc::new(SynthScreen::new(1920, 1080).with_panel().img)),
            "",
            Point::new(10, 10),
            true,
            Duration::ZERO,
        );
        let fresh = s.new_observation(Some(Arc::new(cur_img.clone())), "", Point::new(10, 10), true, Duration::ZERO);
        let mut l = Layer { kind: LAYER_WINDOW.to_string(), rect: win_rect, ..Default::default() };
        ensure_layer_working_area(&fresh, &mut l);
        if content_only_change(&fresh, &empty, Rect::new(210, 190, 1390, 890)) {
            panic!("new window change was misclassified as content-only");
        }

        // Pixel-only fallback: static window evidence exists in both frames.
        let px_ref = layer_test_obs(ref_img, "", (10, 10));
        let px_cur = Arc::new(Observation::new(2, Some(Arc::new(cur_img)), Some(px_ref.clone())));
        px_ref.add(Evidence::new(C_WINDOW, "pixel.frame", 0.7, win_rect));
        px_cur.add(Evidence::new(C_WINDOW, "pixel.frame", 0.7, win_rect));
        if !content_only_change(&px_cur, &px_ref, Rect::new(210, 190, 1390, 890)) {
            panic!("pixel-only contentOnlyChange failed");
        }
    }

    /// Go `TestMenuProberOverWindowIsWindowMenuOverWorkingArea`.
    #[test]
    fn menu_prober_over_window_is_window_menu_over_working_area() {
        let s = layer_test_space();
        let win_rect = Rect::new(200, 100, 1200, 900);
        let draw = |with_menu: bool| -> Frame {
            let mut sc = SynthScreen::new(1920, 1080).with_panel().with_window(win_rect);
            // Give the body a color clearly different from the menu surface.
            fill(&mut sc.img, Rect::new(win_rect.x0 + 2, win_rect.y0 + 30, win_rect.x1 - 2, win_rect.y1 - 2), [182, 196, 214]);
            if with_menu {
                let m = Rect::new(260, 220, 560, 620);
                fill(&mut sc.img, m, [248, 248, 248]);
                for i in 0..8 {
                    let y = m.y0 + 32 + i * 40;
                    fill(&mut sc.img, Rect::new(m.x0 + 12, y, m.x0 + 26, y + 14), [40, 110, 190]);
                    fill(&mut sc.img, Rect::new(m.x0 + 40, y + 3, m.x0 + 180 + (i % 3) * 30, y + 13), [35, 35, 35]);
                }
            }
            sc.img
        };
        let wj = layer_test_x11(&[win(20, "File Manager", "thunar", "normal", 200, 100, 1000, 800, 1)]);
        let _ = s.new_observation(Some(Arc::new(draw(false))), &wj, Point::new(300, 150), true, Duration::ZERO);
        let cur = s.new_observation(Some(Arc::new(draw(true))), &wj, Point::new(300, 150), true, Duration::ZERO);
        let px = Pixels::new(cur.clone(), MenuProber.id());
        let scope = Scope { space: Some(s.clone()), concept_id: C_MENU.to_string(), ..Default::default() };
        let evs = MenuProber.probe(&Ctx::background(), &cur, &px, &scope).expect("probe");
        let found = evs
            .iter()
            .any(|e| e.concept_id == C_MENU && e.rect.iou(&Rect::new(260, 220, 560, 620)) >= 0.5);
        if !found {
            let rs: Vec<Rect> = evs.iter().map(|e| e.rect).collect();
            panic!("menuProber found no menu at the overlay; got {rs:?}");
        }
        for e in evs {
            cur.add(e);
        }
        let m = cur.layers();
        let menu = m.layer_at(Rect::new(260, 220, 560, 620), 0.5);
        let Some(menu) = menu else {
            panic!("layer model has no menu: {:?}", layer_summary(&m));
        };
        if menu.kind != LAYER_WINDOW_MENU || menu.role != "window-menu" || !menu.covers_working_area {
            panic!("menu layer = {menu:?}");
        }
        let win_layer = layer_by_window(&m, 20);
        if menu.parent_id != win_layer.id {
            panic!("menu parent = {:?}, want {:?}", menu.parent_id, win_layer.id);
        }
    }

    /// Go `TestLayerProberPublishesOcclusionEvidence`.
    #[test]
    fn layer_prober_publishes_occlusion_evidence() {
        let s = layer_test_space();
        let img = SynthScreen::new(1920, 1080).img;
        let wj = layer_test_x11(&[
            win(10, "Dialog", "app", "dialog", 300, 200, 600, 400, 1),
            win(11, "Cover", "app", "normal", 500, 100, 200, 600, 2),
        ]);
        let obs = s.new_observation(Some(Arc::new(img)), &wj, Point::new(10, 10), true, Duration::ZERO);
        let ctx = Ctx::background();
        s.ensure_evidence(&ctx, &obs, "ui.occluded", 0).expect("ensure ui.occluded");
        let occluded = obs.evidence("ui.occluded");
        if occluded.is_empty() {
            panic!("no ui.occluded evidence published");
        }
        let dialog_occ = occluded
            .iter()
            .find(|e| e.detail_i64("windowId") == 10)
            .unwrap_or_else(|| panic!("dialog occlusion evidence missing: {occluded:?}"));
        if !dialog_occ.detail_bool("split") {
            panic!("occluded dialog not marked split: {:?}", dialog_occ.details);
        }
        if dialog_occ.detail_i64("visibleFragments") != 2 {
            panic!("visibleFragments = {}, want 2", dialog_occ.detail_i64("visibleFragments"));
        }
        let layers = obs.evidence("ui.layer");
        if layers.len() < 2 {
            panic!("ui.layer evidence = {}", layers.len());
        }
        // The concept graph can evaluate the split fragments: two identified
        // visible-fragment instances at the two wings of the dialog.
        let frags = s.new_evaluator(&obs).evaluate(&ctx, "ui.visible-fragment", 8);
        let identified = frags
            .iter()
            .filter(|inst| inst.identified && (inst.rect.x1 <= 500 || inst.rect.x0 >= 700))
            .count();
        if identified < 2 {
            panic!("identified visible fragments = {identified}, want 2 ({frags:?})");
        }
    }

    /// Go `TestOccludedNotGoneHelper`.
    #[test]
    fn occluded_not_gone_helper() {
        let img = SynthScreen::new(1920, 1080).img;
        let before = layer_test_obs(
            img.clone(),
            &layer_test_x11(&[
                win(10, "Dialog", "app", "dialog", 300, 200, 600, 400, 1),
                win(11, "Cover", "app", "normal", 500, 100, 200, 600, 2),
            ]),
            (10, 10),
        );
        let after = layer_test_obs(img.clone(), &before.windows(), (10, 10));
        let mut r = Runner::new(RunnerDeps::default());
        r.x11_before = x11_windows_of(&before);
        let inst = Instance {
            concept_id: "desktop.dialog".to_string(),
            rect: Rect::new(300, 200, 900, 600),
            identified: true,
            ..Default::default()
        };
        if !r.occluded_not_gone(&after, &inst, "desktop.dialog") {
            panic!("dialog still listed in X11 but occludedNotGone=false");
        }
        // Once the WM no longer lists the dialog, it really is gone even if the
        // covering window still lies over its old rect.
        let gone_win = layer_test_x11(&[win(11, "Cover", "app", "normal", 500, 100, 200, 600, 2)]);
        let after_gone = layer_test_obs(img, &gone_win, (10, 10));
        if r.occluded_not_gone(&after_gone, &inst, "desktop.dialog") {
            panic!("closed dialog was treated as still present");
        }
    }

    /// Go `TestVisibleTargetPointRespectsLayers`.
    #[test]
    fn visible_target_point_respects_layers() {
        let img = SynthScreen::new(1920, 1080).img;
        let wj = layer_test_x11(&[
            win(10, "Dialog", "app", "dialog", 300, 200, 600, 400, 1),
            win(11, "Cover", "app", "normal", 500, 100, 200, 600, 2),
        ]);
        let obs = layer_test_obs(img.clone(), &wj, (10, 10));
        let r = Runner::new(RunnerDeps::default());
        let dialog = Arc::new(Instance {
            concept_id: "desktop.dialog".to_string(),
            concept_name: "dialog".to_string(),
            rect: Rect::new(300, 200, 900, 600),
            ..Default::default()
        });
        let (pt, note, ok) = r.visible_target_point(&obs, &dialog, None, Some(&dialog), dialog.rect, 600, 400);
        if !ok || !note.is_empty() {
            panic!("split dialog has no visible target: {note}");
        }
        let cover_rect = Rect::new(500, 100, 700, 700);
        if cover_rect.contains_point(pt.x, pt.y) || !dialog.rect.contains_point(pt.x, pt.y) {
            panic!("target point {pt:?} is under the cover");
        }
        let hidden = Rect::new(520, 300, 680, 500);
        let (pt, note, ok) = r.visible_target_point(&obs, &dialog, None, Some(&dialog), hidden, 600, 400);
        if ok || note.is_empty() {
            panic!("covered control was not refused: ok={ok} note={note:?} pt={pt:?}");
        }

        // A menu entry belongs to the menu (the menu is not an occluder of its
        // own entry), while an icon under a context menu has no visible part.
        let obs2 = layer_test_obs(
            SynthScreen::new(1920, 1080).img,
            &layer_test_x11(&[win(20, "App", "app", "normal", 200, 100, 1000, 800, 1)]),
            (300, 250),
        );
        obs2.add(Evidence::new(C_MENU, "pixel.menu", 0.9, Rect::new(260, 220, 560, 620)));
        let entry = Arc::new(Instance {
            concept_id: "desktop.menu-entry".to_string(),
            concept_name: "menu entry".to_string(),
            rect: Rect::new(290, 300, 520, 340),
            ..Default::default()
        });
        let (pt, note, ok) = r.visible_target_point(&obs2, &entry, None, Some(&entry), entry.rect, 405, 320);
        if !ok || !note.is_empty() || !entry.rect.contains_point(pt.x, pt.y) {
            panic!("menu entry should be clickable through its own menu: ok={ok} note={note:?} pt={pt:?}");
        }

        let obs3 = layer_test_obs(SynthScreen::new(1920, 1080).img, "", (200, 260));
        obs3.add(Evidence::new(C_ICON, "pixel.desktop-icon", 0.8, Rect::new(180, 240, 220, 300)));
        obs3.add(Evidence::new("desktop.context-menu", "pixel.menu", 0.9, Rect::new(150, 140, 450, 500)));
        let icon = Arc::new(Instance {
            concept_id: C_ICON.to_string(),
            concept_name: "icon".to_string(),
            rect: Rect::new(180, 240, 220, 300),
            ..Default::default()
        });
        let (_, note, ok) = r.visible_target_point(&obs3, &icon, None, Some(&icon), icon.rect, 200, 270);
        if ok || note.is_empty() {
            panic!("icon under context menu was not refused: ok={ok} note={note:?}");
        }
    }

    /// Go `TestContextMenuOverDesktopProbers`.
    #[test]
    fn context_menu_over_desktop_probers() {
        let s = layer_test_space();
        let icon = Rect::new(100, 100, 148, 148);
        let before = SynthScreen::new(1920, 1080).with_desktop_icon(icon).img;
        let mut after = SynthScreen::new(1920, 1080).with_desktop_icon(icon).img;
        // The context menu opens over the icon (covering its lower-right part).
        draw_menu(&mut after, Rect::new(110, 110, 380, 450));
        let ctx = Ctx::background();
        let ref_obs = s.new_observation(Some(Arc::new(before)), "", Point::new(150, 130), true, Duration::ZERO);
        let cur = s.new_observation(Some(Arc::new(after)), "", Point::new(150, 130), true, Duration::ZERO);
        for cid in [C_MENU, C_WINDOW, C_ICON] {
            s.ensure_evidence(&ctx, &cur, cid, 0).expect("ensure evidence");
        }
        let m = cur.refresh_layers(Some(&s));
        let menu = m.layers.iter().find(|l| {
            (l.kind == LAYER_CONTEXT_MENU || l.kind == LAYER_MENU) && l.rect.iou(&Rect::new(110, 110, 380, 450)) >= 0.5
        });
        let Some(menu) = menu else {
            panic!("no context menu layer; layers={:?}", layer_summary(&m));
        };
        if menu.kind != LAYER_CONTEXT_MENU || menu.role != "context-menu" {
            panic!("menu classified as {}/{} , want context-menu", menu.kind, menu.role);
        }
        // A menu over the desktop must not produce a phantom window layer of its
        // own size.
        for w in m.layers_of_kind(LAYER_WINDOW) {
            if w.rect.iou(&menu.rect) >= 0.45 {
                panic!("context menu produced a phantom window layer: {w:?}");
            }
        }
        let parent_ok = !menu.parent_id.is_empty()
            && m.find(&menu.parent_id).map(|p| p.kind == LAYER_DESKTOP).unwrap_or(false);
        if !parent_ok {
            panic!("context menu parent = {:?}, want desktop", menu.parent_id);
        }
        let _ = ref_obs;
    }

    /// Go `TestLayerSeedConcepts`.
    #[test]
    fn layer_seed_concepts() {
        let g = seed_graph();
        for id in [
            "ui.layer",
            "ui.occluded",
            "ui.fully-occluded",
            "ui.visible-fragment",
            "ui.overlay",
            "ui.window-menu",
            "ui.tab-content",
        ] {
            let Some(c) = g.get(id) else {
                panic!("layer concept {id:?} missing");
            };
            if !c.probers.iter().any(|p| p == "pixel.layers") {
                panic!("{id} has probers {:?}, want pixel.layers", c.probers);
            }
        }
        if !g.is_a("ui.window-menu", C_MENU)
            || !g.is_a("ui.overlay", "ui.layer")
            || !g.is_a("ui.fully-occluded", "ui.occluded")
        {
            panic!("layer is-a relations wrong");
        }
        if !g.is_a("ui.tab-content", "desktop.window-content") {
            panic!("tab content should be a kind of window content");
        }
        let c = g.get("desktop.window-content").expect("desktop.window-content");
        if !c.probers.iter().any(|p| p == "pixel.layers") {
            panic!("desktop.window-content must run pixel.layers for tab switches: {:?}", c.probers);
        }
    }

    /// Go `TestPixelWindowOnX11MenuFoldsIntoTheMenuLayer` (r3n_fixes_test.go):
    /// an X11 popup menu swallows the pixel window layer that the cover
    /// prober proposed at the same place, and the open menu is found on
    /// screen.
    #[test]
    fn pixel_window_on_x11_menu_folds_into_the_menu_layer() {
        let img = SynthScreen::new(1920, 1080).with_panel().img;
        let wj = layer_test_x11(&[X11Window {
            id: 42,
            class: "Xfce4-panel".to_string(),
            instance: "xfce4-panel".to_string(),
            type_: "popup_menu".to_string(),
            x: -6,
            y: 22,
            width: 185,
            height: 274,
            stack_rank: 3,
            override_redirect: true,
            desktop: 0,
            ..Default::default()
        }]);
        let obs = layer_test_obs(img, &wj, (5, 5));
        obs.add(Evidence::new(C_WINDOW, "pixel.cover", 0.88, Rect::new(0, 27, 176, 289)));
        let m = obs.layers();
        let menu = layer_by_window(&m, 42);
        if menu.kind != LAYER_CONTEXT_MENU {
            panic!("the x11 popup is a {} layer, want a context menu", menu.kind);
        }
        for l in &m.layers {
            if l.kind == LAYER_WINDOW && l.rect.iou(&Rect::new(0, 27, 176, 289)) >= 0.5 {
                panic!("a pixel window layer was left over the menu: {:?}", layer_summary(&m));
            }
        }
        if menu_rects_of(&obs).is_empty() {
            panic!("the open menu is not found on screen: {:?}", layer_summary(&m));
        }
    }

    /// Go `TestStackedWindowEvidenceBelongsToTheTopWindow` (wide_page_test.go):
    /// evidence read from a stacked window belongs to the window on top — a
    /// page button of a maximised browser over the terminals it covers is the
    /// browser's, and nothing covers it.
    #[test]
    fn stacked_window_evidence_belongs_to_the_top_window() {
        let s = layer_test_space();
        let img = SynthScreen::new(1920, 1080).with_panel().img;
        let bottom = X11Window {
            id: 10,
            title: "Terminal - root@x: /app".to_string(),
            class: "Xfce4-terminal".to_string(),
            instance: "xfce4-terminal".to_string(),
            type_: "normal".to_string(),
            active: false,
            x: 0,
            y: 27,
            width: 1920,
            height: 1053,
            stack_rank: 1,
            ..Default::default()
        };
        let top = X11Window {
            id: 11,
            title: "The FreeBSD Project - Chromium".to_string(),
            class: "Chromium-browser".to_string(),
            instance: "chromium".to_string(),
            type_: "normal".to_string(),
            active: true,
            x: 0,
            y: 27,
            width: 1920,
            height: 1053,
            stack_rank: 2,
            ..Default::default()
        };
        let obs = s.new_observation(Some(Arc::new(img)), &layer_test_x11(&[bottom, top]), Point::new(0, 0), true, Duration::ZERO);
        let mut e = Evidence::new("web.page.button", "pixel.page-text", 0.84, Rect::new(863, 546, 926, 572));
        e.set_detail("text", json!("amd64"));
        obs.add(e);
        let lm = obs.refresh_layers(Some(&s));
        let top_layer = layer_by_window(&lm, 11);
        // Evidence is immutable in Rust: annotation clone-replaces it in the
        // observation, so read the annotated copy back (Go keeps the pointer).
        let btn = obs.evidence("web.page.button").into_iter().next().expect("page button evidence");
        let lid = btn.detail_string("layerId");
        if lid != top_layer.id {
            panic!(
                "the page button was annotated with layer {lid:?}, want the top window {:?} (layers {:?})",
                top_layer.id,
                layer_summary(&lm)
            );
        }
        let inst = Instance {
            concept_id: "web.page.button".to_string(),
            rect: btn.rect,
            anchor: Some(btn.clone()),
            ..Default::default()
        };
        let owner = lm.owner_of_instance(&inst);
        match owner {
            Some(o) if o.id == top_layer.id => {}
            other => panic!("owner of the page button = {other:?}, want {}", top_layer.id),
        }
        let owner = lm.owner_of_instance(&inst).expect("owner");
        if !lm.occluders(btn.rect, Some(owner)).is_empty() {
            panic!("the page button of the top window is covered by {} layer(s)", lm.occluders(btn.rect, Some(owner)).len());
        }
        if lm.click_point_for(btn.rect, Some(owner), Some(Point::new(894, 559))).is_none() {
            panic!("no click point on the page button of the top window");
        }
    }

    /// Go `TestHostWindowsJSONStickyPopupAndPanel` (kde_panel_test.go): the
    /// host session's window list (position/size, windowType, desktop
    /// 0xFFFFFFFF for sticky windows, no stackRank) is read the same way —
    /// the KDE launcher popup is a menu surface and the panel dock is a panel
    /// layer even though both are on "all desktops".
    #[test]
    fn host_windows_json_sticky_popup_and_panel() {
        let img = SynthScreen::new(1920, 1080).img;
        let wj = r#"{
  "workArea": {"x": 0, "y": 0, "width": 1920, "height": 1040},
  "windows": [
    {"id": 10, "title": "Desktop @ QRect(0,0 1920x1080) ", "class": "plasmashell", "name": "plasmashell",
     "position": {"x": 0, "y": 0}, "size": {"width": 1920, "height": 1080}, "visible": true,
     "desktop": 4294967295, "state": ["_NET_WM_STATE_BELOW"], "windowType": "_NET_WM_WINDOW_TYPE_DESKTOP"},
    {"id": 11, "title": "plasmashell", "class": "plasmashell", "name": "plasmashell",
     "position": {"x": 0, "y": 1024}, "size": {"width": 1920, "height": 56}, "visible": true,
     "desktop": 4294967295, "state": ["_NET_WM_STATE_ABOVE"], "windowType": "_NET_WM_WINDOW_TYPE_DOCK"},
    {"id": 12, "title": "plasmashell", "class": "plasmashell", "name": "plasmashell",
     "position": {"x": 8, "y": 523}, "size": {"width": 649, "height": 501}, "visible": true,
     "desktop": 4294967295, "state": ["_NET_WM_STATE_ABOVE", "_NET_WM_STATE_FOCUSED"],
     "windowType": "_KDE_NET_WM_WINDOW_TYPE_APPLET_POPUP"},
    {"id": 13, "title": "Terminal - root@kde: ~", "class": "konsole", "name": "konsole",
     "position": {"x": 0, "y": 0}, "size": {"width": 1920, "height": 1040}, "visible": true,
     "desktop": 0, "state": ["_NET_WM_STATE_MAXIMIZED_VERT"], "windowType": "_NET_WM_WINDOW_TYPE_NORMAL"}
  ]
}"#;
        let obs = layer_test_obs(img, wj, (960, 540));
        let lm = obs.layers();
        let menu = lm
            .find_window(12)
            .unwrap_or_else(|| panic!("launcher popup missing from the layer model: {:?}", layer_summary(&lm)));
        assert!(
            menu.kind == LAYER_MENU || menu.kind == LAYER_CONTEXT_MENU || menu.kind == LAYER_POPUP,
            "launcher popup layer kind = {}, want a menu layer",
            menu.kind
        );
        let panel = lm
            .find_window(11)
            .unwrap_or_else(|| panic!("panel dock missing from the layer model: {:?}", layer_summary(&lm)));
        assert!(
            panel.kind == LAYER_PANEL && panel.rect.y0 == 1040,
            "panel layer = {} {:?}, want a panel cut to the work area edge (1040..1080)",
            panel.kind,
            panel.rect
        );
        let win = lm.find_window(13);
        assert!(
            win.is_some_and(|w| w.kind == LAYER_WINDOW),
            "terminal window missing: {:?}",
            layer_summary(&lm)
        );
        let win = lm.find_window(13).expect("window 13");
        assert!(
            win.z < panel.z,
            "the vertically-maximized window z={} is above the panel z={}",
            win.z,
            panel.z
        );
        let found = menu_rects_of(&obs)
            .iter()
            .any(|r| r.iou(&Rect::new(8, 523, 657, 1024)) >= 0.8);
        assert!(found, "menu_rects_of = {:?}, want the launcher popup rect", menu_rects_of(&obs));
    }
}

// ---- The layer model on the Go package's real screenshots -------------------

/// Go: `layers_real_test.go` — the real screenshots are pixel-only (no X11
/// window list): the layer model must still find the window/panel layers and a
/// sensible working area. The screenshots come from the Go package's
/// `testdata` (a case is skipped when its file is not on this machine, as Go
/// skips when the file is missing).
#[cfg(test)]
mod real_screenshot_tests {
    use super::*;
    use crate::test_support::{load_go_testdata, new_test_space};
    use std::time::Duration;

    /// The layers of a model, one line each (Go `layers_test.go` `layerSummary`).
    fn layer_summary(m: &LayerModel) -> Vec<String> {
        m.layers
            .iter()
            .map(|l| format!("{}({},z={}) {:?}", l.id, l.kind, l.z, l.rect))
            .collect()
    }

    fn ensure_all(s: &Space, obs: &Arc<Observation>, cids: &[&str]) {
        let ctx = Ctx::background();
        for cid in cids {
            if let Err(e) = s.ensure_evidence(&ctx, obs, cid, 0) {
                panic!("{cid}: {e}");
            }
        }
    }

    /// The "galculator_window" case: the window layer sits where the window
    /// is and has a working area below its header.
    fn galculator_window_case() {
        let Some(img) = load_go_testdata("galculator.png") else {
            eprintln!("skipping the galculator_window case: the Go testdata galculator.png is not on this machine");
            return;
        };
        let s = new_test_space();
        let obs = s.new_observation(Some(Arc::new(img)), "", Point::default(), false, Duration::ZERO);
        ensure_all(&s, &obs, &[C_WINDOW, "desktop.window-header", C_PANEL, C_ICON]);
        let m = obs.refresh_layers(Some(&s));
        // the smallest window layer that is big enough to be the window
        let mut best: Option<&Layer> = None;
        for l in m.layers_of_kind(LAYER_WINDOW) {
            if l.rect.area() > 50000 && best.map(|b| l.rect.area() < b.rect.area()).unwrap_or(true) {
                best = Some(l);
            }
        }
        let Some(best) = best else {
            panic!("no window layer found: {:?}", layer_summary(&m));
        };
        let want = Rect::new(789, 365, 1130, 755);
        if best.rect.iou(&want) < 0.6 {
            panic!(
                "window rect = {:?}, want near {:?} (layers: {:?})",
                best.rect,
                want,
                layer_summary(&m)
            );
        }
        assert!(
            !best.working_area.is_empty() && best.working_area.y0 > best.rect.y0 + 20,
            "working area = {:?} (window {:?})",
            best.working_area,
            best.rect
        );
        eprintln!(
            "window {:?} working area {:?} chrome {}",
            best.rect, best.working_area, best.chrome_height
        );
    }

    /// The "xfce_desktop_panels_icons" case: a panel layer and an icon layer
    /// are found on the desktop screenshot.
    fn xfce_desktop_panels_icons_case() {
        let Some(img) = load_go_testdata("samples/xfce-applications.png") else {
            eprintln!("skipping the xfce_desktop_panels_icons case: the Go testdata samples/xfce-applications.png is not on this machine");
            return;
        };
        let s = new_test_space();
        let obs = s.new_observation(Some(Arc::new(img)), "", Point::default(), false, Duration::ZERO);
        ensure_all(&s, &obs, &[C_PANEL, C_ICON, C_MENU, C_WINDOW]);
        let m = obs.refresh_layers(Some(&s));
        let panels = m.layers_of_kind(LAYER_PANEL);
        assert!(!panels.is_empty(), "no panel layer: {:?}", layer_summary(&m));
        let icons = m.layers_of_kind(LAYER_ICON);
        assert!(!icons.is_empty(), "no icon layer: {:?}", layer_summary(&m));
        eprintln!("panels={} icons={} layers={:?}", panels.len(), icons.len(), layer_summary(&m));
    }

    /// Go: `TestRealScreenshotLayerModel` (its two subtests in order).
    #[test]
    fn real_screenshot_layer_model() {
        galculator_window_case();
        xfce_desktop_panels_icons_case();
    }
}
