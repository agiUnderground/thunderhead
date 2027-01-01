//! Port of `backend/internal/execution-engine/concept-space/v1/windowgeom.go`.
//!
//! Window geometry through the window manager. Where a window goes (centered,
//! a corner/edge of the work area, a half of the screen, a size, one-axis
//! maximized) is read from the request against the window's real frame — what
//! the window manager lists, or the whole window the recognized fragment lies
//! in — and kept whole inside the work area (the screen minus
//! panels/taskbars). The window manager applies it (wmctrl, the same operation
//! as dragging its frame, done exactly), and the resulting frame is read back
//! and verified. The pointer drag stays the way for everything the window
//! manager does not list (a desktop icon, a bare X server).

use crate::*;
use chrono::Utc;
use regex::Regex;
use serde_json::Value;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

/// How far a window's frame may sit from the place it was asked to be and still
/// be there: the window manager's frame, its decorations and its own
/// constraints move the frame a few pixels.
const GEOM_TOLERANCE: i32 = 24;

/// The errors of placing a window (Go's `errNoTarget` and `errGeometryFailed`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GeometryError {
    /// No geometry target: there is no window/frame to place.
    NoTarget,
    /// The window manager did not apply the geometry.
    Failed(String),
}

impl fmt::Display for GeometryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GeometryError::NoTarget => write!(f, "no geometry target"),
            GeometryError::Failed(d) if d.is_empty() => {
                write!(f, "the window manager did not apply the geometry")
            }
            GeometryError::Failed(d) => write!(f, "the window manager did not apply the geometry: {d}"),
        }
    }
}

impl std::error::Error for GeometryError {}

/// Reports whether an error is (or wraps) Go's `errNoTarget`.
pub fn is_no_target(e: &anyhow::Error) -> bool {
    matches!(e.downcast_ref::<GeometryError>(), Some(GeometryError::NoTarget))
}

/// Reports whether an error is (or wraps) Go's `errGeometryFailed`.
pub fn is_geometry_failed(e: &anyhow::Error) -> bool {
    matches!(e.downcast_ref::<GeometryError>(), Some(GeometryError::Failed(_)))
}

fn geometry_failed(detail: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(GeometryError::Failed(detail.into()))
}

fn no_target() -> anyhow::Error {
    anyhow::Error::new(GeometryError::NoTarget)
}

/// The outcome of placing a window through the window manager.
#[allow(non_camel_case_types)]
#[derive(Clone, Debug, Default)]
pub(crate) struct windowGeom {
    pub(crate) id: u32,
    pub(crate) before: Rect,
    pub(crate) wanted: Rect,
    pub(crate) actual: Rect,
    /// The window manager's minimum size kept it larger than asked.
    pub(crate) clamped: bool,
    /// What to say honestly about it.
    pub(crate) note: String,
}

/// Returns the part of the screen a person keeps a whole window in: the screen
/// minus the panels/docks at its edges. Panels are taken from the pixels
/// (`desktop.panel`) and from the window manager's list (dock/panel windows),
/// so the taskbar is accounted for either way.
///
/// Go: `desktopWorkArea`.
pub fn desktop_work_area(obs: &Observation) -> Rect {
    if obs.w <= 0 || obs.h <= 0 {
        return Rect::default();
    }
    // The window manager's own work area (_NET_WORKAREA) is authoritative: it
    // already has the panels/struts excluded, the same area the window manager
    // keeps windows inside.
    if let Some(wa) = x11_work_area(obs) {
        return wa;
    }
    let mut area = Rect::new(0, 0, obs.w, obs.h);
    // Panels/docks from the window manager's own list first: they are exact.
    let mut dock_edge: HashSet<&'static str> = HashSet::new();
    for w in x11_windows_of(obs) {
        if w.minimized || w.override_redirect {
            continue;
        }
        let t = w.type_.to_lowercase();
        if w.app()
            || !(t == "dock" || t == "panel" || t.contains("dock") || t.contains("panel"))
        {
            continue;
        }
        let r = w.rect().clamp(obs.w, obs.h);
        if r.is_empty() || (r.h() > obs.h / 3 && r.w() > obs.w / 3) {
            continue;
        }
        if r.y0 <= 8 && r.h() <= obs.h / 3 {
            if r.y1 > area.y0 {
                area.y0 = r.y1;
            }
            dock_edge.insert("top");
        } else if r.y1 >= obs.h - 8 && r.h() <= obs.h / 3 {
            if r.y0 < area.y1 {
                area.y1 = r.y0;
            }
            dock_edge.insert("bottom");
        } else if r.x0 <= 8 && r.w() <= obs.w / 3 {
            if r.x1 > area.x0 {
                area.x0 = r.x1;
            }
            dock_edge.insert("left");
        } else if r.x1 >= obs.w - 8 && r.w() <= obs.w / 3 {
            if r.x0 < area.x1 {
                area.x1 = r.x0;
            }
            dock_edge.insert("right");
        }
    }
    // Pixel panels for the edges the window manager did not name (a panel it
    // does not list). The pixel segments of one panel are of the panel's own
    // height; a segment that swallowed the title bar of a maximized window
    // below it is an outlier, so the median band is taken.
    let mut bands: HashMap<&'static str, Vec<i32>> = HashMap::new();
    for e in obs.evidence("desktop.panel") {
        let r = e.rect.clamp(obs.w, obs.h);
        if r.is_empty() {
            continue;
        }
        if r.y0 <= 8 && r.h() <= obs.h / 3 {
            bands.entry("top").or_default().push(r.y1);
        } else if r.y1 >= obs.h - 8 && r.h() <= obs.h / 3 {
            bands.entry("bottom").or_default().push(r.y0);
        } else if r.x0 <= 8 && r.w() <= obs.w / 3 {
            bands.entry("left").or_default().push(r.x1);
        } else if r.x1 >= obs.w - 8 && r.w() <= obs.w / 3 {
            bands.entry("right").or_default().push(r.x0);
        }
    }
    for (edge, vals) in bands {
        if dock_edge.contains(edge) || vals.is_empty() {
            continue;
        }
        let mut vals = vals;
        vals.sort_unstable();
        let band = vals[vals.len() / 2];
        match edge {
            "top" => {
                if band > area.y0 {
                    area.y0 = band;
                }
            }
            "bottom" => {
                if band < area.y1 {
                    area.y1 = band;
                }
            }
            "left" => {
                if band > area.x0 {
                    area.x0 = band;
                }
            }
            "right" => {
                if band < area.x1 {
                    area.x1 = band;
                }
            }
            _ => {}
        }
    }
    if area.w() <= 40 || area.h() <= 40 {
        return Rect::new(0, 0, obs.w, obs.h);
    }
    area
}

#[derive(Deserialize, Default)]
struct RawWorkAreaSnap {
    #[serde(rename = "workArea", default)]
    work_area: Option<RawWorkArea>,
}

#[derive(Deserialize, Default)]
struct RawWorkArea {
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
    #[serde(default)]
    width: i32,
    #[serde(default)]
    height: i32,
}

/// The window manager's own work area, published with the window list
/// (`_NET_WORKAREA`): the desktop with its panels/struts excluded.
///
/// Go: `x11WorkArea` (returns `(Rect, bool)`).
pub fn x11_work_area(obs: &Observation) -> Option<Rect> {
    let windows = obs.windows();
    if windows.is_empty() {
        return None;
    }
    let Ok(snap) = serde_json::from_str::<RawWorkAreaSnap>(&windows) else {
        return None;
    };
    let wa = snap.work_area?;
    if wa.width <= 0 || wa.height <= 0 {
        return None;
    }
    let mut r = Rect::new(wa.x, wa.y, wa.x + wa.width, wa.y + wa.height);
    if obs.w > 0 && obs.h > 0 {
        r = r.clamp(obs.w, obs.h);
        if r.is_empty() {
            return None;
        }
    }
    Some(r)
}

/// Keeps a rectangle whole inside `work`: its top-left moves into
/// `[work.X0, work.X1-W] x [work.Y0, work.Y1-H]`; a rectangle bigger than the
/// work area keeps its top-left at the work area's origin (and, with
/// `fix_size`, is shrunk to it).
///
/// Go: `clampInto`.
pub fn clamp_into(mut r: Rect, work: Rect, fix_size: bool) -> Rect {
    if fix_size {
        if r.w() > work.w() {
            r.x1 = r.x0 + work.w();
        }
        if r.h() > work.h() {
            r.y1 = r.y0 + work.h();
        }
    }
    let mut max_x = work.x1 - r.w();
    if max_x < work.x0 {
        max_x = work.x0;
    }
    let mut max_y = work.y1 - r.h();
    if max_y < work.y0 {
        max_y = work.y0;
    }
    let mut x = r.x0;
    let mut y = r.y0;
    if x < work.x0 {
        x = work.x0;
    }
    if x > max_x {
        x = max_x;
    }
    if y < work.y0 {
        y = work.y0;
    }
    if y > max_y {
        y = max_y;
    }
    Rect::new(x, y, x + r.w(), y + r.h())
}

/// Picks the half of the work area a window is mostly on: the larger of its
/// overlaps with the left and right halves (a window centred with equal overlap
/// takes the side its centre lies on, left by default).
///
/// Go: `halfSideFor`.
pub fn half_side_for(w: Rect, work: Rect) -> String {
    let mid = work.x0 + work.w() / 2;
    let left = w.x1.min(mid) - w.x0.max(work.x0);
    let right = w.x1.min(work.x1) - w.x0.max(mid);
    if left > right {
        return "left".to_string();
    }
    if right > left {
        return "right".to_string();
    }
    let (cx, _) = w.center();
    if cx < mid {
        return "left".to_string();
    }
    "right".to_string()
}

/// The half of the work area a window is tiled to.
///
/// Go: `tileRect`.
pub fn tile_rect(work: Rect, side: &str) -> Rect {
    let mid_x = work.x0 + work.w() / 2;
    let mid_y = work.y0 + work.h() / 2;
    match side {
        "right" => Rect::new(mid_x, work.y0, work.x1, work.y1),
        "top" => Rect::new(work.x0, work.y0, work.x1, mid_y),
        "bottom" => Rect::new(work.x0, mid_y, work.x1, work.y1),
        _ => Rect::new(work.x0, work.y0, mid_x, work.y1), // left
    }
}

/// Merges the way's parameters with the request's: the request names the
/// destination/size, the way only what it does to reach it.
///
/// Go: `geometryParams`.
pub fn geometry_params(res: Option<&Resolution>, plan: &Plan) -> HashMap<String, Value> {
    let mut m: HashMap<String, Value> = HashMap::new();
    for (k, v) in &plan.params {
        match k.as_str() {
            "target" | "scope" | "requires" | "grab" | "note" | "thenClick" | "thenType" | "text" | "enter"
            | "cmd" | "host" | "command" | "verify" | "keys" => continue,
            _ => {
                m.insert(k.clone(), v.clone());
            }
        }
    }
    if let Some(res) = res {
        for k in [
            "corner", "toX", "toY", "dx", "dy", "fx", "fy", "toFx", "toFy", "width", "height", "direction",
            "axis", "side", "fraction", "left", "right", "next-to", "with",
        ] {
            if let Some(v) = res.params.get(k) {
                if v.is_null() {
                    continue;
                }
                if let Some(s) = v.as_str() {
                    if s.is_empty() {
                        continue;
                    }
                }
                m.insert(k.to_string(), v.clone());
            }
        }
    }
    m
}

pub(crate) fn f_param(params: &HashMap<String, Value>, key: &str) -> Option<f64> {
    match params.get(key) {
        Some(Value::Number(n)) => n.as_f64(),
        _ => None,
    }
}

