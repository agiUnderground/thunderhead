//! Port of `backend/internal/execution-engine/concept-space/v1/padlayout.go`.
//!
//! The number pad is a grid: 7 8 9 / 4 5 6 / 1 2 3 / 0 (the seed says so). One
//! digit read reliably anchors it: the pitch and origin follow from the digits
//! that were read, and the buttons that were not read (a grey label on an
//! unfocused window) are where the grid puts them. Inferred buttons are
//! evidence like any other, marked as inferred, with a confidence that falls
//! with the spread of the fit.

use crate::*;
use chrono::Utc;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// A key of a calculator's pad placed by its layout: the cell of the digit grid
/// it sits in (column, row; a key two rows tall has rows 2 and its centre at
/// row + 0.5).
///
/// Go: `padOpCell`.
struct PadOpCell {
    btn: &'static str,
    text: &'static str,
    col: f64,
    row: f64,
    rows: f64,
}

/// The operation keys of the common pad (galculator, GNOME's calculator): the
/// column right of the digits — ÷, ×, −, + from the top — with = beside them at
/// the bottom, and the bottom row's . and +/-.
///
/// Go: `padOpCells`.
const PAD_OP_CELLS: &[PadOpCell] = &[
    PadOpCell { btn: "desktop.button-op-divide", text: "/", col: 3.0, row: 0.0, rows: 1.0 },
    PadOpCell { btn: "desktop.button-op-multiply", text: "*", col: 3.0, row: 1.0, rows: 1.0 },
    PadOpCell { btn: "desktop.button-op-minus", text: "-", col: 3.0, row: 2.0, rows: 1.0 },
    PadOpCell { btn: "desktop.button-op-equals", text: "=", col: 4.0, row: 2.5, rows: 2.0 },
    PadOpCell { btn: "desktop.button-op-plus", text: "+", col: 3.0, row: 3.0, rows: 1.0 },
    PadOpCell { btn: "desktop.button-op-decimal", text: ".", col: 1.0, row: 3.0, rows: 1.0 },
    PadOpCell { btn: "desktop.button-op-negate", text: "+/-", col: 2.0, row: 3.0, rows: 1.0 },
    // The column right of the operations (galculator): √ above % above =.
    PadOpCell { btn: "desktop.button-op-sqrt", text: "sqrt", col: 4.0, row: 0.0, rows: 1.0 },
    PadOpCell { btn: "desktop.button-op-percent", text: "%", col: 4.0, row: 1.0, rows: 1.0 },
];

/// A digit's place in the pad: (row, column).
///
/// Go: `padCell`.
fn pad_cell(d: i32) -> Option<(i32, i32)> {
    match d {
        7 => Some((0, 0)),
        8 => Some((0, 1)),
        9 => Some((0, 2)),
        4 => Some((1, 0)),
        5 => Some((1, 1)),
        6 => Some((1, 2)),
        1 => Some((2, 0)),
        2 => Some((2, 1)),
        3 => Some((2, 2)),
        0 => Some((3, 0)),
        _ => None,
    }
}

/// The digit of the pad's cell (row, column).
fn digit_at(row: i32, col: i32) -> Option<i32> {
    (0..=9).find(|d| pad_cell(*d) == Some((row, col)))
}

/// The glyph concept of a digit.
///
/// Go: `symbolDigitID`.
pub fn symbol_digit_id(d: i32) -> String {
    format!("symbol.digit-{}", itoa(d))
}

/// Go's helper: a non-negative integer as its decimal digits.
pub fn itoa(v: i32) -> String {
    if v == 0 {
        return "0".to_string();
    }
    let mut b: Vec<u8> = Vec::new();
    let mut v = v;
    while v > 0 {
        b.insert(0, b'0' + (v % 10) as u8);
        v /= 10;
    }
    String::from_utf8(b).unwrap_or_default()
}

/// `(r.X0 + r.X1) / 2`.
pub fn center_x(r: Rect) -> i32 {
    (r.x0 + r.x1) / 2
}

/// `(r.Y0 + r.Y1) / 2`.
pub fn center_y(r: Rect) -> i32 {
    (r.y0 + r.y1) / 2
}

