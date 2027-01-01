//! Port of `backend/internal/execution-engine/concept-space/v1/calculator.go`.
//!
//! The calculator's own parts: its display — the upper part of its window,
//! above the number pad — is where its state shows. The concept space says
//! where it is (`desktop.calculator` has-part `calc.display`, rel.top, the
//! upper share of the window, above the number pad); this prober proposes it
//! there on every calculator the window manager names.

use serde_json::Value;

use crate::*;

/// Proposes the calculator's display where the concept space puts it: the
/// upper part of a calculator's window, above its number pad.
pub struct CalculatorPartsProber;

impl Prober for CalculatorPartsProber {
    fn id(&self) -> &str {
        "pixel.calculator-parts"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn needs(&self) -> Vec<String> {
        vec!["desktop.calculator".to_string()]
    }

    fn desc(&self) -> &str {
        "Proposes the calculator's display where the concept space puts it: the upper part of a calculator's window, above its number pad."
    }

    fn probe(
        &self,
        _ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let Some(space) = scope.space.clone() else {
            return Ok(Vec::new());
        };
        // What the concept space says of the display: which share of the
        // calculator it is (when the pad is not made out yet).
        let mut share = 0.45f64;
        for e in space.graph().out("desktop.calculator", REL_HAS_PART) {
            if e.to == "calc.display" {
                let v = e.meta_float("share");
                if v > 0.1 && v < 0.9 {
                    share = v;
                }
            }
        }
        let mut out: Vec<Evidence> = Vec::new();
        let mut seen: std::collections::HashSet<Rect> = std::collections::HashSet::new();
        for c in obs.evidence("desktop.calculator") {
            if c.conf < 0.5 || c.rect.area() < 200 * 150 || seen.contains(&c.rect) {
                continue;
            }
            let mut win = c.rect;
            // The window as the window manager bounds it, when it lists one here.
            for w in x11_windows_of(obs) {
                if w.app() && w.rect().iou(&win) > 0.6 {
                    win = w.rect();
                    break;
                }
            }
            let header = 34;
            let mut pad = Rect::default();
            let mut n = 0;
            for d in 0..=9 {
                for b in obs.evidence(&format!("desktop.button-digit-{d}")) {
                    if win.contains_rect(&b.rect) {
                        if n == 0 {
                            pad = b.rect;
                        } else {
                            pad = Rect::new(
                                pad.x0.min(b.rect.x0),
                                pad.y0.min(b.rect.y0),
                                pad.x1.max(b.rect.x1),
                                pad.y1.max(b.rect.y1),
                            );
                        }
                        n += 1;
                    }
                }
            }
            // The menu bar (File, Edit, View…) is a row of small labels just
            // under the header: it is the window's menu bar, and the display is
            // below it. The reader reads the row either as one label ("File
            // Edit View Calculator Help") or as one per menu: a row is the menu
            // bar when it holds several labels or one wide one. Only the row
            // right under the header counts: in a tall (resized) window the
            // memory row's MS, MR, M+ lie within the window's upper quarter
            // too, and they are keys.
            let mut top = win.y0 + header;
            let mut menu_labels: Vec<Rect> = Vec::new();
            let mut menu_words = 0;
            for l in obs.evidence("desktop.label") {
                // The row of menu names is taken inside the window: a label the
                // reader merged across a neighboring window's menu row (two
                // windows side by side) still marks this window's menu bar.
                let lr = l.rect.intersection(&win);
                if l.rect.h() > 16 || lr.is_empty() || lr.h() > 16 || lr.w() < 10 {
                    continue;
                }
                if l.rect.y0 >= win.y0 + header - 4 && l.rect.y1 <= win.y0 + header + 40 {
                    menu_labels.push(lr);
                    menu_words += count_menu_words(&l.detail_string("text"));
                }
            }
            let now = chrono::Utc::now();
            if !menu_labels.is_empty() {
                let mut mb = menu_labels[0];
                for lr in &menu_labels[1..] {
                    mb = Rect::new(
                        mb.x0.min(lr.x0),
                        mb.y0.min(lr.y0),
                        mb.x1.max(lr.x1),
                        mb.y1.max(lr.y1),
                    );
                }
                // A row is the menu bar when it holds several labels or one
                // wide one (a row read as one label, or as one per menu), or
                // when its words are menu names ("File Edit View Calculator
                // Help" on a window so wide that the row is under 40% of it).
                if menu_labels.len() >= 3 || mb.w() >= win.w() * 40 / 100 || menu_words >= 2 {
                    let bar = Rect::new(win.x0 + 2, mb.y0 - 5, win.x1 - 2, mb.y1 + 5)
                        .clamp(obs.w, obs.h);
                    let mut e = Evidence::new("ui.menu-bar", self.id(), 0.85, bar);
                    e.at = now;
                    e.details = detail_map(vec![
                        ("static", Value::Bool(true)),
                        ("shape", Value::String("rectangle".into())),
                        ("shapeConf", serde_json::json!(0.7)),
                        ("contentRect", rect_details(&mb)),
                        (
                            "note",
                            Value::String("a row of menu names under the window's header".into()),
                        ),
                        ("via", Value::String("desktop.window".into())),
                    ]);
                    out.push(e);
                    top = top.max(mb.y1 + 4);
                }
            }
            let mut bottom = win.y0 + header + (win.h() as f64 * share) as i32;
            if bottom <= top + 20 {
                bottom = win.y1.min(top + (win.h() as f64 * share) as i32);
            }
            let mut conf = 0.7f64;
            let mut note = "the calculator's upper part under its menu bar (the share the concept space gives it)".to_string();
            if n >= 3 && pad.y0 - 6 > top + 20 {
                bottom = pad.y0 - 6;
                conf = 0.9;
                note = "under the menu bar, above the number pad, as the concept space places it".into();
            }
            // The display is the light box under the menu bar: its rows are
            // light (the digits on it are ink), down to the box's border line
            // or to the first label of the toolbar below it.
            let mut box_ = Rect::new(win.x0 + 6, top, win.x1 - 6, win.y1.min(bottom)).clamp(obs.w, obs.h);
            // A display is lighter than the window's body (galculator's white
            // display on its light-grey body). The first band of rows under
            // the header that is mostly lighter than the body is the display
            // box — also when the menu row above it was not read as a label
            // (small grey menu words on a wide window), where the body's own
            // colour reads as "light" as the display does. The band stops at
            // the box's border or at the first key below it.
            let mut found = false;
            let body_r = Rect::new(
                win.x0 + win.w() / 4,
                win.y0 + win.h() / 2,
                win.x1 - win.w() / 4,
                win.y1 - win.h() / 16,
            )
            .clamp(obs.w, obs.h);
            let body = px.rect_estimate(body_r, 48, 16).color;
            if (body.r as i32 + body.g as i32 + body.b as i32) >= 450 {
                let body_sum = body.r as i32 + body.g as i32 + body.b as i32;
                let lighter = |x: i32, y: i32| -> bool {
                    let c = px.at(x, y);
                    (c.r as i32 + c.g as i32 + c.b as i32) >= body_sum + 12
                };
                let light_row = |y: i32| -> bool {
                    let mut n = 0;
                    let mut ok = 0;
                    let mut x = win.x0 + 8;
                    while x < win.x1 - 8 {
                        n += 1;
                        if lighter(x, y) {
                            ok += 1;
                        }
                        x += 6;
                    }
                    ok * 10 >= n * 6
                };
                let mut y0: i32 = -1;
                let start = (win.y0 + header - 8).max(win.y0);
                for y in start..(win.y1 - 20).min(box_.y1) {
                    if light_row(y) {
                        y0 = y;
                        break;
                    }
                }
                if y0 >= 0 {
                    let mut y1 = y0;
                    let mut y = y0;
                    while y < win.y1 - 4 && light_row(y) {
                        y1 = y + 1;
                        y += 1;
                    }
                    if y1 - y0 >= 20 {
                        // The box's sides on a row just inside it, above the
                        // digits (which sit lower in the box).
                        let yy = y0 + 3.min((y1 - y0) / 5);
                        let mut x0 = win.x1;
                        let mut x1 = win.x0;
                        for x in win.x0 + 2..win.x1 - 2 {
                            if lighter(x, yy) {
                                x0 = x0.min(x);
                                x1 = x1.max(x + 1);
                            }
                        }
                        if x1 - x0 >= 60 {
                            box_ = Rect::new(x0, y0, x1, y1).clamp(obs.w, obs.h);
                            found = true;
                            conf = conf.max(0.85);
                            note = "the light display box under the header (lighter than the window's body)"
                                .into();
                        }
                    }
                }
            }
            if !found {
                let sample = Rect::new(box_.x0 + 8, box_.y0 + 2, box_.x1 - 8, box_.y1.min(box_.y0 + 40));
                let bg = px.rect_estimate(sample, 32, 32).color;
                let row_light = |y: i32| -> bool {
                    let mut n = 0;
                    let mut ok = 0;
                    let mut x = box_.x0 + 4;
                    while x < box_.x1 - 4 {
                        n += 1;
                        if dist(px.at(x, y), bg) <= 22 {
                            ok += 1;
                        }
                        x += 2;
                    }
                    ok * 100 >= n * 55
                };
                let mut end = box_.y0;
                for y in box_.y0..box_.y1 {
                    if row_light(y) {
                        end = y + 1;
                        continue;
                    }
                    if end - box_.y0 >= 20 {
                        break; // a border line or the toolbar under the display
                    }
                    end = y + 1;
                }
                for l in obs.evidence("desktop.label") {
                    if l.rect.y0 > box_.y0 + 20
                        && l.rect.y0 < end
                        && win.contains_rect(&l.rect)
                        && l.rect.h() <= 13
                    {
                        end = end.min(l.rect.y0 - 3); // the toolbar's first label
                    }
                }
                if end - box_.y0 >= 24 {
                    box_.y1 = end;
                }
                let inner = light_box_within(
                    px,
                    Rect::new(box_.x0, box_.y0, box_.x1, box_.y1.min(box_.y0 + 16)),
                );
                if inner.w() >= 60 {
                    box_.x0 = inner.x0;
                    box_.x1 = inner.x1;
                }
            }
            if box_.w() < 60 || box_.h() < 24 || seen.contains(&box_) {
                continue;
            }
            seen.insert(box_);
            seen.insert(c.rect);
            // The display is the light box the digits sit in, inside that part.
            if !found {
                let inner = light_box_within(px, box_);
                if inner.w() >= 60 && inner.h() >= 20 {
                    box_ = inner;
                }
            }
            // The number pad is the rest of the window below the display:
            // where digits are what the keys show (above it, the menu and the
            // toolbar show letters).
            let pad_box = Rect::new(
                win.x0 + 6,
                (win.y1 - 20).min(box_.y1 + 4),
                win.x1 - 6,
                win.y1 - 6,
            )
            .clamp(obs.w, obs.h);
            if pad_box.h() >= 24 {
                let mut e = Evidence::new("desktop.number-pad", self.id(), 0.8, pad_box);
                e.at = now;
                e.details = detail_map(vec![
                    ("static", Value::Bool(true)),
                    ("shape", Value::String("rectangle".into())),
                    ("shapeConf", serde_json::json!(0.7)),
                    ("contentRect", rect_details(&pad_box)),
                    (
                        "note",
                        Value::String("the calculator's part below its display: the keys".into()),
                    ),
                ]);
                out.push(e);
            }
            let mut e = Evidence::new("calc.display", self.id(), conf, box_);
            e.at = now;
            e.details = detail_map(vec![
                ("static", Value::Bool(true)),
                ("shape", Value::String("rectangle".into())),
                ("shapeConf", serde_json::json!(0.8)),
                ("contentRect", rect_details(&box_)),
                ("note", Value::String(note)),
                ("via", Value::String("desktop.calculator".into())),
            ]);
            out.push(e);
        }
        out.sort_by(|a, b| b.conf.partial_cmp(&a.conf).unwrap_or(std::cmp::Ordering::Equal));
        Ok(out)
    }
}

/// A details map from key/value pairs.
pub(crate) fn detail_map(pairs: Vec<(&str, Value)>) -> std::collections::HashMap<String, Value> {
    let mut m = std::collections::HashMap::new();
    for (k, v) in pairs {
        m.insert(k.to_string(), v);
    }
    m
}

/// A rectangle as the JSON `contentRect` detail.
pub(crate) fn rect_details(r: &Rect) -> Value {
    serde_json::json!({"x0": r.x0, "y0": r.y0, "x1": r.x1, "y1": r.y1})
}

/// Counts the menu names a label's text holds (the usual menu bar words of a
/// program's window).
pub(crate) fn count_menu_words(text: &str) -> i32 {
    let mut n = 0;
    let low = text.to_lowercase();
    for w in [
        "file",
        "edit",
        "view",
        "help",
        "calculator",
        "options",
        "settings",
        "window",
        "go",
        "bookmarks",
        "tools",
        "format",
        "insert",
        "history",
        "bookmarks",
    ] {
        if low.contains(w) {
            n += 1;
        }
    }
    n
}

/// The largest light rectangle inside `r`: a display is a light box; the rows
/// and columns of `r` that are mostly its own color.
fn light_box_within(px: &Pixels, r: Rect) -> Rect {
    let bg = px.rect_estimate(r, 32, 32).color;
    if (bg.r as i32 + bg.g as i32 + bg.b as i32) < 450 {
        return Rect::default(); // not a light area: leave the part as it is
    }
    let same = |x: i32, y: i32| -> bool { dist(px.at(x, y), bg) <= 18 };
    let row_ok = |y: i32| -> bool {
        let mut n = 0;
        let mut ok = 0;
        let mut x = r.x0;
        while x < r.x1 {
            n += 1;
            if same(x, y) {
                ok += 1;
            }
            x += 4;
        }
        ok * 10 >= n * 8
    };
    let col_ok = |x: i32| -> bool {
        let mut n = 0;
        let mut ok = 0;
        let mut y = r.y0;
        while y < r.y1 {
            n += 1;
            if same(x, y) {
                ok += 1;
            }
            y += 4;
        }
        ok * 10 >= n * 6
    };
    let mut y0 = r.y0;
    let mut y1 = r.y1;
    while y0 < y1 && !row_ok(y0) {
        y0 += 1;
    }
    while y1 > y0 && !row_ok(y1 - 1) {
        y1 -= 1;
    }
    let mut x0 = r.x0;
    let mut x1 = r.x1;
    while x0 < x1 && !col_ok(x0) {
        x0 += 1;
    }
    while x1 > x0 && !col_ok(x1 - 1) {
        x1 -= 1;
    }
    Rect::new(x0, y0, x1, y1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prober_meta_names_the_calculator_parts() {
        let p = CalculatorPartsProber;
        assert_eq!(p.id(), "pixel.calculator-parts");
        assert_eq!(p.kind(), "pixel");
        assert_eq!(p.needs(), vec!["desktop.calculator".to_string()]);
        assert!(p.desc().contains("calculator's display"));
    }

    #[test]
    fn count_menu_words_counts_the_menu_names() {
        assert_eq!(count_menu_words("File Edit View Calculator Help"), 5);
        assert_eq!(count_menu_words("File"), 1);
        assert_eq!(count_menu_words("0"), 0);
        assert_eq!(count_menu_words(""), 0);
        // "bookmarks" is in the list twice (as in the Go code) — each
        // occurrence counts once.
        assert_eq!(count_menu_words("Bookmarks"), 2);
        assert_eq!(count_menu_words("Edit View Tools Format"), 4);
    }

    #[test]
    fn detail_helpers_build_the_expected_json() {
        let m = detail_map(vec![
            ("shape", Value::String("rectangle".into())),
            ("static", Value::Bool(true)),
        ]);
        assert_eq!(m.get("shape").and_then(|v| v.as_str()), Some("rectangle"));
        assert_eq!(m.get("static").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(m.len(), 2);
        assert_eq!(
            rect_details(&Rect::new(10, 20, 30, 40)),
            serde_json::json!({"x0": 10, "y0": 20, "x1": 30, "y1": 40})
        );
    }
}