pub(crate) fn s_param(params: &HashMap<String, Value>, key: &str) -> String {
    match params.get(key) {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

/// Computes where a window's frame should end up for a request: centered, a
/// corner/edge of the work area, a point, a size, one half of the work area, or
/// maximized along one axis — always kept whole inside the work area (unless
/// the request explicitly asks for it off screen).
///
/// Go: `placeTarget`.
pub fn place_target(res: &Resolution, plan: &Plan, cur: Rect, work: Rect) -> anyhow::Result<Rect> {
    if cur.is_empty() || work.is_empty() {
        return Err(no_target());
    }
    let params = geometry_params(Some(res), plan);
    // A one-axis maximize: the work area's height (or width) is taken, the
    // other axis stays as it was.
    if res.action_id == "act.maximize" {
        let ax = s_param(&params, "axis");
        if !ax.is_empty() {
            match ax.as_str() {
                "vertical" => {
                    return Ok(clamp_into(Rect::new(cur.x0, work.y0, cur.x1, work.y1), work, true));
                }
                "horizontal" => {
                    return Ok(clamp_into(Rect::new(work.x0, cur.y0, work.x1, cur.y1), work, true));
                }
                _ => {}
            }
        }
    }
    // Resizing: a size (width/height, or the two numbers written), a
    // difference (dx/dy), or a fraction.
    if res.action_id == "act.resize" || s_param(&params, "grab") == "bottom-right" {
        let (mut w, mut h) = (cur.w(), cur.h());
        let mut want_w = int_param(&params, "width");
        let mut want_h = int_param(&params, "height");
        if want_w <= 0 {
            want_w = int_param(&params, "toX");
        }
        if want_h <= 0 {
            want_h = int_param(&params, "toY");
        }
        let mut dx = int_param(&params, "dx");
        let mut dy = int_param(&params, "dy");
        if let Some(f) = f_param(&params, "fx") {
            if f != 0.0 {
                dx = (f * cur.w() as f64) as i32;
            }
        }
        if let Some(f) = f_param(&params, "fy") {
            if f != 0.0 {
                dy = (f * cur.h() as f64) as i32;
            }
        }
        if let Some(f) = f_param(&params, "toFx") {
            if f != 0.0 && want_w <= 0 && dx == 0 {
                dx = (f * cur.w() as f64) as i32;
            }
        }
        if let Some(f) = f_param(&params, "toFy") {
            if f != 0.0 && want_h <= 0 && dy == 0 {
                dy = (f * cur.h() as f64) as i32;
            }
        }
        if want_w <= 0 && want_h <= 0 && dx == 0 && dy == 0 {
            if s_param(&params, "direction") == "smaller" {
                dx = -120;
                dy = -90;
            } else {
                dx = 160;
                dy = 120; // a plain "resize" grows a little
            }
        }
        if want_w > 0 {
            w = want_w;
        } else if dx != 0 {
            w = cur.w() + dx;
        }
        if want_h > 0 {
            h = want_h;
        } else if dy != 0 {
            h = cur.h() + dy;
        }
        if w < 1 {
            w = 1;
        }
        if h < 1 {
            h = 1;
        }
        if !explicitly_offscreen(res) {
            if w > work.w() {
                w = work.w();
            }
            if h > work.h() {
                h = work.h();
            }
        }
        let mut out = Rect::new(cur.x0, cur.y0, cur.x0 + w, cur.y0 + h);
        if !explicitly_offscreen(res) {
            // Growing a window at the right (or bottom) edge of the work area
            // shifts it in so the new frame stays whole on screen: a calculator
            // at the top right corner made wider must not run off the screen.
            out = clamp_into(out, work, false);
        }
        return Ok(out);
    }
    // A half of the work area: tiling one window to a side.
    if res.action_id == "act.tile" {
        let mut side = s_param(&params, "side");
        if side.is_empty() {
            side = s_param(&params, "corner");
        }
        return Ok(tile_rect(work, &side));
    }
    // Moving: where the frame's top-left corner goes.
    let (mut x, mut y) = (cur.x0, cur.y0);
    let mut corner = s_param(&params, "corner");
    if res.action_id == "act.center" && corner.is_empty() {
        corner = "center".to_string();
    }
    const M: i32 = 16;
    match corner.as_str() {
        "top-left" => {
            x = work.x0 + M;
            y = work.y0 + M;
        }
        "top-right" => {
            x = work.x1 - cur.w() - M;
            y = work.y0 + M;
        }
        "bottom-left" => {
            x = work.x0 + M;
            y = work.y1 - cur.h() - M;
        }
        "bottom-right" => {
            x = work.x1 - cur.w() - M;
            y = work.y1 - cur.h() - M;
        }
        "center" | "middle" => {
            x = work.x0 + (work.w() - cur.w()) / 2;
            y = work.y0 + (work.h() - cur.h()) / 2;
        }
        "top-center" => {
            x = work.x0 + (work.w() - cur.w()) / 2;
            y = work.y0 + M;
        }
        "bottom-center" => {
            x = work.x0 + (work.w() - cur.w()) / 2;
            y = work.y1 - cur.h() - M;
        }
        "left-center" => {
            x = work.x0 + M;
            y = work.y0 + (work.h() - cur.h()) / 2;
        }
        "right-center" => {
            x = work.x1 - cur.w() - M;
            y = work.y0 + (work.h() - cur.h()) / 2;
        }
        _ => {}
    }
    let (tx, ty) = (int_param(&params, "toX"), int_param(&params, "toY"));
    if tx != 0 && ty != 0 {
        x = tx;
        y = ty;
    }
    let (dx, dy) = (int_param(&params, "dx"), int_param(&params, "dy"));
    if dx != 0 || dy != 0 {
        x = cur.x0 + dx;
        y = cur.y0 + dy;
    }
    if let Some(f) = f_param(&params, "fx") {
        if f != 0.0 {
            x = cur.x0 + (f * work.w() as f64) as i32;
        }
    }
    if let Some(f) = f_param(&params, "fy") {
        if f != 0.0 {
            y = cur.y0 + (f * work.h() as f64) as i32;
        }
    }
    if let Some(f) = f_param(&params, "toFx") {
        if f != 0.0 {
            if f < 0.0 {
                x = work.x0 + (-f * work.w() as f64) as i32;
            } else {
                x = work.x0 + ((1.0 - f) * work.w() as f64) as i32 - cur.w();
            }
        }
    }
    if let Some(f) = f_param(&params, "toFy") {
        if f != 0.0 {
            if f < 0.0 {
                y = work.y0 + (-f * work.h() as f64) as i32;
            } else {
                y = work.y0 + ((1.0 - f) * work.h() as f64) as i32 - cur.h();
            }
        }
    }
    let mut out = Rect::new(x, y, x + cur.w(), y + cur.h());
    if !explicitly_offscreen(res) {
        out = clamp_into(out, work, false);
    }
    if abs64(out.x0 - cur.x0) <= 4
        && abs64(out.y0 - cur.y0) <= 4
        && abs64(out.w() - cur.w()) <= 4
        && abs64(out.h() - cur.h()) <= 4
    {
        return Err(anyhow::Error::new(AlreadyThere));
    }
    Ok(out)
}

/// Matches a placement condition: the place a window goes to must be a
/// free/empty part of the screen ("where there is space", "where it's empty",
/// "where entropy is low", "on a free spot").
///
/// Go: `freePlaceRe`.
pub static FREE_PLACE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:where\s+(?:there\s+is\s+|there's\s+|there\s+is\s+|it\s+is\s+|it's\s+|the\s+screen\s+is\s+)?(?:free\s+space|space|room|empty|clear|quiet|low\s+entropy|entropy\s+is\s+low)|(?:in|into|on|at|to)\s+(?:a\s+|the\s+)?(?:free|empty|quiet|clear|unoccupied|blank|open)\s+(?:space|spot|area|region|part|place)|empty\s+(?:space|spot|area|region|place))\b").expect("free place regex")
});

/// Reports whether the request says the place must be free or quiet ("where
/// there is space", "where entropy is low").
///
/// Go: `freePlaceRequested`.
pub fn free_place_requested(text: &str) -> bool {
    FREE_PLACE_RE.is_match(text)
}

/// Reports whether a clause only states where a window is to be placed ("where
/// there is space", "where it's empty", "where entropy is low"): a condition on
/// the placement before it, not a task of its own.
///
/// Go: `freePlaceClause`.
pub fn free_place_clause(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    let t = t.trim_matches(|c: char| " .!?,".contains(c)).to_string();
    if t.is_empty() || t.split_whitespace().count() > 10 || !FREE_PLACE_RE.is_match(&t) {
        return false;
    }
    // The condition must be the whole clause ("where there is space"), not part
    // of a task of its own ("move the calculator to where there is space" is a
    // move, not a bare condition).
    let rest = FREE_PLACE_RE.replace_all(&t, "").trim().to_string();
    let rest = rest.trim_matches(|c: char| " .!?,".contains(c));
    for w in rest.split_whitespace() {
        match w {
            "on" | "in" | "at" | "to" | "the" | "a" | "an" | "side" | "of" | "screen" | "desktop" | "it"
            | "is" | "be" | "placed" | "put" | "there" => {}
            _ => return false,
        }
    }
    true
}

/// `placeTarget` with the placement's condition: when the request says the
/// place must be free ("where there is space", "where it's empty", "where
/// entropy is low"), the window is slid within the named side to the part of it
/// that no other window covers and where the screen is the quietest (the lowest
/// visual entropy — the bare desktop, not another window's keys and text). When
/// the named side is wholly taken, the freest spot of the whole work area is
/// used.
///
/// Go: `placeTargetFree`.
pub fn place_target_free(
    res: &Resolution,
    plan: &Plan,
    cur: Rect,
    work: Rect,
    obs: &Observation,
    self_id: u32,
) -> anyhow::Result<Rect> {
    let out = place_target(res, plan, cur, work)?;
    if res.params.get("free").and_then(|v| v.as_bool()) != Some(true) {
        return Ok(out);
    }
    let mut region = free_place_region(res, work);
    if region.is_empty() || region.w() < out.w() || region.h() < out.h() {
        region = work;
    }
    if region.is_empty() || region.w() < out.w() || region.h() < out.h() {
        return Ok(out);
    }
    if let (spot, 0.0) = quiet_free_spot(obs, region, out.w(), out.h(), self_id, out) {
        return Ok(spot);
    }
    if let (cand, 0.0) = quiet_free_spot(obs, work, out.w(), out.h(), self_id, out) {
        return Ok(cand);
    }
    // Nothing on the screen is free: the quietest spot of the named side, which
    // overlaps the other window the least.
    let (spot, _) = quiet_free_spot(obs, region, out.w(), out.h(), self_id, out);
    Ok(spot)
}

/// The part of the work area the request names as the place's side ("right" →
/// the right half of the work area); the whole work area when no side is named.
///
/// Go: `freePlaceRegion`.
pub fn free_place_region(res: &Resolution, work: Rect) -> Rect {
    if work.is_empty() {
        return work;
    }
    let mut side = String::new();
    for k in ["corner", "side", "where"] {
        if let Some(Value::String(v)) = res.params.get(k) {
            if !v.is_empty() {
                side = side + " " + &v.to_lowercase();
            }
        }
    }
    let mid_x = work.x0 + work.w() / 2;
    let mid_y = work.y0 + work.h() / 2;
    let has = |w: &str| side.contains(w);
    if has("right") {
        return Rect::new(mid_x, work.y0, work.x1, work.y1);
    }
    if has("left") {
        return Rect::new(work.x0, work.y0, mid_x, work.y1);
    }
    if has("bottom") {
        return Rect::new(work.x0, mid_y, work.x1, work.y1);
    }
    if has("top") {
        return Rect::new(work.x0, work.y0, work.x1, mid_y);
    }
    work
}