impl Space {
    /// Names the keys of a calculator's pad once every prober ran: the glyphs
    /// were read as symbols (the written 7 at its own box); a key is the button
    /// around its digit — the button the pixels found around it, else a cell of
    /// the pad's grid (its pitch from the digits read) — and it gets the
    /// digit's button concept at that rectangle. The digit and the key are two
    /// things, two labels.
    ///
    /// Go: `(*Space).padKeysFromDigits`.
    pub fn pad_keys_from_digits(&self, obs: &Observation) {
        let key = "pixel.pad-keys|screen";
        if obs.ran(key) {
            return;
        }
        obs.mark_ran(
            key,
            ProberRun {
                prober_id: "pixel.pad-layout".into(),
                concept_id: "desktop.number-pad".into(),
                scope: "screen".into(),
                at: Utc::now(),
                ..Default::default()
            },
        );
        let mut buttons: Vec<Arc<Evidence>> = Vec::new();
        for cid in ["desktop.press-button", "desktop.button"] {
            buttons.extend(obs.evidence_all(cid));
        }
        // The pitch of the pad's grid from the digit glyphs' centres — the
        // pad's own glyphs: a clock's or a display's digits elsewhere would
        // pair with them at other distances and (being fewer but tied) win the
        // count.
        let mut xs: Vec<i32> = Vec::new();
        let mut ys: Vec<i32> = Vec::new();
        for d in 0..=9 {
            for sym in obs.evidence_all(&symbol_digit_id(d)) {
                if !self.glyph_in_pad(obs, sym.rect) {
                    continue;
                }
                let (x, y) = sym.rect.center();
                xs.push(x);
                ys.push(y);
            }
        }
        // The pitch is the smallest distance that most glyph pairs lie at (a
        // grid of pitch p also has pairs at 2p and 3p: with few glyphs read, 2p
        // can tie with p — the smaller is the pitch). Every pair counts,
        // whatever the glyphs' order.
        let pitch = |v: &[i32]| -> i32 {
            let mut w = v.to_vec();
            w.sort_unstable();
            let mut count: HashMap<i32, i32> = HashMap::new();
            let mut best_n = 0;
            for i in 1..w.len() {
                for j in 0..i {
                    let d = w[i] - w[j];
                    if (20..=640).contains(&d) {
                        let c = count.entry(d).or_insert(0);
                        *c += 1;
                        if *c > best_n {
                            best_n = *c;
                        }
                    }
                }
            }
            let mut best = 0;
            for (d, n) in count {
                if n * 10 >= best_n * 6 && (best == 0 || d < best) {
                    best = d;
                }
            }
            best
        };
        let (px, py) = (pitch(&xs), pitch(&ys));
        let mut emitted = 0;
        // The grid's origin from the digit glyphs read (least squares would do;
        // the median of (centre − cell·pitch) is robust to a misread digit).
        let mut x0s: Vec<f64> = Vec::new();
        let mut y0s: Vec<f64> = Vec::new();
        for d in 0..=9 {
            let Some(cell) = pad_cell(d) else {
                continue;
            };
            for sym in obs.evidence_all(&symbol_digit_id(d)) {
                if !self.glyph_in_pad(obs, sym.rect) {
                    continue;
                }
                let (cx, cy) = sym.rect.center();
                x0s.push(cx as f64 - cell.1 as f64 * px as f64);
                y0s.push(cy as f64 - cell.0 as f64 * py as f64);
            }
        }
        let mut gx = 0.0f64;
        let mut gy = 0.0f64;
        let mut grid_ok = false;
        if px > 0 && py > 0 && x0s.len() >= 3 {
            x0s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            y0s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            gx = x0s[x0s.len() / 2];
            gy = y0s[y0s.len() / 2];
            grid_ok = true;
        }
        if grid_ok {
            self.pad_grid_judges_reads(obs, gx, gy, px, py);
        }
        // The operation keys the letter reader did not read (their glyphs are
        // tiny: ÷ × − =) are placed by the pad's layout the concept space
        // gives: the operation column right of the digits — ÷, ×, − stacked, =
        // at the bottom — and the bottom row's . and +/- and +.
        if grid_ok {
            let kw = px * 85 / 100;
            let kh = py * 85 / 100;
            for oc in PAD_OP_CELLS {
                let cx = (gx + oc.col * px as f64) as i32;
                let cy = (gy + oc.row * py as f64) as i32;
                let mut named = false;
                for e in obs.evidence_all(oc.btn) {
                    if e.rect.w() < 24 || e.detail_bool("misplaced") {
                        continue;
                    }
                    let (ex, ey) = e.rect.center();
                    if abs64(ex - cx) <= px * 6 / 10 && abs64(ey - cy) <= py * 6 / 10 {
                        named = true;
                    }
                }
                if named {
                    continue;
                }
                let mut h = kh * oc.rows as i32;
                if oc.rows > 1.0 {
                    h = (kh as f64 * oc.rows) as i32;
                }
                let rect = Rect::new(cx - kw / 2, cy - h / 2, cx - kw / 2 + kw, cy - h / 2 + h);
                let mut e = Evidence::new(oc.btn, "pixel.pad-layout", 0.6, rect);
                e.set_detail("static", true);
                e.set_detail("text", oc.text);
                e.set_detail("alias", oc.text);
                e.set_detail("named", true);
                e.set_detail("inferred", true);
                e.set_detail("shape", "rectangle");
                e.set_detail("shapeConf", 0.75f64);
                e.set_detail(
                    "note",
                    "from the pad's layout: the operation column right of the digits (the key's glyph was not read)",
                );
                obs.add(e);
                emitted += 1;
            }
        }
        // The digits' own glyph height: the measure of a key's glyph here.
        let mut med_h = 0;
        let mut hs: Vec<i32> = Vec::new();
        for d in 0..=9 {
            for sym in obs.evidence_all(&symbol_digit_id(d)) {
                hs.push(sym.rect.h());
            }
        }
        if !hs.is_empty() {
            hs.sort_unstable();
            med_h = hs[hs.len() / 2];
        }
        struct KeySpec {
            btn: String,
            sym: String,
            text: String,
        }
        let mut specs: Vec<KeySpec> = Vec::new();
        for d in 0..=9 {
            specs.push(KeySpec {
                btn: format!("desktop.button-digit-{}", itoa(d)),
                sym: symbol_digit_id(d),
                text: itoa(d),
            });
        }
        for (btn, sym, text) in [
            ("desktop.button-op-plus", "symbol.char-43", "+"),
            ("desktop.button-op-minus", "symbol.char-45", "-"),
            ("desktop.button-op-multiply", "symbol.char-42", "*"),
            ("desktop.button-op-divide", "symbol.char-47", "/"),
            ("desktop.button-op-equals", "symbol.char-61", "="),
            ("desktop.button-op-clear", "symbol.char-67", "C"),
            ("desktop.button-op-percent", "symbol.char-37", "%"),
        ] {
            specs.push(KeySpec { btn: btn.into(), sym: sym.into(), text: text.into() });
        }
        for spec in &specs {
            let btn = &spec.btn;
            let mut text = spec.text.clone();
            for sym in obs.evidence_all(&spec.sym) {
                let sym_text = sym.detail_string("text");
                if sym_text.chars().count() > 1 {
                    continue; // "+/-" is a sign key, not a digit
                }
                // A key's glyph is about the pad's glyph size; a box much
                // bigger than the digits read is a word ("+/-", "sqrt") the
                // masks squeezed into one sign — whatever the window's size.
                if med_h > 0 && (sym.rect.h() > med_h * 3 / 2 + 2 || sym.rect.w() > med_h * 3 / 2 + 2) {
                    continue;
                }
                let (cx, cy) = sym.rect.center();
                // Only the pad's digits are keys: a digit on the display (the
                // number the calculator holds) is a value, not something to
                // press.
                let pad = obs.evidence("desktop.number-pad");
                if !pad.is_empty() {
                    let mut in_pad = false;
                    for p in &pad {
                        if p.conf >= 0.5 && p.rect.contains_point(cx, cy) {
                            in_pad = true;
                        }
                    }
                    if !in_pad {
                        continue;
                    }
                }
                let mut on_display = false;
                for d in obs.evidence("calc.display") {
                    if d.rect.pad(4).contains_point(cx, cy) {
                        on_display = true;
                    }
                }
                if on_display {
                    continue;
                }
                // Already named as a key around there.
                let mut named = false;
                for e in obs.evidence_all(btn) {
                    if e.rect.contains_point(cx, cy) && e.rect.w() >= 24 {
                        named = true;
                        break;
                    }
                }
                if named {
                    continue;
                }
                let mut key = Rect::default();
                for b in &buttons {
                    if b.rect.contains_rect(&sym.rect)
                        && b.rect.w() >= sym.rect.w() + 10
                        && b.rect.w() <= sym.rect.w() * 12
                        && b.rect.h() >= sym.rect.h() + 6
                        && b.rect.h() <= sym.rect.h() * 10
                    {
                        key = b.rect;
                        break;
                    }
                }
                let mut note = "the key: the button the pixels found around the digit";
                if key.is_empty() && px > 0 && py > 0 {
                    let bw = px * 85 / 100;
                    let bh = py * 85 / 100;
                    key = Rect::new(cx - bw / 2, cy - bh / 2, cx - bw / 2 + bw, cy - bh / 2 + bh);
                    note = "the key: a cell of the number pad's grid around the digit";
                }
                if key.is_empty() {
                    continue;
                }
                if !sym_text.is_empty() {
                    text = sym_text.clone();
                }
                let mut e = Evidence::new(btn, "pixel.pad-layout", round(0.6 + 0.3 * sym.conf, 2.0), key);
                e.set_detail("static", true);
                e.set_detail("text", text.clone());
                e.set_detail("alias", text.clone());
                e.set_detail("match", sym.conf);
                e.set_detail("named", true);
                e.set_detail("shape", "rectangle");
                e.set_detail("shapeConf", 0.8f64);
                e.set_detail("contentRect", crate::probe::probers::rect_details(sym.rect));
                e.set_detail("note", note);
                obs.add(e);
                emitted += 1;
            }
        }
        // Keys named by a word the letter reader read on them ("sqrt", "AC",
        // "+/-", "<-"): the key is the button the pixels found around the word,
        // else a cell of the pad's grid around it — the word is what the key
        // does, whatever its size.
        let word_keys: [(&str, &str); 10] = [
            ("sqrt", "desktop.button-op-sqrt"),
            ("√", "desktop.button-op-sqrt"),
            ("%", "desktop.button-op-percent"),
            ("ac", "desktop.button-op-all-clear"),
            ("c", "desktop.button-op-clear"),
            ("+/-", "desktop.button-op-negate"),
            ("-/+", "desktop.button-op-negate"),
            ("<-", "desktop.button-op-backspace"),
            ("⌫", "desktop.button-op-backspace"),
            ("←", "desktop.button-op-backspace"),
        ];
        for l in obs.evidence_all("desktop.label") {
            let text = l.detail_string("text").trim().to_string();
            if text.is_empty() {
                continue;
            }
            let low = text.to_lowercase();
            let Some(btn) = word_keys.iter().find(|(k, _)| *k == low).map(|(_, b)| *b) else {
                continue;
            };
            let (cx, cy) = l.rect.center();
            // Only a word on a key of the pad (or the row of keys above it,
            // the C/AC row) is a key: the same word in a menu ("Calculator") is
            // not.
            let mut in_pad = false;
            let pads = obs.evidence("desktop.number-pad");
            for p in &pads {
                let pad_with_keys_above = Rect::new(
                    p.rect.x0,
                    p.rect.y0 - 2 * 24.max(p.rect.h() / 12),
                    p.rect.x1,
                    p.rect.y1,
                );
                if p.conf >= 0.5 && pad_with_keys_above.contains_point(cx, cy) {
                    in_pad = true;
                }
            }
            if pads.is_empty() {
                in_pad = true;
            }
            if !in_pad || l.rect.w() > 80 || l.rect.h() > 40 {
                continue;
            }
            let mut named = false;
            for e in obs.evidence_all(btn) {
                if e.rect.contains_point(cx, cy) && e.rect.w() >= 24 {
                    named = true;
                    break;
                }
            }
            if named {
                continue;
            }
            let mut key = Rect::default();
            for b in &buttons {
                if b.rect.contains_rect(&l.rect)
                    && b.rect.w() >= 24
                    && b.rect.w() <= 160
                    && b.rect.h() >= 16
                    && b.rect.h() <= 120
                {
                    key = b.rect;
                    break;
                }
            }
            let mut note = "the key: the button the pixels found around its word";
            if key.is_empty() && px > 0 && py > 0 {
                let kw = px * 85 / 100;
                let kh = py * 85 / 100;
                key = Rect::new(cx - kw / 2, cy - kh / 2, cx - kw / 2 + kw, cy - kh / 2 + kh);
                note = "the key: a cell of the number pad's grid around its word";
            }
            if key.is_empty() {
                continue;
            }
            let mut e = Evidence::new(btn, "pixel.pad-layout", round(0.6 + 0.3 * l.conf, 2.0), key);
            e.set_detail("static", true);
            e.set_detail("text", text.clone());
            e.set_detail("alias", text.clone());
            e.set_detail("match", l.conf);
            e.set_detail("named", true);
            e.set_detail("shape", "rectangle");
            e.set_detail("shapeConf", 0.8f64);
            e.set_detail("contentRect", crate::probe::probers::rect_details(l.rect));
            e.set_detail("note", note);
            obs.add(e);
            emitted += 1;
        }
        // An operation key named off its cell — after every key was named — is
        // a misread glyph on another key ("sqrt" read as +, ⌫ read as +): it is
        // not that key, and the layout's inference for the cell stands.
        if grid_ok {
            for oc in PAD_OP_CELLS {
                let cx = (gx + oc.col * px as f64) as i32;
                let cy = (gy + oc.row * py as f64) as i32;
                for e in obs.evidence_all(oc.btn) {
                    if e.rect.w() < 24 || e.detail_bool("inferred") {
                        continue;
                    }
                    let (ex, ey) = e.rect.center();
                    if abs64(ex - cx) > px * 6 / 10 || abs64(ey - cy) > py * 6 / 10 {
                        obs.update_evidence(&e.id, |ev| {
                            ev.conf = 0.05;
                            ev.details.insert("misplaced".into(), Value::Bool(true));
                        });
                    }
                }
            }
        }
        // Keys already named with a glyph-sized rectangle get the key's
        // rectangle.
        for d in 0..=9 {
            for e in obs.evidence_all(&format!("desktop.button-digit-{}", itoa(d))) {
                if e.rect.w() >= 24 && e.rect.h() >= 18 {
                    continue;
                }
                let (cx, cy) = e.rect.center();
                for b in &buttons {
                    if b.rect.contains_rect(&e.rect)
                        && b.rect.w() >= 24
                        && b.rect.w() <= 120
                        && b.rect.h() >= 18
                        && b.rect.h() <= 90
                    {
                        let content = Rect::new(cx - 3, cy - 5, cx + 4, cy + 5);
                        obs.update_evidence(&e.id, |ev| {
                            ev.rect = b.rect;
                            ev.details
                                .insert("contentRect".into(), crate::probe::probers::rect_details(content));
                        });
                        break;
                    }
                }
            }
        }
        let _ = emitted;
    }