/// Finds where a w×h window should go inside `region`: the place that no other
/// window covers and where the screen is quietest (lowest visual entropy),
/// nearest to the ideal place among equally quiet ones. It returns the spot and
/// the share of it covered by other windows (0 = wholly free).
///
/// Go: `quietFreeSpot`.
pub fn quiet_free_spot(obs: &Observation, region: Rect, w: i32, h: i32, self_id: u32, ideal: Rect) -> (Rect, f64) {
    if w <= 0 || h <= 0 || region.w() < w || region.h() < h {
        return (ideal, 1.0);
    }
    const CELL: i32 = 24;
    let (cols, rows) = (1.max(region.w() / CELL), 1.max(region.h() / CELL));
    let mut others: Vec<Rect> = Vec::with_capacity(8);
    for ow in x11_windows_of(obs) {
        if ow.id == self_id || ow.minimized || ow.width <= 40 || ow.height <= 40 || !ow.app() {
            continue;
        }
        others.push(ow.rect());
    }
    let mut cost: Vec<f64> = vec![0.0; (cols * rows) as usize];
    for cy in 0..rows {
        for cx in 0..cols {
            let cell_r = Rect::new(
                region.x0 + cx * CELL,
                region.y0 + cy * CELL,
                obs.w.min(region.x0 + (cx + 1) * CELL),
                obs.h.min(region.y0 + (cy + 1) * CELL),
            );
            let mut c = region_entropy(obs, cell_r, 4);
            for o in &others {
                if o.overlaps(&cell_r) {
                    c += 6.0; // another window's pixels are not empty desktop
                }
            }
            cost[(cy * cols + cx) as usize] = c;
        }
    }
    let (bw, bh) = ((w + CELL - 1) / CELL, (h + CELL - 1) / CELL);
    let mut best = f64::INFINITY;
    let mut bx = -1;
    let mut by = -1;
    let mut cy = 0;
    while cy + bh <= rows {
        let mut cx = 0;
        while cx + bw <= cols {
            let mut sum = 0.0;
            for y in cy..cy + bh {
                for x in cx..cx + bw {
                    sum += cost[(y * cols + x) as usize];
                }
            }
            let cand = Rect::new(
                region.x0 + cx * CELL,
                region.y0 + cy * CELL,
                region.x0 + cx * CELL + w,
                region.y0 + cy * CELL + h,
            );
            let mut ov = 0.0;
            for o in &others {
                let a = cand.intersection(o).area();
                if a > 0 {
                    ov += a as f64;
                }
            }
            sum += ov / 1.max(w * h) as f64 * 100.0;
            // Among equally quiet, free places the one nearest the ideal (where
            // the plain placement would have put it).
            let (ccx, ccy) = cand.center();
            let (icx, icy) = ideal.center();
            sum += 0.002 * (abs64(ccx - icx) + abs64(ccy - icy)) as f64;
            if sum < best {
                best = sum;
                bx = region.x0 + cx * CELL;
                by = region.y0 + cy * CELL;
            }
            cx += 1;
        }
        cy += 1;
    }
    if bx < 0 {
        return (ideal, 1.0);
    }
    let out = Rect::new(bx, by, bx + w, by + h);
    let mut ov = 0.0;
    for o in &others {
        let a = out.intersection(o).area();
        if a > 0 {
            ov += a as f64;
        }
    }
    (out, ov / 1.max(w * h) as f64)
}

/// Returns the window the window manager lists with this id.
///
/// Go: `x11WindowInObs`.
pub fn x11_window_in_obs(obs: &Observation, id: u32) -> Option<X11Window> {
    if id == 0 {
        return None;
    }
    for w in x11_windows_of(obs) {
        if w.id == id {
            return Some(w);
        }
    }
    None
}

impl Runner {
    /// Returns the application window an instance lies on / is: the window
    /// whose frame is the instance's when the window manager listed it as the
    /// anchor, else the window containing the instance (a word read on it — its
    /// title, a menu line — is only a fragment of the whole window).
    ///
    /// Go: `x11WindowFor`.
    pub fn x11_window_for(&self, obs: &Observation, inst: &Instance) -> Option<X11Window> {
        let ws = x11_windows_of(obs);
    if ws.is_empty() {
        return None;
    }
    if let Some(a) = &inst.anchor {
        if a.prober_id == "x11.windows" {
            let id = a.details.get("id").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            if id != 0 {
                for w in &ws {
                    if w.id == id {
                        return Some(w.clone());
                    }
                }
            }
        }
    }
    // A program's own window first.
    if is_program_concept(self.s.graph(), &inst.concept_id) {
        let mut best: Option<X11Window> = None;
        for w in &ws {
            if !w.app() || w.minimized || w.width <= 0 || w.height <= 0 || !self.window_names_program(w, &inst.concept_id) {
                continue;
            }
            let wr = w.rect();
            if !wr.contains_point(center_of(inst.rect).0, center_of(inst.rect).1)
                && wr.iou(&inst.rect) < 0.2
                && !wr.contains_rect(&inst.rect)
            {
                continue;
            }
            let better = match &best {
                None => true,
                Some(b) => (w.active && !b.active) || (w.active == b.active && w.stack_rank > b.stack_rank),
            };
            if better {
                best = Some(w.clone());
            }
        }
        if best.is_some() {
            return best;
        }
    }
    // Otherwise the (innermost) application window that holds the instance.
    let (cx, cy) = inst.rect.center();
    let mut best: Option<X11Window> = None;
    for w in &ws {
        if !w.app() || w.minimized || w.width <= 0 || w.height <= 0 {
            continue;
        }
        let wr = w.rect();
        if !wr.contains_point(cx, cy) && wr.iou(&inst.rect) < 0.25 && !wr.contains_rect(&inst.rect) {
            continue;
        }
        if best.as_ref().is_none_or(|b| wr.area() < b.rect().area()) {
            best = Some(w.clone());
        }
    }
    best
    }
}

/// The centre of a rect (`Rect::Center`).
///
/// Go: `centerOf`.
pub fn center_of(r: Rect) -> (i32, i32) {
    r.center()
}

/// The instance as the window manager sees it: the whole frame, with the
/// window's id.
///
/// Go: `windowInstanceOn`.
pub fn window_instance_on(inst: &Instance, w: &X11Window) -> Instance {
    let mut out = inst.clone();
    let wr = w.rect();
    out.rect = wr;
    let mut anchor = Evidence::new(&inst.concept_id, "x11.windows", 0.95, wr);
    anchor.id = format!("x11-{}", w.id);
    anchor.set_detail("static", true);
    anchor.set_detail("title", w.title.clone());
    anchor.set_detail("class", w.class.clone());
    anchor.set_detail("id", w.id as i64);
    anchor.set_detail("active", w.active);
    out.anchor = Some(Arc::new(anchor));
    out
}

/// Reports whether a concept is a window (or a program whose window is what
/// acts on it).
///
/// Go: `windowish`.
pub fn windowish(g: &Graph, id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    id == C_WINDOW || g.is_a(id, C_WINDOW) || g.is_a(id, "program") || g.has_part_to(id, C_WINDOW)
}

impl Runner {
    /// Lifts an instance to the whole window the window manager lists for it,
    /// when the instance is a fragment of one (a title's word, a menu line, a
    /// taskbar label).
    ///
    /// Go: `windowInstanceFor` (returns `*Instance`, nil-safe; `None` here when
    /// the instance has no window of its own).
    pub fn window_instance_for(&self, obs: &Observation, inst: &Arc<Instance>) -> Option<Arc<Instance>> {
        if let Some(a) = &inst.anchor {
            if a.prober_id == "x11.windows" {
                return Some(inst.clone());
            }
        }
        if !windowish(self.s.graph(), &inst.concept_id) {
            return Some(inst.clone());
        }
        if let Some(w) = self.x11_window_for(obs, inst) {
            return Some(Arc::new(window_instance_on(inst, &w)));
        }
        Some(inst.clone())
    }
}

/// Returns the window manager's id of an instance, 0 when unknown.
///
/// Go: `windowIDOf`.
pub fn window_id_of(inst: &Instance) -> u32 {
    if let Some(a) = &inst.anchor {
        if let Some(id) = a.details.get("id").and_then(|v| v.as_u64()) {
            if id != 0 {
                return id as u32;
            }
        }
    }
    0
}

/// Builds the shell command that moves and resizes a window by id through the
/// window manager (wmctrl, or xdotool where wmctrl is not installed).
///
/// Go: `wmGeometryCommand`.
pub fn wm_geometry_command(id: u32, x: i32, y: i32, w: i32, h: i32) -> String {
    format!(
        "wmctrl -i -r 0x{id:x} -e 0,{x},{y},{w},{h} 2>/dev/null || xdotool windowsize {id} {w} {h} 2>/dev/null && xdotool windowmove {id} {x} {y} 2>/dev/null"
    )
}

/// Removes the maximized/fullscreen state a window manager holds on a window
/// (its own state: never a click on a window button, which on another theme
/// could be the close button).
///
/// Go: `unmaximizeCommand`.
pub fn unmaximize_command(id: u32, fullscreen: bool) -> String {
    let mut cmd = format!("wmctrl -i -r 0x{id:x} -b remove,maximized_vert,maximized_horz 2>/dev/null");
    if fullscreen {
        cmd += &format!("; wmctrl -i -r 0x{id:x} -b remove,fullscreen 2>/dev/null");
    }
    cmd
}