    /// Reports whether a glyph lies in a number pad the parts prober found (a
    /// calculator's pad, below its display); with no pad found, every glyph
    /// counts.
    ///
    /// Go: `(*Space).glyphInPad`.
    pub fn glyph_in_pad(&self, obs: &Observation, r: Rect) -> bool {
        let pads = obs.evidence("desktop.number-pad");
        if pads.is_empty() {
            return true;
        }
        let (cx, cy) = r.center();
        for p in &pads {
            if p.conf >= 0.5 && p.rect.contains_point(cx, cy) {
                return true;
            }
        }
        false
    }

    /// Lets the pad's grid — read from the digit glyphs that agree with the
    /// layout — judge every digit read: a glyph off the cell of the digit it
    /// was read as sits in the cell of another digit, and the grid (four or
    /// more glyphs agreeing) is the stronger evidence — a 6 read as 5 is where
    /// 6 is. A digit read right of the digits (the operators' columns) is an
    /// operator misread, not a digit key. The keys named from such a glyph
    /// follow it.
    ///
    /// Go: `(*Space).padGridJudgesReads`.
    pub fn pad_grid_judges_reads(&self, obs: &Observation, gx: f64, gy: f64, px: i32, py: i32) {
        let cell_of = |cx: i32, cy: i32| -> Option<(i32, i32)> {
            let col = ((cx as f64 - gx) / px as f64).round() as i32;
            let row = ((cy as f64 - gy) / py as f64).round() as i32;
            if abs64(cx - (gx + col as f64 * px as f64) as i32) > px * 35 / 100
                || abs64(cy - (gy + row as f64 * py as f64) as i32) > py * 35 / 100
            {
                return None;
            }
            Some((row, col))
        };
        let mut agree = 0;
        for d in 0..=9 {
            if let Some(cell) = pad_cell(d) {
                for sym in obs.evidence_all(&symbol_digit_id(d)) {
                    let (cx, cy) = sym.rect.center();
                    if abs64(cx - (gx + cell.1 as f64 * px as f64) as i32) <= px * 35 / 100
                        && abs64(cy - (gy + cell.0 as f64 * py as f64) as i32) <= py * 35 / 100
                    {
                        agree += 1;
                    }
                }
            }
        }
        if agree < 4 {
            return;
        }
        for d in 0..=9 {
            for sym in obs.evidence_all(&symbol_digit_id(d)) {
                let (cx, cy) = sym.rect.center();
                let Some((row, col)) = cell_of(cx, cy) else {
                    continue;
                };
                if let Some(want) = digit_at(row, col) {
                    if want != d {
                        obs.reclassify(&sym.id, &symbol_digit_id(want));
                        let conf = sym.conf;
                        obs.update_evidence(&sym.id, |ev| {
                            ev.details.insert("readAs".into(), Value::String(itoa(d)));
                            ev.details
                                .insert("text".into(), Value::String(itoa(want)));
                            ev.details
                                .insert("alias".into(), Value::String(itoa(want)));
                            ev.details.insert(
                                "note".into(),
                                Value::String(format!(
                                    "read as {} (conf {:.2}); the pad's grid places {} in this cell",
                                    itoa(d),
                                    conf,
                                    itoa(want)
                                )),
                            );
                            ev.conf = round(conf.max(0.8), 2.0);
                        });
                    }
                } else if col >= 3 && (0..=3).contains(&row) {
                    // Right of the digits: an operator's cell. A digit read
                    // there is a misread operator (= read as 1).
                    obs.update_evidence(&sym.id, |ev| {
                        ev.conf = ev.conf.min(0.1);
                        ev.details.insert("offGrid".into(), Value::Bool(true));
                    });
                }
            }
            for e in obs.evidence_all(&format!("desktop.button-digit-{}", itoa(d))) {
                if e.prober_id != "pixel.pad-layout" || e.detail_bool("inferred") {
                    continue;
                }
                let (cx, cy) = e.rect.center();
                let Some((row, col)) = cell_of(cx, cy) else {
                    continue;
                };
                match digit_at(row, col) {
                    Some(want) if want != d => {
                        obs.reclassify(&e.id, &format!("desktop.button-digit-{}", itoa(want)));
                        obs.update_evidence(&e.id, |ev| {
                            ev.details
                                .insert("text".into(), Value::String(itoa(want)));
                            ev.details
                                .insert("alias".into(), Value::String(itoa(want)));
                            ev.details.insert(
                                "note".into(),
                                Value::String(format!(
                                    "the key at the cell of {} (its glyph was read as {}; the pad's grid decides)",
                                    itoa(want),
                                    itoa(d)
                                )),
                            );
                        });
                    }
                    None if col >= 3 => {
                        obs.update_evidence(&e.id, |ev| {
                            ev.conf = 0.05;
                            ev.details.insert("offGrid".into(), Value::Bool(true));
                        });
                    }
                    _ => {}
                }
            }
        }
    }