impl Runner {
    /// Places the window (by id) at `target` through the window manager: a
    /// maximized window is un-maximized first, then the frame is set, read back
    /// and corrected until it reaches the target or the window manager will not
    /// go further (its minimum size). It reports the frame actually reached; a
    /// size the window manager refused (its minimum) is accepted and noted
    /// honestly.
    ///
    /// Go: `applyWindowGeometry`.
    pub fn apply_window_geometry(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        id: u32,
        target: Rect,
        _res: &Resolution,
    ) -> anyhow::Result<windowGeom> {
        let mut g = windowGeom { id, wanted: target, ..Default::default() };
        if self.deps.actuator.is_none() || id == 0 {
            return Err(geometry_failed(""));
        }
        let Some(mut w) = x11_window_in_obs(obs, id) else {
            return Err(geometry_failed(""));
        };
        let mut work = desktop_work_area(obs);
        if work.is_empty() {
            work = Rect::new(0, 0, obs.w, obs.h);
        }
        g.before = w.rect();
        if w.maximized || w.fullscreen {
            self.event(
                "act",
                "",
                "x11.windows",
                "the window is maximized: its maximized state is removed through the window manager before it is placed",
            );
            let act = self.deps.actuator.clone().expect("checked");
            if let Err(err) = act.run_sync(ctx, &unmaximize_command(id, w.fullscreen)) {
                // no window manager tool: the caller falls back to the pointer
                return Err(geometry_failed(format!("{err}")));
            }
            sleep_ctx(ctx, Duration::from_millis(160));
            if let Some(o) = self.observe(ctx, false) {
                if let Some(nw) = x11_window_in_obs(&o, id) {
                    g.before = nw.rect();
                    w = nw;
                }
            }
        }
        #[derive(Clone)]
        struct Attempt {
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            win: X11Window,
        }
        let mut cands: Vec<Attempt> = Vec::new();
        // A frame inside the work area (when the target fits there) is better
        // than one that leaves it; among those the one nearest the target wins.
        // The window manager may quantize a size (a terminal resizes in whole
        // character cells; a window has a minimum), so the nearest frame it can
        // give is what is accepted.
        let score = |ar: Rect| -> i32 {
            let mut outside = 0i32;
            if !work.is_empty() && target.w() <= work.w() && target.h() <= work.h() {
                // a frame that leaves the work area is worse than one that
                // stays in it (the pixels past the edge or over the panel are
                // lost)
                if ar.x0 < work.x0 {
                    outside += (work.x0 - ar.x0) * 1.max(ar.h());
                }
                if ar.y0 < work.y0 {
                    outside += (work.y0 - ar.y0) * 1.max(ar.w());
                }
                if ar.x1 > work.x1 {
                    outside += (ar.x1 - work.x1) * 1.max(ar.h());
                }
                if ar.y1 > work.y1 {
                    outside += (ar.y1 - work.y1) * 1.max(ar.w());
                }
            }
            outside * 4
                + abs64(ar.x0 - target.x0) * 2
                + abs64(ar.y0 - target.y0) * 2
                + abs64(ar.w() - target.w())
                + abs64(ar.h() - target.h())
        };
        let (mut x, mut y, mut wd, mut ht) = (target.x0, target.y0, target.w(), target.h());
        let mut cur = w.clone();
        for pass in 0..5 {
            if ctx.is_done() {
                return Err(match ctx.err() {
                    Some(th_core::CtxErr::DeadlineExceeded) => anyhow::anyhow!("context deadline exceeded"),
                    _ => anyhow::anyhow!("context canceled"),
                });
            }
            let act = self.deps.actuator.clone().expect("checked");
            if let Err(err) = act.run_sync(ctx, &wm_geometry_command(id, x, y, wd, ht)) {
                if pass == 0 {
                    return Err(geometry_failed(format!("{err}")));
                }
                break;
            }
            sleep_ctx(ctx, Duration::from_millis(130));
            let Some(o) = self.observe(ctx, false) else {
                break;
            };
            let Some(nw) = x11_window_in_obs(&o, id) else {
                return Err(anyhow::anyhow!("the window is no longer listed by the window manager"));
            };
            cur = nw.clone();
            cands.push(Attempt { x, y, w: wd, h: ht, win: nw.clone() });
            let ar = cur.rect();
            if abs64(ar.x0 - target.x0) <= 6
                && abs64(ar.y0 - target.y0) <= 6
                && abs64(ar.w() - target.w()) <= 6
                && abs64(ar.h() - target.h()) <= 6
            {
                break;
            }
            if cands.len() >= 2 && ar == cands[cands.len() - 2].win.rect() {
                break; // the window manager will not go further
            }
            x += target.x0 - ar.x0;
            y += target.y0 - ar.y0;
            wd += target.w() - ar.w();
            ht += target.h() - ar.h();
            if wd < 1 {
                wd = 1;
            }
            if ht < 1 {
                ht = 1;
            }
        }
        // Pick the frame that came closest (inside the work area first).
        let mut best = cur.clone();
        if !cands.is_empty() {
            let mut best_args = cands[0].clone();
            best = cands[0].win.clone();
            for c in &cands[1..] {
                if score(c.win.rect()) < score(best.rect()) {
                    best_args = c.clone();
                    best = c.win.clone();
                }
            }
            // The window manager quantized the size, so the best frame may not
            // be the last one tried: give it the frame that fits best.
            if best.rect() != cur.rect() {
                let act = self.deps.actuator.clone().expect("checked");
                if act
                    .run_sync(ctx, &wm_geometry_command(id, best_args.x, best_args.y, best_args.w, best_args.h))
                    .is_ok()
                {
                    sleep_ctx(ctx, Duration::from_millis(120));
                    if let Some(o) = self.observe(ctx, false) {
                        if let Some(nw) = x11_window_in_obs(&o, id) {
                            best = nw.clone();
                            cur = nw;
                        }
                    }
                }
            }
        }
        g.actual = best.rect();
        self.event(
            "act",
            C_WINDOW,
            "x11.windows",
            &format!(
                "window {} set to ({},{}) {}x{} (asked ({},{}) {}x{}; was ({},{}) {}x{})",
                id,
                g.actual.x0,
                g.actual.y0,
                g.actual.w(),
                g.actual.h(),
                target.x0,
                target.y0,
                target.w(),
                target.h(),
                g.before.x0,
                g.before.y0,
                g.before.w(),
                g.before.h()
            ),
        );
        let reached = abs64(g.actual.x0 - target.x0) <= GEOM_TOLERANCE
            && abs64(g.actual.y0 - target.y0) <= GEOM_TOLERANCE
            && abs64(g.actual.w() - target.w()) <= GEOM_TOLERANCE
            && abs64(g.actual.h() - target.h()) <= GEOM_TOLERANCE;
        if reached {
            return Ok(g);
        }
        // The window manager's minimum size: a window cannot be made smaller
        // than the size it declares. When the position is where it was asked to
        // be and the window manager stopped at its own minimum (it did not
        // shrink further, and it is not left maximized), the size it reached is
        // accepted and said plainly.
        let wants_smaller = target.w() < g.before.w() || target.h() < g.before.h();
        let pos_ok = abs64(g.actual.x0 - target.x0) <= GEOM_TOLERANCE
            && abs64(g.actual.y0 - target.y0) <= GEOM_TOLERANCE;
        if wants_smaller
            && pos_ok
            && !cur.maximized
            && !cur.fullscreen
            && g.actual.w() <= g.before.w() + 4
            && g.actual.h() <= g.before.h() + 4
            && g.actual.w() >= target.w()
            && g.actual.h() >= target.h()
        {
            g.clamped = true;
            g.note = format!(
                "(resized to {}x{}: the window manager's minimum; {}x{} was asked for)",
                g.actual.w(),
                g.actual.h(),
                target.w(),
                target.h()
            );
            return Ok(g);
        }
        Err(geometry_failed(format!(
            "the window is at {}x{} ({},{}), asked for {}x{} ({},{})",
            g.actual.w(),
            g.actual.h(),
            g.actual.x0,
            g.actual.y0,
            target.w(),
            target.h(),
            target.x0,
            target.y0
        )))
    }

    /// Finds the visible window of a program as the window manager lists it
    /// (the active one, else the topmost).
    ///
    /// Go: `windowForProgram`.
    pub fn window_for_program(&self, obs: &Observation, program_id: &str) -> Option<X11Window> {
        if program_id.is_empty() {
            return None;
        }
        let ws = self.x11_program_windows(obs, program_id);
        let mut best: Option<X11Window> = None;
        for w in ws {
            if w.minimized || w.width <= 20 || w.height <= 20 {
                continue;
            }
            match &best {
                None => best = Some(w),
                Some(b) => {
                    if (w.active && !b.active) || (w.active == b.active && w.stack_rank > b.stack_rank) {
                        best = Some(w);
                    }
                }
            }
        }
        best
    }

    /// The program's windows that can be tiled: the window manager's visible,
    /// real-sized windows of it.
    ///
    /// Go: `tileableProgramWindows`.
    pub fn tileable_program_windows(&self, obs: &Observation, pid: &str) -> Vec<X11Window> {
        let mut out: Vec<X11Window> = Vec::new();
        for w in self.x11_program_windows(obs, pid) {
            if w.minimized || w.width <= 20 || w.height <= 20 {
                continue;
            }
            out.push(w);
        }
        out
    }

    /// The program's own launch command (the command the concept space knows
    /// opens it), "" when none is known.
    ///
    /// Go: `launchCommandFor`.
    pub fn launch_command_for(&mut self, pid: &str) -> String {
        let mut name = pid.to_string();
        if let Some(c) = self.s.graph().get(pid) {
            if !c.name.is_empty() {
                name = c.name.clone();
            }
        }
        let res = Resolution {
            concept_id: pid.to_string(),
            act_on: pid.to_string(),
            action_id: "act.open".to_string(),
            concept_name: name,
            ..Default::default()
        };
        let plan = Plan { command: true, ..Default::default() };
        for c in self.commands_for(&res, &plan) {
            if !c.is_empty() && !c.contains('{') {
                return c;
            }
        }
        if pid == "app.calculator" || pid == "desktop.calculator" {
            return "galculator".to_string();
        }
        String::new()
    }
}

/// A program's window as the window manager lists it, named for the program
/// concept the request is about.
///
/// Go: `x11ProgramInstance`.
pub fn x11_program_instance(w: &X11Window, concept_id: &str, concept_name: &str) -> Arc<Instance> {
    let wr = w.rect();
    let mut anchor = Evidence::new(concept_id, "x11.windows", 0.95, wr);
    anchor.id = format!("x11-{}", w.id);
    anchor.set_detail("static", true);
    anchor.set_detail("title", w.title.clone());
    anchor.set_detail("class", w.class.clone());
    anchor.set_detail("id", w.id as i64);
    anchor.set_detail("active", w.active);
    Arc::new(Instance {
        id: format!("x11-{}", w.id),
        concept_id: concept_id.to_string(),
        concept_name: concept_name.to_string(),
        rect: wr,
        anchor: Some(Arc::new(anchor)),
        prior: 1.0,
        posterior: 0.9,
        identified: true,
        evaluated_at: Utc::now(),
        ..Default::default()
    })
}

/// Reports whether a window's frame lies whole inside the work area (a few
/// pixels of slack for the window manager's frame).
///
/// Go: `insideWork`.
pub fn inside_work(r: Rect, work: Rect) -> bool {
    if work.is_empty() {
        return true;
    }
    if r.w() > work.w() || r.h() > work.h() {
        return true; // cannot fit: kept at the work area's origin
    }
    r.x0 >= work.x0 - 6 && r.y0 >= work.y0 - 6 && r.x1 <= work.x1 + 6 && r.y1 <= work.y1 + 6
}

/// The absolute value of a float.
///
/// Go: `absF`.
pub fn abs_f(x: f64) -> f64 {
    if x < 0.0 {
        -x
    } else {
        x
    }
}

/// The part of the covered window's frame that the covering window takes: a
/// fraction (a half) of the covered window on one side.
///
/// Go: `coverRect`.
pub fn cover_rect(tr: Rect, side: &str, frac: f64) -> Rect {
    let frac = if frac <= 0.0 || frac > 1.0 { 0.5 } else { frac };
    match side {
        "right" => {
            let w = (tr.w() as f64 * frac) as i32;
            Rect::new(tr.x1 - w, tr.y0, tr.x1, tr.y1)
        }
        "top" => Rect::new(tr.x0, tr.y0, tr.x1, tr.y0 + (tr.h() as f64 * frac) as i32),
        "bottom" => {
            let h = (tr.h() as f64 * frac) as i32;
            Rect::new(tr.x0, tr.y1 - h, tr.x1, tr.y1)
        }
        _ => Rect::new(tr.x0, tr.y0, tr.x0 + (tr.w() as f64 * frac) as i32, tr.y1), // left
    }
}

/// Lists the application windows on screen (not minimized, not tiny, not a
/// popup).
///
/// Go: `visibleAppWindows`.
pub fn visible_app_windows(obs: &Observation) -> Vec<X11Window> {
    let mut out: Vec<X11Window> = Vec::new();
    for w in x11_windows_of(obs) {
        if !w.app() || w.minimized || w.width <= 60 || w.height <= 40 || w.override_redirect {
            continue;
        }
        out.push(w);
    }
    out
}

/// Names where a tiled window went as the detail says it: a half ("the left
/// half") or a column of several ("column 2 of 3").
///
/// Go: `placeWord`.
pub fn place_word(side: &str) -> String {
    if side == "left" || side == "right" || side == "top" || side == "bottom" {
        return format!("{side} half");
    }
    side.to_string()
}

/// The column `i` (0-based) of `n` the work area is shared into: the full
/// height, a share of the width.
///
/// Go: `columnRect`.
pub fn column_rect(work: Rect, i: i32, n: i32) -> Rect {
    let n = if n <= 0 { 1 } else { n };
    let x0 = work.x0 + work.w() * i / n;
    let x1 = work.x0 + work.w() * (i + 1) / n;
    Rect::new(x0, work.y0, x1, work.y1)
}