    /// Completes the digit buttons of every calculator on screen from the ones
    /// the letter reader read, through the pad's layout.
    ///
    /// Go: `(*Space).inferPadDigits`.
    pub fn infer_pad_digits(&self, obs: &Observation) {
        let key = "pixel.pad-layout|screen";
        if obs.ran(key) {
            return;
        }
        obs.mark_ran(
            key,
            ProberRun {
                prober_id: "pixel.pad-layout".into(),
                concept_id: "desktop.number-pad".into(),
                scope: "screen".into(),
                at: Utc::now(),
                ..Default::default()
            },
        );
        let wins = x11_windows_of(obs);
        struct Read {
            d: i32,
            rect: Rect,
            conf: f64,
            #[allow(dead_code)]
            id: String,
        }
        // by window index; -1 = the desktop
        let mut groups: BTreeMap<i32, Vec<Read>> = BTreeMap::new();
        for d in [0, 1, 2, 3, 4, 5, 6, 7, 8, 9] {
            for e in obs.evidence_all(&format!("desktop.button-digit-{}", itoa(d))) {
                if e.conf < 0.5 || e.detail_bool("inferred") {
                    continue;
                }
                let mut k = -1;
                for (i, w) in wins.iter().enumerate() {
                    if w.app() && !w.override_redirect && w.rect().contains_rect(&e.rect) {
                        k = i as i32;
                        break;
                    }
                }
                groups.entry(k).or_default().push(Read {
                    d,
                    rect: e.rect,
                    conf: e.conf,
                    id: e.id.clone(),
                });
            }
        }
        for (_k, reads) in groups {
            if reads.len() < 3 {
                continue;
            }
            // The grid x = x0 + c·px, y = y0 + r·py is found robustly: the
            // pitch is the median over all pairs of reads that share a row (or
            // a column), the origin the median over reads of (position −
            // pitch·cell), and the reads that fall off that grid (a misread
            // digit, an operator read as a digit) are left out of it.
            let mut pxs: Vec<f64> = Vec::new();
            let mut pys: Vec<f64> = Vec::new();
            for a in 0..reads.len() {
                for b in a + 1..reads.len() {
                    let ca = pad_cell(reads[a].d).unwrap_or((0, 0));
                    let cb = pad_cell(reads[b].d).unwrap_or((0, 0));
                    if ca.0 == cb.0 && ca.1 != cb.1 {
                        let p = (center_x(reads[b].rect) - center_x(reads[a].rect)) as f64
                            / (cb.1 - ca.1) as f64;
                        if (12.0..=120.0).contains(&p) {
                            pxs.push(p);
                        }
                    }
                    if ca.1 == cb.1 && ca.0 != cb.0 {
                        let p = (center_y(reads[b].rect) - center_y(reads[a].rect)) as f64
                            / (cb.0 - ca.0) as f64;
                        if (12.0..=120.0).contains(&p) {
                            pys.push(p);
                        }
                    }
                }
            }
            if pxs.is_empty() || pys.is_empty() {
                continue;
            }
            let median = |mut v: Vec<f64>| -> f64 {
                v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                v[v.len() / 2]
            };
            let px = median(pxs);
            let py = median(pys);
            let mut x0s: Vec<f64> = Vec::new();
            let mut y0s: Vec<f64> = Vec::new();
            for rd in &reads {
                let c = pad_cell(rd.d).map(|c| c.1).unwrap_or(0) as f64;
                let r = pad_cell(rd.d).map(|c| c.0).unwrap_or(0) as f64;
                x0s.push(center_x(rd.rect) as f64 - px * c);
                y0s.push(center_y(rd.rect) as f64 - py * r);
            }
            let (x0, y0) = (median(x0s), median(y0s));
            // Inliers: the reads on that grid.
            let mut inliers: Vec<Read> = Vec::new();
            let mut resid = 0.0f64;
            let mut cols: HashSet<i32> = HashSet::new();
            let mut rows: HashSet<i32> = HashSet::new();
            for rd in &reads {
                let cell = pad_cell(rd.d).unwrap_or((0, 0));
                let c = cell.1 as f64;
                let r = cell.0 as f64;
                let ex = center_x(rd.rect) as f64 - (x0 + px * c);
                let ey = center_y(rd.rect) as f64 - (y0 + py * r);
                let d = ex * ex + ey * ey;
                if d <= 25.0 {
                    inliers.push(Read { d: rd.d, rect: rd.rect, conf: rd.conf, id: rd.id.clone() });
                    resid += d;
                    cols.insert(cell.1);
                    rows.insert(cell.0);
                }
            }
            if inliers.len() < 4 || cols.len() < 2 || rows.len() < 2 {
                continue;
            }
            resid /= inliers.len() as f64;
            let reads = inliers;
            let conf = round(clamp(0.9 - resid / 100.0, 0.5, 0.9), 2.0);
            let mut ws: Vec<i32> = reads.iter().map(|rd| rd.rect.w()).collect();
            let mut hs: Vec<i32> = reads.iter().map(|rd| rd.rect.h()).collect();
            ws.sort_unstable();
            hs.sort_unstable();
            let (bw, bh) = (ws[ws.len() / 2], hs[hs.len() / 2]);
            for d in 0..=9 {
                let cell = pad_cell(d).unwrap_or((0, 0));
                let present = reads.iter().any(|rd| rd.d == d);
                if present {
                    continue;
                }
                let cx = x0 + px * cell.1 as f64;
                let cy = y0 + py * cell.0 as f64;
                let rect = Rect::new(
                    cx as i32 - bw / 2,
                    cy as i32 - bh / 2,
                    cx as i32 - bw / 2 + bw,
                    cy as i32 - bh / 2 + bh,
                );
                if !rect.is_empty() && obs.w > 0 && rect.x1 <= obs.w && rect.y1 <= obs.h {
                    let mut e = Evidence::new(&format!("desktop.button-digit-{}", itoa(d)), "pixel.pad-layout", conf, rect);
                    e.set_detail("static", true);
                    e.set_detail("inferred", true);
                    e.set_detail("text", itoa(d));
                    e.set_detail("alias", itoa(d));
                    e.set_detail("match", conf);
                    e.set_detail("named", true);
                    e.set_detail(
                        "note",
                        "from the pad's layout: the digit was not read, the grid read from its neighbours places it",
                    );
                    e.set_detail("fitResidual", round(resid, 1.0));
                    obs.add(e);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The number pad's grid: the digits' cells and the digit glyph concepts.
    ///
    /// Go: `padCell` / `symbolDigitID` (padlayout.go).
    #[test]
    fn pad_cells_and_symbol_digit_ids() {
        for (d, cell) in [(7, (0, 0)), (8, (0, 1)), (9, (0, 2)), (4, (1, 0)), (5, (1, 1)), (6, (1, 2)), (1, (2, 0)), (2, (2, 1)), (3, (2, 2)), (0, (3, 0))] {
            assert_eq!(pad_cell(d), Some(cell), "padCell({d})");
            assert_eq!(digit_at(cell.0, cell.1), Some(d), "digitAt({:?})", cell);
        }
        assert_eq!(pad_cell(10), None);
        assert_eq!(symbol_digit_id(4), "symbol.digit-4");
        assert_eq!(itoa(0), "0");
        assert_eq!(itoa(9), "9");
        assert_eq!(center_x(Rect::new(10, 0, 31, 10)), 20);
        assert_eq!(center_y(Rect::new(0, 10, 10, 31)), 20);
    }
}

/// Go: `r3ah_fixes_test.go` — the pad's layout names the keys the letter
/// reader reads as words (the square root, percent, clear and sign keys).
#[cfg(test)]
mod r3ah_pad_layout_tests {
    use super::*;
    use crate::test_support::{draw_galculator_pad, new_test_space};
    use std::time::Duration;

    /// The pad's grid places the keys the letter reader read as words: the
    /// square root right of the division key in the row of 7 8 9, the percent
    /// under the square root, all-clear above the digit rows, and the sign key.
    ///
    /// Go: `TestPadLayoutNamesSqrtPercentAndClearKeys` (r3ah_fixes_test.go).
    #[test]
    fn pad_layout_names_sqrt_percent_and_clear_keys() {
        let Some((img, win)) = draw_galculator_pad() else {
            eprintln!("skipping: no DejaVuSans font for the galculator pad");
            return;
        };
        let s = new_test_space();
        let wins = format!(
            r#"{{"windows":[{{"id":42,"title":"galculator","class":"Galculator","instance":"galculator","type":"normal","state":[],"x":{},"y":{},"width":{},"height":{}}}]}}"#,
            win.x0,
            win.y0,
            win.w(),
            win.h()
        );
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &wins,
            Point::default(),
            false,
            Duration::ZERO,
        );
        obs.set_read_text(true);
        let ctx = Ctx::background();
        s.ensure_prober(&ctx, &obs, "pixel.letters", "desktop.label", "desktop.label")
            .expect("letters");
        s.pad_keys_from_digits(&obs);
        for cid in [
            "desktop.button-digit-7",
            "desktop.button-digit-1",
            "desktop.button-digit-0",
            "desktop.button-op-plus",
            "desktop.button-op-equals",
        ] {
            assert!(
                !key_rect(&obs, cid).is_empty(),
                "no {cid} key was placed on the pad"
            );
        }
        let sqrt = key_rect(&obs, "desktop.button-op-sqrt");
        if sqrt.is_empty() {
            for e in obs.evidence_all("desktop.label") {
                eprintln!("label {:?} {:?}", e.rect, e.detail_string("text"));
            }
            panic!("no square root key was named on the pad (neither its word nor its cell)");
        }
        // Right of the division key, in the row of 7 8 9.
        let div = key_rect(&obs, "desktop.button-op-divide");
        if !div.is_empty() {
            assert!(
                sqrt.x0 > div.x0 && (sqrt.y0 - div.y0).abs() <= 20,
                "square root key at {sqrt:?}; want it right of the divide key {div:?} in the same row"
            );
        }
        let pct = key_rect(&obs, "desktop.button-op-percent");
        assert!(
            !pct.is_empty()
                && (sqrt.is_empty() || ((pct.x0 - sqrt.x0).abs() <= 20 && pct.y0 > sqrt.y0)),
            "percent key at {pct:?}; want it under the square root key {sqrt:?}"
        );
        let ac = key_rect(&obs, "desktop.button-op-all-clear");
        assert!(
            !ac.is_empty() && ac.y0 < div.y0,
            "all-clear key at {ac:?}; want it above the digit rows"
        );
        let neg = key_rect(&obs, "desktop.button-op-negate");
        assert!(!neg.is_empty(), "no sign (+/-) key was named on the pad");
    }
}