impl Runner {
    /// Places windows side by side: each takes half of the work area's width,
    /// one on the left and one on the right (or the single half a one-window
    /// request names), resized and positioned through the window manager and
    /// verified from a fresh window list: each in its half, whole inside the
    /// work area, the two not overlapping.
    ///
    /// Go: `tileWindows`.
    pub fn tile_windows(&mut self, ctx: &Ctx, res: &Resolution, act_on: &str) -> anyhow::Result<()> {
        if self.deps.actuator.is_none() {
            let e = self.fail(ctx, "no actuator to place windows");
            return Err(e);
        }
        let Some(mut obs) = self.observe(ctx, true) else {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            let e = self.fail(ctx, "the screen could not be read");
            return Err(e);
        };
        let mut work = desktop_work_area(&obs);
        if work.is_empty() {
            work = Rect::new(0, 0, obs.w, obs.h);
        }
        struct Slot {
            label: String,
            side: String,
            col: i32, // column of a tiling of three or more (0-based); -1 for a half
            cols: i32,
            win: X11Window,
        }
        let mut slots: Vec<Slot> = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        {
            let graph = Arc::clone(self.s.graph());
            let mut add_program = |pid: &str, side: &str, slots: &mut Vec<Slot>, missing: &mut Vec<String>| {
                let w = self.window_for_program(&obs, pid);
                let mut name = pid.to_string();
                if let Some(c) = graph.get(pid) {
                    if !c.name.is_empty() {
                        name = c.name.clone();
                    }
                }
                let Some(w) = w else {
                    missing.push(name);
                    return;
                };
                slots.push(Slot { label: name, side: side.to_string(), col: -1, cols: 0, win: w });
            };
            let mut program_act = String::new();
            if !act_on.is_empty() && graph.is_a(act_on, "program") {
                program_act = act_on.to_string();
            } else if !res.concept_id.is_empty() && graph.is_a(&res.concept_id, "program") {
                program_act = res.concept_id.clone();
            }
            let left_prog = s_param(&res.params, "left");
            let right_prog = s_param(&res.params, "right");
            let next_prog = s_param(&res.params, "next-to");
            let mut side = s_param(&res.params, "side");
            if !left_prog.is_empty() && !right_prog.is_empty() {
                add_program(&left_prog, "left", &mut slots, &mut missing);
                add_program(&right_prog, "right", &mut slots, &mut missing);
            } else if !next_prog.is_empty() && !program_act.is_empty() {
                // the thing put next to the anchor: the anchor stays on the
                // left, the named window takes the right half beside it
                add_program(&next_prog, "left", &mut slots, &mut missing);
                add_program(&program_act, "right", &mut slots, &mut missing);
            } else if !program_act.is_empty() {
                // Several windows of the one program named ("open two instances
                // of the calculator and place them side by side", "tile the two
                // terminal windows side by side"): the left one takes the left
                // half and the right one the right half — never one window on a
                // half and the other left where it was. With none on screen the
                // program is opened first, as many instances as the request
                // asks for.
                let count = match res.params.get("count") {
                    Some(Value::Number(n)) => n.as_i64().unwrap_or(0) as i32,
                    _ => 0,
                };
                let low = self.deps.request.to_lowercase();
                let explicit_half = low.contains("left half")
                    || low.contains("right half")
                    || low.contains("top half")
                    || low.contains("bottom half")
                    || low.contains("quarter");
                let mut ws = self.tileable_program_windows(&obs, &program_act);
                // "open two calculators side by side" with one already on
                // screen: the missing instance(s) are opened first so the two
                // can be tiled — one window on the left half with its partner
                // never opened is not two calculators side by side.
                if (ws.len() as i32) < count && self.raw.is_some() && count >= 2 && !explicit_half {
                    let have = ws.len() as i32;
                    let n = count - have;
                    let cmd = self.launch_command_for(&program_act);
                    if !cmd.is_empty() {
                        self.event(
                            "act",
                            &program_act,
                            "",
                            &format!(
                                "opening {} instance(s) to place them side by side (have {} of {}): {}",
                                n, have, count, cmd
                            ),
                        );
                        for i in 0..n {
                            if ctx.is_done() {
                                return Err(self.cancel(ctx));
                            }
                            let Some(raw) = self.raw.clone() else { break };
                            if raw.run(ctx, &cmd).is_err() {
                                break;
                            }
                            let deadline = scaled_deadline(Duration::from_secs(8));
                            while Utc::now() < deadline {
                                if let Some(o) = self.observe(ctx, false) {
                                    if self.tileable_program_windows(&o, &program_act).len() as i32 >= have + i + 1 {
                                        break;
                                    }
                                }
                                sleep_ctx(ctx, Duration::from_millis(250));
                            }
                        }
                        if let Some(o) = self.observe(ctx, true) {
                            ws = self.tileable_program_windows(&o, &program_act);
                            obs = o;
                        }
                    }
                }
                let mut name = program_act.clone();
                if let Some(c) = graph.get(&program_act) {
                    if !c.name.is_empty() {
                        name = c.name.clone();
                    }
                }
                if ws.len() >= 2 && !explicit_half {
                    // In reading order (left to right, then top to bottom): two
                    // take the two halves; three or more ("open three
                    // calculators and tile them") take a column each, the work
                    // area's width shared evenly — no window is left where it
                    // was.
                    ws.sort_by(|a, b| {
                        let (ra, rb) = (a.rect(), b.rect());
                        if ra.x0 != rb.x0 {
                            ra.x0.cmp(&rb.x0)
                        } else {
                            ra.y0.cmp(&rb.y0)
                        }
                    });
                    if ws.len() == 2 {
                        slots.push(Slot { label: name.clone(), side: "left".into(), col: -1, cols: 0, win: ws[0].clone() });
                        slots.push(Slot { label: name, side: "right".into(), col: -1, cols: 0, win: ws[1].clone() });
                    } else {
                        for (i, w) in ws.iter().enumerate() {
                            slots.push(Slot {
                                label: name.clone(),
                                side: format!("column {} of {}", i + 1, ws.len()),
                                col: i as i32,
                                cols: ws.len() as i32,
                                win: w.clone(),
                            });
                        }
                    }
                } else if !ws.is_empty() {
                    if side.is_empty() {
                        side = "left".to_string();
                    }
                    let mut w = ws[0].clone();
                    if ws.len() > 1 && !explicit_half {
                        for cand in &ws {
                            if cand.active {
                                w = cand.clone();
                                break;
                            }
                        }
                    }
                    slots.push(Slot { label: name, side, col: -1, cols: 0, win: w });
                } else {
                    missing.push(name);
                }
            } else {
                let mut ws = visible_app_windows(&obs);
                ws.sort_by(|a, b| {
                    if a.active != b.active {
                        return b.active.cmp(&a.active);
                    }
                    if a.stack_rank != b.stack_rank {
                        return b.stack_rank.cmp(&a.stack_rank);
                    }
                    if a.rect().y0 != b.rect().y0 {
                        return a.rect().y0.cmp(&b.rect().y0);
                    }
                    a.rect().x0.cmp(&b.rect().x0)
                });
                if ws.is_empty() {
                    let e = self.fail(ctx, "no windows on screen to tile side by side");
                    return Err(e);
                }
                let sides: Vec<String> = if side.is_empty() {
                    vec!["left".to_string(), "right".to_string()]
                } else {
                    vec![side]
                };
                for (i, w) in ws.iter().enumerate() {
                    if i >= sides.len() {
                        break;
                    }
                    let mut label = w.title.clone();
                    if label.is_empty() {
                        label = w.class.clone();
                    }
                    slots.push(Slot { label, side: sides[i].clone(), col: -1, cols: 0, win: w.clone() });
                }
            }
        }
        if !missing.is_empty() {
            let e = self.fail(ctx, &format!("no window on screen for: {}", missing.join(", ")));
            return Err(e);
        }
        if slots.is_empty() {
            let e = self.fail(ctx, "no windows on screen to tile side by side");
            return Err(e);
        }
        // "half of the screen" with no side named: the half the window is
        // mostly on (its larger overlap with the work area's left or right
        // half).
        for sl in &mut slots {
            if sl.side != "auto" {
                continue;
            }
            sl.side = half_side_for(sl.win.rect(), work);
            let note = format!(
                "{} sits mostly on the {}: it takes the {} half of the screen",
                sl.label, sl.side, sl.side
            );
            self.event("plan", C_WINDOW, "x11.windows", &note);
        }
        struct Placed {
            label: String,
            side: String,
            id: u32,
            target: Rect,
        }
        let mut done: Vec<Placed> = Vec::new();
        for sl in &slots {
            let mut target = tile_rect(work, &sl.side);
            if sl.col >= 0 && sl.cols > 0 {
                target = column_rect(work, sl.col, sl.cols);
            }
            match self.apply_window_geometry(ctx, &obs, sl.win.id, target, res) {
                Ok(_g) => {
                    done.push(Placed { label: sl.label.clone(), side: sl.side.clone(), id: sl.win.id, target });
                }
                Err(err) => {
                    self.event(
                        "act",
                        C_WINDOW,
                        "x11.windows",
                        &format!("{} could not be tiled to the {} half: {}", sl.label, sl.side, err),
                    );
                    let e = self.fail(
                        ctx,
                        &format!(
                            "{} could not be placed in the {} half of the screen: {}",
                            sl.label, sl.side, err
                        ),
                    );
                    return Err(e);
                }
            }
        }
        // Verify from a fresh window list: each window in its half, whole inside
        // the work area, and the two not overlapping.
        let mut rects: HashMap<u32, Rect> = HashMap::new();
        for d in &done {
            let mut ar = Rect::default();
            let mut ok = false;
            for _attempt in 0..2 {
                let Some(fresh) = self.observe(ctx, true) else {
                    break;
                };
                let Some(nw) = x11_window_in_obs(&fresh, d.id) else {
                    break;
                };
                ar = nw.rect();
                if abs64(ar.x0 - d.target.x0) <= GEOM_TOLERANCE
                    && abs64(ar.y0 - d.target.y0) <= GEOM_TOLERANCE
                    && abs64(ar.w() - d.target.w()) <= 32
                    && abs64(ar.h() - d.target.h()) <= 32
                    && inside_work(ar, work)
                {
                    ok = true;
                    break;
                }
                // one more try through the window manager, from the fresh state
                if let Ok(g) = self.apply_window_geometry(ctx, &fresh, d.id, d.target, res) {
                    ar = g.actual;
                    if abs64(ar.x0 - d.target.x0) <= GEOM_TOLERANCE
                        && abs64(ar.y0 - d.target.y0) <= GEOM_TOLERANCE
                        && abs64(ar.w() - d.target.w()) <= 32
                        && abs64(ar.h() - d.target.h()) <= 32
                        && inside_work(ar, work)
                    {
                        ok = true;
                        break;
                    }
                }
            }
            if !ok {
                let e = self.fail(
                    ctx,
                    &format!(
                        "the {} window did not land in the {} half of the work area (at ({},{}) {}x{}, wanted ({},{}) {}x{})",
                        d.label,
                        d.side,
                        ar.x0,
                        ar.y0,
                        ar.w(),
                        ar.h(),
                        d.target.x0,
                        d.target.y0,
                        d.target.w(),
                        d.target.h()
                    ),
                );
                return Err(e);
            }
            rects.insert(d.id, ar);
        }
        for i in 0..done.len() {
            for j in i + 1..done.len() {
                let a = rects[&done[i].id];
                let b = rects[&done[j].id];
                if a.overlaps(&b) {
                    let e = self.fail(
                        ctx,
                        &format!(
                            "the windows still overlap after tiling: {} at ({},{}) {}x{} and {} at ({},{}) {}x{}",
                            done[i].label,
                            a.x0,
                            a.y0,
                            a.w(),
                            a.h(),
                            done[j].label,
                            b.x0,
                            b.y0,
                            b.w(),
                            b.h()
                        ),
                    );
                    return Err(e);
                }
            }
        }
        let mut parts: Vec<String> = Vec::new();
        for d in &done {
            let ar = rects[&d.id];
            parts.push(format!(
                "{} in the {} at ({},{}) {}x{}",
                d.label,
                place_word(&d.side),
                ar.x0,
                ar.y0,
                ar.w(),
                ar.h()
            ));
            let e = ExpectationState {
                concept_id: C_WINDOW.to_string(),
                concept_name: format!("{} tiled to the {}", d.label, place_word(&d.side)),
                relation: "at-rect".to_string(),
                rect: d.target,
                window_id: d.id,
                match_size: true,
                inside_work: true,
                status: "met".to_string(),
                posterior: 1.0,
                ..Default::default()
            };
            let name = e.concept_name.clone();
            self.ep_mut().expectations.push(Arc::new(e));
            self.event_nums("met", C_WINDOW, "x11.windows", &name, &[0, 0, 0]);
        }
        let mut how = "side by side";
        for d in &done {
            if d.side != "left" && d.side != "right" {
                how = "tiled";
            }
        }
        let msg = format!("{}: {} — {}", ep_request(self), how, parts.join("; "));
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Picks the window that is put over the covered one: the program named
    /// with the request ("with the terminal window"), the program the step
    /// before opened ("its window"), the active window (just opened or
    /// focused), else the topmost other application window on screen.
    ///
    /// Go: `coverSourceWindow`.
    pub fn cover_source_window(&self, obs: &Observation, target: &X11Window, res: &Resolution) -> Option<X11Window> {
        let ws = x11_windows_of(obs);
        let pick_program = |pid: &str| -> Option<X11Window> {
            let mut best: Option<X11Window> = None;
            for w in &ws {
                if w.id == target.id
                    || !w.app()
                    || w.minimized
                    || w.width <= 0
                    || w.height <= 0
                    || !self.window_names_program(w, pid)
                {
                    continue;
                }
                let better = match &best {
                    None => true,
                    Some(b) => (w.active && !b.active) || (w.active == b.active && w.stack_rank > b.stack_rank),
                };
                if better {
                    best = Some(w.clone());
                }
            }
            best
        };
        let pid = s_param(&res.params, "with");
        if !pid.is_empty() {
            if let Some(w) = pick_program(&pid) {
                return Some(w);
            }
        }
        if s_param(&res.params, "source") == "previous" {
            if let Some(f) = self.s.memory().get_fact("last.opened") {
                if let Some(pid) = f.value.as_str() {
                    if !pid.is_empty() {
                        if let Some(w) = pick_program(pid) {
                            return Some(w);
                        }
                    }
                }
            }
        }
        for w in &ws {
            if w.id != target.id && w.active && w.app() && !w.minimized && w.width > 40 && w.height > 40 {
                return Some(w.clone());
            }
        }
        // the topmost other application window (the last in the window
        // manager's list, or the one with the highest stacking rank)
        let mut best: Option<X11Window> = None;
        for w in &ws {
            if w.id == target.id || !w.app() || w.minimized || w.width <= 40 || w.height <= 40 {
                continue;
            }
            if best.as_ref().is_none_or(|b| w.stack_rank >= b.stack_rank) {
                best = Some(w.clone());
            }
        }
        best
    }

    /// Puts a window over another one so that it covers about half of it: the
    /// covering window is resized and moved to the left/right (or top/bottom)
    /// half of the covered window's frame and raised, and the two windows'
    /// overlap is verified geometrically to be about half of the covered
    /// window.
    ///
    /// Go: `coverWindow`.
    pub fn cover_window(&mut self, ctx: &Ctx, res: &Resolution, act_on: &str) -> anyhow::Result<()> {
        if self.deps.actuator.is_none() {
            let e = self.fail(ctx, "no actuator to move a window");
            return Err(e);
        }
        let Some(obs) = self.observe(ctx, true) else {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            let e = self.fail(ctx, "the screen could not be read");
            return Err(e);
        };
        let mut target: Option<X11Window> = None;
        let mut pid = act_on.to_string();
        if pid.is_empty() || !self.s.graph().is_a(&pid, "program") {
            if self.s.graph().is_a(&res.concept_id, "program") {
                pid = res.concept_id.clone();
            } else {
                pid.clear();
            }
        }
        if !pid.is_empty() {
            target = self.window_for_program(&obs, &pid);
        }
        if target.is_none() {
            for w in x11_windows_of(&obs) {
                if w.active && w.app() && !w.minimized {
                    target = Some(w);
                    break;
                }
            }
        }
        let Some(target) = target else {
            let e = self.fail(ctx, &format!("no {} window on screen to cover", res.concept_name));
            return Err(e);
        };
        let Some(src) = self.cover_source_window(&obs, &target, res) else {
            let e = self.fail(
                ctx,
                &format!("no other window on screen to put over the {}", res.concept_name),
            );
            return Err(e);
        };
        if src.id == target.id {
            let e = self.fail(
                ctx,
                &format!(
                    "no other window on screen to put over the {} (the {} is not covered by itself)",
                    res.concept_name, res.concept_name
                ),
            );
            return Err(e);
        }
        let mut frac = 0.5f64;
        if let Some(v) = f_param(&res.params, "fraction") {
            if v > 0.0 && v <= 1.0 {
                frac = v;
            }
        }
        let mut side = s_param(&res.params, "side");
        if side.is_empty() {
            // the half of the covered window nearest the window being put over
            // it
            let (scx, _) = src.rect().center();
            let (tcx, _) = target.rect().center();
            if scx >= tcx {
                side = "right".to_string();
            } else {
                side = "left".to_string();
            }
        }
        let tr = target.rect();
        let work = desktop_work_area(&obs);
        let attempt = |r: &mut Runner, sd: &str| -> anyhow::Result<(Rect, windowGeom, f64)> {
            let mut cover = cover_rect(tr, sd, frac);
            if !work.is_empty() {
                cover = clamp_into(cover, work, true);
            }
            let g = r.apply_window_geometry(ctx, &obs, src.id, cover, res)?;
            // raise the covering window over the covered one
            let act = r.deps.actuator.clone().expect("checked");
            let _ = act.run_sync(
                ctx,
                &format!(
                    "wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {} 2>/dev/null",
                    src.id, src.id
                ),
            );
            sleep_ctx(ctx, Duration::from_millis(180));
            let Some(a) = r.observe(ctx, false) else {
                return Err(anyhow::anyhow!("the screen could not be read"));
            };
            let (nw, nt) = (x11_window_in_obs(&a, src.id), x11_window_in_obs(&a, target.id));
            let (Some(nw), Some(nt)) = (nw, nt) else {
                return Err(anyhow::anyhow!("the windows are no longer listed by the window manager"));
            };
            let ov = nw.rect().intersection(&nt.rect()).area();
            let mut ratio = 0.0;
            if nt.rect().area() > 0 {
                ratio = ov as f64 / nt.rect().area() as f64;
            }
            Ok((cover, g, ratio))
        };
        let mut sides = vec![side.clone()];
        match side.as_str() {
            "left" | "right" => sides.push("top".to_string()),
            "top" | "bottom" => sides.push("left".to_string()),
            _ => {}
        }
        let mut best_side = side.clone();
        let mut best_cover = Rect::default();
        let mut best_geom = windowGeom::default();
        let mut best_ratio = -1.0f64;
        let mut last_err: Option<anyhow::Error> = None;
        for sd in &sides {
            match attempt(self, sd) {
                Ok((cover, g, ratio)) => {
                    if best_ratio < 0.0 || abs_f(ratio - frac) < abs_f(best_ratio - frac) {
                        best_side = sd.clone();
                        best_cover = cover;
                        best_geom = g;
                        best_ratio = ratio;
                    }
                    if ratio >= frac - 0.2 && ratio <= frac + 0.2 {
                        break;
                    }
                }
                Err(err) => {
                    last_err = Some(err);
                }
            }
        }
        if best_ratio < 0.0 {
            let err = last_err.unwrap_or_else(|| anyhow::anyhow!("the window could not be placed"));
            let e = self.fail(ctx, &format!("could not put a window over the {}: {}", res.concept_name, err));
            return Err(e);
        }
        if best_ratio < frac - 0.25 || best_ratio > frac + 0.25 {
            let e = self.fail(
                ctx,
                &format!(
                    "the window covers {:.0}% of the {}, not about {:.0}% (the window manager's size limits prevent it)",
                    best_ratio * 100.0,
                    res.concept_name,
                    frac * 100.0
                ),
            );
            return Err(e);
        }
        let e = ExpectationState {
            concept_id: C_WINDOW.to_string(),
            concept_name: format!("{} covered over the {} half", res.concept_name, best_side),
            relation: "at-rect".to_string(),
            rect: best_cover,
            window_id: src.id,
            match_size: true,
            status: "met".to_string(),
            posterior: 1.0,
            ..Default::default()
        };
        self.ep_mut().expectations = vec![Arc::new(e)];
        self.event(
            "met",
            &res.concept_id,
            "x11.windows",
            &format!(
                "{} covers {:.0}% of the {}: {} half of it at ({},{}) {}x{}",
                src.title,
                best_ratio * 100.0,
                res.concept_name,
                best_side,
                best_geom.actual.x0,
                best_geom.actual.y0,
                best_geom.actual.w(),
                best_geom.actual.h()
            ),
        );
        let msg = format!(
            "{}: {} covers {:.0}% of the {} ({} half at {},{}, {}x{})",
            ep_request(self),
            src.title,
            best_ratio * 100.0,
            res.concept_name,
            best_side,
            best_geom.actual.x0,
            best_geom.actual.y0,
            best_geom.actual.w(),
            best_geom.actual.h()
        );
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Maximizes a window through the window manager by its id: the way used
    /// when the window's own maximize button cannot be read on screen (a small
    /// window whose header shows no button, a phantom button from another
    /// window over the same band).
    ///
    /// Go: `maximizeWindowByID`.
    pub fn maximize_window_by_id(&mut self, ctx: &Ctx, id: u32) -> bool {
        if self.deps.actuator.is_none() || id == 0 {
            return false;
        }
        self.event(
            "act",
            C_WINDOW,
            "x11.windows",
            &format!("maximize the window (id {}) through the window manager", id),
        );
        let act = self.deps.actuator.clone().expect("checked");
        if act
            .run_sync(ctx, &format!("wmctrl -i -r 0x{id:x} -b add,maximized_vert,maximized_horz"))
            .is_err()
        {
            return false;
        }
        let deadline = scaled_deadline(Duration::from_secs(3));
        while Utc::now() < deadline {
            if ctx.is_done() {
                return false;
            }
            sleep_ctx(ctx, Duration::from_millis(120));
            let Some(obs) = self.observe(ctx, false) else {
                continue;
            };
            for w in x11_windows_of(&obs) {
                if w.id == id && w.maximized {
                    return true;
                }
            }
        }
        false
    }

    /// Maximizes a window along one axis only: the window keeps its other
    /// dimension and position, takes the work area's height (vertical) or width
    /// (horizontal), and is verified to span it without being maximized on the
    /// other axis.
    ///
    /// Go: `maximizeWindowAxis`.
    pub fn maximize_window_axis(&mut self, ctx: &Ctx, res: &Resolution, axis: &str) -> anyhow::Result<()> {
        if self.deps.actuator.is_none() {
            let e = self.fail(ctx, "no actuator to maximize a window");
            return Err(e);
        }
        let Some(obs) = self.observe(ctx, true) else {
            if ctx.is_done() {
                return Err(self.cancel(ctx));
            }
            let e = self.fail(ctx, "the screen could not be read");
            return Err(e);
        };
        let mut work = desktop_work_area(&obs);
        if work.is_empty() {
            work = Rect::new(0, 0, obs.w, obs.h);
        }
        let mut win: Option<X11Window> = None;
        for pid in [res.act_on.as_str(), res.concept_id.as_str()] {
            if !pid.is_empty() && self.s.graph().is_a(pid, "program") {
                if let Some(w) = self.window_for_program(&obs, pid) {
                    win = Some(w);
                    break;
                }
            }
        }
        if win.is_none() {
            for w in x11_windows_of(&obs) {
                if w.active && w.app() && !w.minimized && w.width > 40 && w.height > 40 {
                    win = Some(w);
                    break;
                }
            }
        }
        if win.is_none() {
            let mut ws = visible_app_windows(&obs);
            if !ws.is_empty() {
                ws.sort_by(|a, b| b.stack_rank.cmp(&a.stack_rank));
                win = Some(ws[0].clone());
            }
        }
        let Some(win) = win else {
            let e = self.fail(ctx, &format!("no window on screen to maximize {}", axis));
            return Err(e);
        };
        let cur = win.rect();
        let target = if axis == "horizontal" {
            clamp_into(Rect::new(work.x0, cur.y0, work.x1, cur.y1), work, true)
        } else {
            clamp_into(Rect::new(cur.x0, work.y0, cur.x1, work.y1), work, true)
        };
        // The one axis is a plain geometry change through the window manager (a
        // fully maximized window is un-maximized first): the other axis keeps
        // its size, and the window is not left maximized.
        let g = match self.apply_window_geometry(ctx, &obs, win.id, target, res) {
            Ok(g) => g,
            Err(err) => {
                let e = self.fail(ctx, &format!("could not maximize the window {}: {}", axis, err));
                return Err(e);
            }
        };
        let after = self.observe(ctx, true);
        let Some(nw) = after.as_ref().and_then(|a| x11_window_in_obs(a, win.id)) else {
            let e = self.fail(
                ctx,
                &format!("the window is no longer listed by the window manager after maximizing it {}", axis),
            );
            return Err(e);
        };
        let ar = nw.rect();
        let mut ok;
        let mut detail;
        if axis == "horizontal" {
            ok = abs64(ar.w() - work.w()) <= 24.max(work.w() / 20) && abs64(ar.h() - cur.h()) <= 24;
            detail = format!("{}x{} (work area width {}, height kept {})", ar.w(), ar.h(), work.w(), cur.h());
        } else {
            ok = abs64(ar.h() - work.h()) <= 24.max(work.h() / 20) && abs64(ar.w() - cur.w()) <= 24;
            detail = format!("{}x{} (work area height {}, width kept {})", ar.w(), ar.h(), work.h(), cur.w());
        }
        if ok && !inside_work(ar, work) {
            ok = false;
            detail += " — not whole inside the work area";
        }
        if nw.maximized || nw.fullscreen {
            ok = false;
            detail += " — still reported maximized";
        }
        if !ok {
            let e = self.fail(ctx, &format!("the window did not maximize {}: it is {}", axis, detail));
            return Err(e);
        }
        let e = ExpectationState {
            concept_id: C_WINDOW.to_string(),
            concept_name: format!("{} maximized {} ({})", res.concept_name, axis, detail),
            relation: "at-rect".to_string(),
            rect: g.actual,
            window_id: win.id,
            match_size: true,
            inside_work: true,
            status: "met".to_string(),
            posterior: 1.0,
            ..Default::default()
        };
        let name = e.concept_name.clone();
        self.ep_mut().expectations = vec![Arc::new(e)];
        self.event_nums("met", &res.act_on, "x11.windows", &name, &[0, 0, 0]);
        let msg = format!("{}: the {} window is maximized {} — {}", ep_request(self), res.concept_name, axis, detail);
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Picks the window a window-level request acts on: a program's own window
    /// when the request names a program, else the active application window,
    /// else a maximized one (for a restore), else the topmost.
    ///
    /// Go: `targetWindow`.
    pub fn target_window(&self, obs: &Observation, res: &Resolution, act_on: &str, prefer_maximized: bool) -> Option<X11Window> {
        for pid in [act_on, res.concept_id.as_str(), res.act_on.as_str()] {
            if pid.is_empty() || pid == C_WINDOW || pid == "desktop.window" || pid == "display" {
                continue;
            }
            if self.s.graph().is_a(pid, "program") {
                // A program's window is what the request is about: when none is
                // on screen the caller falls back to the minimized-window path.
                return self.window_for_program(obs, pid);
            }
        }
        let mut ws = visible_app_windows(obs);
        if ws.is_empty() {
            return None;
        }
        for w in &ws {
            if w.active {
                return Some(w.clone());
            }
        }
        if prefer_maximized {
            for w in &ws {
                if w.maximized || w.fullscreen || w.shaded {
                    return Some(w.clone());
                }
            }
        }
        ws.sort_by(|a, b| b.stack_rank.cmp(&a.stack_rank));
        ws.first().cloned()
    }

    /// Maximizes the window a request names through the window manager: a
    /// window that already fills the screen is left alone ("already maximized")
    /// — clicking its maximize button would toggle it back to its old size —
    /// and any other is maximized by id and confirmed. It reports
    /// `handled=false` when there is no window to act on (so the
    /// click-the-button way still applies where the window manager is absent).
    ///
    /// Go: `maximizeWindowTarget` (returns `(bool, error)`).
    pub fn maximize_window_target(&mut self, ctx: &Ctx, res: &Resolution, act_on: &str) -> (bool, anyhow::Result<()>) {
        if self.deps.actuator.is_none() {
            return (false, Ok(()));
        }
        let Some(obs) = self.observe(ctx, true) else {
            return (false, Ok(()));
        };
        let Some(mut w) = self.target_window(&obs, res, act_on, false) else {
            return (false, Ok(()));
        };
        if w.maximized {
            self.event(
                "judge",
                C_WINDOW,
                "x11.windows",
                &format!("the window (id {}) is already maximized: nothing to do", w.id),
            );
            let msg = format!("{}: the window is already maximized ({}x{})", ep_request(self), w.width, w.height);
            return (true, self.finish(STATUS_COMPLETED, &msg));
        }
        if w.shaded || w.minimized {
            return (false, Ok(()));
        }
        if !self.maximize_window_by_id(ctx, w.id) {
            return (false, Ok(()));
        }
        let after = self.observe(ctx, true);
        if let Some(a) = &after {
            if let Some(nw) = x11_window_in_obs(a, w.id) {
                w = nw;
            }
        }
        self.event(
            "met",
            C_WINDOW,
            "x11.windows",
            &format!("the window is maximized ({}x{} at {},{})", w.width, w.height, w.x, w.y),
        );
        let msg = format!(
            "{}: the window is maximized ({}x{} at {},{})",
            ep_request(self),
            w.width,
            w.height,
            w.x,
            w.y
        );
        (true, self.finish(STATUS_COMPLETED, &msg))
    }

    /// Un-maximizes (or unshades) the window a request names through the window
    /// manager: the toggle a maximise button would do, done exactly and
    /// confirmed from the window manager's state. It reports `handled=false`
    /// when there is no such window (a minimized program's window is the
    /// minimized-window path's; a synthetic screen has no window manager).
    ///
    /// Go: `restoreWindowTarget` (returns `(bool, error)`).
    pub fn restore_window_target(&mut self, ctx: &Ctx, res: &Resolution, act_on: &str) -> (bool, anyhow::Result<()>) {
        if self.deps.actuator.is_none() {
            return (false, Ok(()));
        }
        let Some(obs) = self.observe(ctx, true) else {
            return (false, Ok(()));
        };
        let Some(w) = self.target_window(&obs, res, act_on, true) else {
            return (false, Ok(()));
        };
        if w.shaded {
            self.event(
                "act",
                C_WINDOW,
                "x11.windows",
                &format!("unshade the window (id {}) through the window manager", w.id),
            );
            let act = self.deps.actuator.clone().expect("checked");
            let _ = act.run_sync(ctx, &format!("wmctrl -i -r 0x{:x} -b remove,shaded 2>/dev/null", w.id));
            sleep_ctx(ctx, Duration::from_millis(200));
            if let Some(after) = self.observe(ctx, false) {
                if let Some(nw) = x11_window_in_obs(&after, w.id) {
                    if !nw.shaded {
                        let msg = format!("{}: the window is no longer rolled up ({}x{})", ep_request(self), nw.width, nw.height);
                        return (true, self.finish(STATUS_COMPLETED, &msg));
                    }
                }
            }
        }
        if w.maximized || w.fullscreen {
            self.event(
                "act",
                C_WINDOW,
                "x11.windows",
                &format!(
                    "restore the window (id {}): its maximized state is removed through the window manager",
                    w.id
                ),
            );
            let act = self.deps.actuator.clone().expect("checked");
            if act.run_sync(ctx, &unmaximize_command(w.id, w.fullscreen)).is_err() {
                return (false, Ok(()));
            }
            let deadline = scaled_deadline(Duration::from_secs(3));
            while Utc::now() < deadline {
                if ctx.is_done() {
                    return (true, Err(self.cancel(ctx)));
                }
                sleep_ctx(ctx, Duration::from_millis(120));
                let Some(o) = self.observe(ctx, false) else {
                    continue;
                };
                let Some(nw) = x11_window_in_obs(&o, w.id) else {
                    break;
                };
                if !nw.maximized && !nw.fullscreen && !nw.shaded {
                    self.event(
                        "met",
                        C_WINDOW,
                        "x11.windows",
                        &format!(
                            "the window is restored: no longer maximized ({}x{} at {},{})",
                            nw.width, nw.height, nw.x, nw.y
                        ),
                    );
                    let msg = format!(
                        "{}: the window is restored — no longer maximized ({}x{} at {},{})",
                        ep_request(self),
                        nw.width,
                        nw.height,
                        nw.x,
                        nw.y
                    );
                    return (true, self.finish(STATUS_COMPLETED, &msg));
                }
            }
            let e = self.fail(
                ctx,
                &format!(
                    "the window (id {}) is still reported maximized by the window manager after asking it to restore",
                    w.id
                ),
            );
            return (true, Err(e));
        }
        // Not maximized, not shaded: nothing to restore.
        let msg = format!("{}: the window is not maximized — nothing to restore", ep_request(self));
        (true, self.finish(STATUS_COMPLETED, &msg))
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn res_with(action: &str, pairs: &[(&str, Value)]) -> Resolution {
        let mut params: HashMap<String, Value> = HashMap::new();
        for (k, v) in pairs {
            params.insert((*k).to_string(), v.clone());
        }
        Resolution { action_id: action.to_string(), params, ..Default::default() }
    }

    /// Every corner, edge and the centre keeps the window whole inside the
    /// work area; a move never changes the size.
    ///
    /// Go: `TestPlaceTargetCornerStaysInsideWorkArea` (windowgeom_test.go).
    #[test]
    fn place_target_corner_stays_inside_work_area() {
        let work = Rect::new(0, 27, 1920, 1032);
        let cur = Rect::new(700, 400, 1100, 700); // 400x300
        let res = res_with("act.move", &[("corner", json!("bottom-left"))]);
        let got = place_target(&res, &Plan::default(), cur, work).expect("placeTarget");
        assert!(got.w() == cur.w() && got.h() == cur.h(), "move changed the size: {}", fmt_rect(got));
        assert!(
            got.x0 >= work.x0 && got.y0 >= work.y0 && got.x1 <= work.x1 && got.y1 <= work.y1,
            "bottom-left window {} is not whole inside the work area {}",
            fmt_rect(got),
            fmt_rect(work)
        );
        assert!(
            got.x0 <= work.x0 + 40 && got.y1 >= work.y1 - 40,
            "bottom-left window {} is not near the bottom-left of {}",
            fmt_rect(got),
            fmt_rect(work)
        );
        // Every corner, edge and the centre keeps the window whole in the work
        // area.
        for corner in [
            "top-left", "top-right", "bottom-right", "center", "left-center", "right-center", "top-center",
            "bottom-center",
        ] {
            let res = res_with("act.move", &[("corner", json!(corner))]);
            match place_target(&res, &Plan::default(), cur, work) {
                Err(_) => continue,
                Ok(got) => {
                    assert!(
                        got.x0 >= work.x0 && got.y0 >= work.y0 && got.x1 <= work.x1 && got.y1 <= work.y1,
                        "corner {corner} put the window at {} outside the work area {}",
                        fmt_rect(got),
                        fmt_rect(work)
                    );
                }
            }
        }
    }

    /// A window too big for the work area is clamped: the margin cannot push it
    /// past the work area.
    ///
    /// Go: `TestPlaceTargetClampsOversizedWindow` (windowgeom_test.go).
    #[test]
    fn place_target_clamps_oversized_window() {
        let work = Rect::new(0, 27, 1920, 1032);
        let cur = Rect::new(100, 100, 1900, 1000); // 1800x900
        let res = res_with("act.move", &[("corner", json!("bottom-right"))]);
        let got = place_target(&res, &Plan::default(), cur, work).expect("placeTarget");
        assert!(
            got.x1 <= work.x1 && got.y1 <= work.y1,
            "window {} overflows the work area {}",
            fmt_rect(got),
            fmt_rect(work)
        );
    }

    /// Centering, resizing, one-axis maximize and tiling from the same frame.
    ///
    /// Go: `TestPlaceTargetCenterAndResize` (windowgeom_test.go).
    #[test]
    fn place_target_center_and_resize() {
        let work = Rect::new(0, 27, 1920, 1032);
        let cur = Rect::new(100, 100, 500, 400); // 400x300
        let plan_corner = Plan {
            params: HashMap::from([("corner".to_string(), json!("center"))]),
            ..Default::default()
        };
        let got = place_target(
            &res_with("act.center", &[("where", json!("center"))]),
            &plan_corner,
            cur,
            work,
        )
        .expect("center");
        assert!(abs64(got.w() - 400) <= 1 && abs64(got.h() - 300) <= 1, "centering changed the size: {}", fmt_rect(got));
        let (wx, wy) = (work.x0 + (work.w() - 400) / 2, work.y0 + (work.h() - 300) / 2);
        assert!(abs64(got.x0 - wx) <= 2 && abs64(got.y0 - wy) <= 2, "centered at {} want ({wx},{wy})", fmt_rect(got));
        for corner in [
            "top-left", "top-right", "bottom-left", "bottom-right", "center", "top-center", "bottom-center",
            "left-center", "right-center",
        ] {
            let got = place_target(&res_with("act.move", &[("corner", json!(corner))]), &Plan::default(), cur, work)
                .expect(corner);
            assert!(
                got.x0 >= work.x0 && got.y0 >= work.y0 && got.x1 <= work.x1 && got.y1 <= work.y1,
                "{corner} placed the window at {} outside the work area {}",
                fmt_rect(got),
                fmt_rect(work)
            );
        }
        // resize to 100x100: the size asked, at the same place
        let plan_grab = Plan {
            params: HashMap::from([("grab".to_string(), json!("bottom-right"))]),
            ..Default::default()
        };
        let got = place_target(
            &res_with("act.resize", &[("width", json!(100)), ("height", json!(100))]),
            &plan_grab,
            cur,
            work,
        )
        .expect("resize");
        assert!(got.w() == 100 && got.h() == 100, "resize target {}, want 100x100", fmt_rect(got));
        // one-axis maximize: vertical keeps the width, horizontal keeps the height
        let got = place_target(&res_with("act.maximize", &[("axis", json!("vertical"))]), &Plan::default(), cur, work)
            .expect("vertical maximize");
        assert!(
            got.w() == 400 && got.h() == work.h() && got.y0 == work.y0,
            "vertical maximize target {}",
            fmt_rect(got)
        );
        let got = place_target(&res_with("act.maximize", &[("axis", json!("horizontal"))]), &Plan::default(), cur, work)
            .expect("horizontal maximize");
        assert!(
            got.h() == 300 && got.w() == work.w() && got.x0 == work.x0,
            "horizontal maximize target {}",
            fmt_rect(got)
        );
        // tiling: the two halves of the work area, not overlapping
        let left = place_target(&res_with("act.tile", &[("side", json!("left"))]), &Plan::default(), cur, work)
            .expect("tile left");
        let right = place_target(&res_with("act.tile", &[("side", json!("right"))]), &Plan::default(), cur, work)
            .expect("tile right");
        assert!(
            left.x0 == work.x0 && right.x1 == work.x1 && left.x1 == right.x0 && left.w() == work.w() / 2,
            "tile halves {} / {} do not split the work area {}",
            fmt_rect(left),
            fmt_rect(right),
            fmt_rect(work)
        );
        assert!(!left.overlaps(&right), "tile halves overlap");
    }

    /// The columns of a tiling of three or more and the word naming a half.
    ///
    /// Go: `TestColumnRectsAndPlaceWords` (r3ah_fixes_test.go).
    #[test]
    fn column_rects_and_place_words() {
        let work = Rect::new(0, 27, 1920, 1080);
        let (a, b, c) = (column_rect(work, 0, 3), column_rect(work, 1, 3), column_rect(work, 2, 3));
        assert!(
            a.w() == 640 && b.w() == 640 && c.w() == 640 && a.x0 == 0 && b.x0 == 640 && c.x0 == 1280,
            "columns = {} {} {}; want three 640-wide columns",
            fmt_rect(a),
            fmt_rect(b),
            fmt_rect(c)
        );
        assert!(a.y0 == 27 && c.y1 == 1080, "columns must span the work area's height: {}", fmt_rect(a));
        assert!(!a.overlaps(&b) && !b.overlaps(&c), "the columns overlap");
        assert_eq!(column_rect(work, 0, 1), work, "one column is the work area");
        for (side, want) in [("left", "left half"), ("right", "right half"), ("column 2 of 3", "column 2 of 3")] {
            assert_eq!(place_word(side), want, "placeWord({side:?})");
        }
    }

    /// An override-redirect menu popup in the X server's window tree is an open
    /// menu surface, clamped to the screen.
    ///
    /// Go: `TestPopupMenuRectsFromTheX11Tree` (r3q_fixes_test.go).
    #[test]
    fn popup_menu_rects_from_the_x11_tree() {
        let snap = r#"{"windows":[
            {"id":1,"title":"xfce4-panel","class":"Xfce4-panel","type":"dock","x":0,"y":0,"width":1920,"height":27,"overrideRedirect":false},
            {"id":2,"title":"xfce4-panel","class":"Xfce4-panel","type":"popup_menu","x":-6,"y":22,"width":185,"height":274,"overrideRedirect":true},
            {"id":3,"title":"The FreeBSD Project - Chromium","class":"Chromium-browser","type":"normal","x":0,"y":27,"width":1920,"height":1053,"overrideRedirect":false}
        ]}"#;
        let rects = popup_menu_rects(snap, 1920, 1080);
        assert_eq!(rects.len(), 1, "popup menus = {rects:?}, want the one menu popup");
        let got = rects[0];
        assert!(got.w() == 179 && got.h() == 274, "popup rect = {} want 179x274", fmt_rect(got));
        assert!(popup_menu_rects(r#"{"windows":[]}"#, 1920, 1080).is_empty());
    }

    /// The window manager's own `_NET_WORKAREA` is used when published: it
    /// already has the desktop's panels/struts excluded, and a placement stays
    /// inside it.
    ///
    /// Go: `TestWorkAreaPrefersTheWindowManagersOwn` (windowgeom_test.go).
    #[test]
    fn work_area_prefers_the_window_managers_own() {
        let obs = Observation::new_with_pix(0, None, None, Vec::new(), 1920, 1080, false);
        obs.set_windows(r#"{"workArea":{"x":0,"y":40,"width":1920,"height":980},"windows":[]}"#);
        let work = desktop_work_area(&obs);
        assert_eq!(work, Rect::new(0, 40, 1920, 1020), "the window manager's own work area");
        let cur = Rect::new(300, 300, 700, 600);
        let got = place_target(
            &res_with("act.move", &[("corner", json!("bottom-left"))]),
            &Plan::default(),
            cur,
            work,
        )
        .expect("placeTarget");
        assert!(
            got.y1 <= work.y1 && got.x0 >= work.x0 && got.y0 >= work.y0,
            "window {} placed outside the window manager's work area {}",
            fmt_rect(got),
            fmt_rect(work)
        );
    }

    /// Panels/docks cut the work area when the window manager publishes no work
    /// area: the dock window of its own list for the taskbar, a pixel panel for
    /// the top bar; an area too small falls back to the whole screen.
    ///
    /// Go: `TestWorkAreaExcludesPanels` (windowgeom_test.go).
    #[test]
    fn work_area_excludes_panels() {
        let obs = Observation::new_with_pix(0, None, None, Vec::new(), 1920, 1080, false);
        obs.set_windows(
            r#"{"windows":[
                {"id":1,"title":"Browser","class":"firefox","instance":"Navigator","type":"normal","x":200,"y":120,"width":1000,"height":680},
                {"id":90000,"title":"panel","class":"panel","instance":"panel","type":"dock","x":0,"y":1032,"width":1920,"height":48}
            ]}"#,
        );
        let mut panel = Evidence::new("desktop.panel", "pixel.panel", 0.9, Rect::new(0, 0, 1920, 27));
        panel.set_detail("static", true);
        obs.add(panel);
        let work = desktop_work_area(&obs);
        assert!(
            work.x0 == 0 && (26..=27).contains(&work.y0) && work.x1 == 1920 && (1028..=1032).contains(&work.y1),
            "work area = {}, want the screen minus the 27px top panel and the 48px bottom taskbar",
            fmt_rect(work)
        );
        // A work area too small (panels everywhere) is the whole screen.
        let obs = Observation::new_with_pix(0, None, None, Vec::new(), 1920, 1080, false);
        let mut big = Evidence::new("desktop.panel", "pixel.panel", 0.9, Rect::new(0, 0, 1920, 1080));
        big.set_detail("static", true);
        obs.add(big);
        assert_eq!(desktop_work_area(&obs), Rect::new(0, 0, 1920, 1080));
    }

    /// "move the left calculator window to the right side, where entropy is
    /// low": the free-place condition is read from the request, and the window
    /// lands in the free part of the right half, not on the calculator that is
    /// already there.
    ///
    /// Go: `TestPlacementWhereEntropyLowPicksFreeRightSide` (r4c_fixes_test.go).
    #[test]
    fn placement_where_entropy_low_picks_free_right_side() {
        let text = "move the left calculator window to the right side, where entropy is low";
        assert_eq!(clauses(text).len(), 1, "one clause with its placement condition");
        let g = seed_graph();
        let res = resolve_local(&g, text).expect("resolves");
        assert_eq!(res.params.get("free"), Some(&Value::Bool(true)), "free=true for the entropy-low condition");
        assert_eq!(res.params.get("where").and_then(|v| v.as_str()), Some("left"), "where=left");
        assert!(
            res.action_id == "act.move"
                && (res.act_on == "desktop.calculator" || res.concept_id == "desktop.calculator"),
            "resolved to {} on {}/{}",
            res.action_id,
            res.concept_id,
            res.act_on
        );
        // Two calculators on the desktop: the right one fills the top of the
        // right half, the rest of the right half (and the desktop) is empty.
        let right = Rect::new(960, 27, 1920, 500);
        let (w, h) = (1920, 1080);
        let mut pix = vec![Rgb::new(236, 236, 236); (w * h) as usize];
        for y in right.y0..right.y1 {
            for x in right.x0..right.x1 {
                pix[(y * w + x) as usize] = Rgb::new(200, 200, 200);
            }
        }
        let obs = Observation::new_with_pix(0, None, None, pix, w, h, false);
        obs.set_windows(
            r#"{"windows":[
                {"id":1,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":960,"y":27,"width":960,"height":473},
                {"id":2,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":10,"y":85,"width":940,"height":950}
            ]}"#,
        );
        let work = desktop_work_area(&obs);
        let plan = Plan { goal: "act.move".into(), primitive: "act.drag".into(), ..Default::default() };
        let cur = Rect::new(10, 85, 260, 385); // the left calculator, moved right
        let got = place_target_free(&res, &plan, cur, work, &obs, 2).expect("placeTargetFree");
        assert!(
            got.x0 >= work.x0 + work.w() / 2,
            "placed at {}, not in the right side of the work area {}",
            fmt_rect(got),
            fmt_rect(work)
        );
        assert!(
            !got.overlaps(&right),
            "placed {} on top of the right calculator {} (entropy-low placement must pick the free part)",
            fmt_rect(got),
            fmt_rect(right)
        );
    }
}
