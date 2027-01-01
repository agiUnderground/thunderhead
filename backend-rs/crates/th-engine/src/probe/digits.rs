//! Port of `backend/internal/execution-engine/concept-space/v1/digits.go`.
//!
//! Digits are read the way the concept space reads everything: a glyph is cut
//! to its bounding box with a border of its own background around it, and the
//! ink inside is measured in square masks of several sizes — the share of
//! each square, placed from the glyph's bottom-left corner. Those shares are
//! the concept's approximate entropy numbers: every digit and operator holds
//! the masks of its rendered form (in the fonts a desktop uses), and a glyph
//! on screen is the concept whose masks lie closest — the nearest neighbour
//! with a margin over the second, or nothing.
//!
//! The geometric letter reader (strokes, arcs, holes at a letter's size) is
//! unreliable below about 12 px, where a calculator's digits live; there the
//! masks decide.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use crate::*;

// ---- Local helpers (shadow any crate-level ones) -------------------------------

fn round(v: f64, digits: f64) -> f64 {
    let mut p = 1.0;
    let n = digits as i32;
    for _ in 0..n {
        p *= 10.0;
    }
    ((v * p + 0.5) as i64) as f64 / p
}

fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

fn abs64(v: i32) -> i32 {
    if v < 0 {
        -v
    } else {
        v
    }
}

/// Creates the instrumented pixel reader for an observation (Go's
/// `&Pixels{obs: obs, prober: ...}`). The single place where the reader is
/// constructed.
pub(crate) fn pixels_reader(
    obs: &std::sync::Arc<Observation>,
    prober: &str,
    digits: bool,
    digits_only: bool,
) -> Pixels {
    let mut px = Pixels::new(obs.clone(), prober);
    px.set_digits(digits);
    px.digits_only = digits_only;
    px
}

// ---- Square ink masks --------------------------------------------------------------

/// The ink share of each square of a k×k grid over a glyph's box, row by row
/// from the top.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GlyphMask {
    pub k: i32,
    /// Ink share of each square in the glyph's box.
    pub vals: Vec<f64>,
    /// The same as shares of the glyph's ink (shape only).
    pub rel: Vec<f64>,
}

// ---- Reading a glyph by its masks --------------------------------------------------

/// Reads a glyph as the digit or operator whose rendered ink distribution lies
/// closest; `conf` is the posterior of the best reading.
#[allow(dead_code)]
pub(crate) fn classify_by_mask(g: &Glyph, ctx: &GlyphCtx) -> (char, f64, char) {
    let (r, conf, second, _, _) = classify_by_mask_full(g, ctx, false);
    (r, conf, second)
}

/// Reads the glyph by its ink masks; where digits and signs are expected (a
/// calculator's pad) a sign is also checked by its strokes.
pub(crate) fn classify_by_mask_in(
    g: &Glyph,
    ctx: &GlyphCtx,
    signs_expected: bool,
) -> (char, f64, char) {
    let (r, conf, second, _, _) = classify_by_mask_full(g, ctx, signs_expected);
    (r, conf, second)
}

/// `classify_by_mask` with the full posterior map and best distance (the
/// shape concept's evidence). `probs` is `None` when no reading came out
/// (Go's nil map).
pub(crate) fn classify_by_mask_full(
    g: &Glyph,
    ctx: &GlyphCtx,
    signs_expected: bool,
) -> (char, f64, char, f64, Option<HashMap<char, f64>>) {
    let bank = mask_bank();
    if bank.err.is_some() || g.bmp.is_empty() {
        return ('\0', 0.0, '\0', 0.0, None);
    }
    let Some(res) = classify_ref_set(g, ctx, &bank.mask_refs, &bank.mask_refs_by_h, false, 1)
    else {
        // Signs like a 2 px dash or a dot have no matching reference at every
        // size; their strokes still describe them.
        if signs_expected {
            let (bmp, w, h) = recut_ink(g, ctx);
            let (sr, sc) = read_sign_by_shape(&bmp, w, h);
            if sr != '\0' {
                let mut probs: HashMap<char, f64> = HashMap::new();
                probs.insert(sr, sc);
                return (sr, sc, '\0', 0.0, Some(probs));
            }
        }
        return ('\0', 0.0, '\0', 0.0, None);
    };
    let mut r = res.r;
    let mut conf = res.conf;
    let mut second = res.second;
    let dist = res.dist;
    let mut probs = res.probs;
    // A sign is read by its strokes too (the concept space's description of
    // it): a few pixels tall, × and + are one blob apart for the masks, and
    // a − or a . may have no mask reading. The strokes' reading stands when
    // the masks are unsure or read a sign; a digit the masks read with
    // confidence is never turned into a sign by it.
    if signs_expected {
        let (bmp, w, h) = recut_ink(g, ctx);
        let (sr, sc) = read_sign_by_shape(&bmp, w, h);
        if sr != '\0' {
            let digit = "0123456789".contains(r);
            if sr == r {
                conf = conf.max(sc);
                probs.entry(sr).or_insert(sc);
            } else if !digit || conf < 0.35 {
                r = sr;
                conf = sc;
                second = '\0';
                probs.insert(sr, sc);
            }
        }
    }
    (r, conf, second, dist, Some(probs))
}

/// A glyph's binary ink cut at 40% of its tone, in its own box (used by
/// punctuation/sign geometry). Returns `(bmp, w, h)`; an empty bitmap is the
/// Go nil result.
pub(crate) fn glyph_mask_bitmap(
    g: &Glyph,
    ctx: &GlyphCtx,
    box_: Rect,
) -> (Vec<bool>, i32, i32) {
    let w = box_.w();
    let h = box_.h();
    if w <= 0 || h <= 0 {
        return (Vec::new(), 0, 0);
    }
    let mut tone = 0;
    for y in 0..h {
        for x in 0..w {
            tone = tone.max(glyph_tone(ctx, box_.x0 + x, box_.y0 + y));
        }
    }
    if tone < 30 {
        return (Vec::new(), 0, 0);
    }
    let thr = 35.max(tone * 40 / 100);
    let mut bmp = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            bmp[(y * w + x) as usize] = g.ink(ctx, box_.x0 + x, box_.y0 + y, thr);
        }
    }
    (bmp, w, h)
}

/// Reads a glyph as the letter, digit or punctuation whose rendered ink
/// distribution lies closest. The returned scores are calibrated posteriors
/// (summing to one): close forms keep a share that the word context can
/// settle, while a clear shape is nearly certain.
pub(crate) fn classify_by_letters(
    g: &Glyph,
    ctx: &GlyphCtx,
) -> (char, f64, char, f64, Option<HashMap<char, f64>>) {
    let bank = mask_bank();
    if bank.err.is_some() || g.bmp.is_empty() {
        return ('\0', 0.0, '\0', 0.0, None);
    }
    // Small marks and wide short signs (a decimal point, an equals sign)
    // have no meaningful x-height/cap-height of their own; match them by
    // shape without the line-scale filter.
    let mut use_size = true;
    let mut raw = g.raw;
    if raw.is_empty() {
        raw = g.rect;
    }
    if raw.h() <= 3 || (raw.h() <= 5 && raw.w() >= raw.h()) {
        use_size = false;
    }
    let Some(res) = classify_ref_set(g, ctx, &bank.letter_refs, &bank.letter_refs_by_h, use_size, 2)
    else {
        return ('\0', 0.0, '\0', 0.0, None);
    };
    let mut r = res.r;
    let mut conf = res.conf;
    let mut second = res.second;
    let dist = res.dist;
    let mut probs = res.probs;
    if apply_mark_prior(g, ctx, res.tight, &mut probs) {
        let (nr, nc, ns) = normalize_probs(&mut probs);
        r = nr;
        conf = nc;
        second = ns;
    }
    // Signs that the dense shape model already considers plausible can be
    // confirmed by their strokes (+, ×, =, ÷ are tiny blobs at small sizes).
    let (bmp, bw, bh) = glyph_mask_bitmap(g, ctx, res.tight);
    if !bmp.is_empty() && bw > 0 && bh > 0 {
        let (sr, sc) = read_sign_by_shape(&bmp, bw, bh);
        if sr != '\0' && sc >= 0.55 {
            if let Some(p) = probs.get(&sr).copied() {
                if p >= 0.08 {
                    probs.insert(sr, p * (1.0 + 4.0 * sc));
                    let (nr, nc, ns) = normalize_probs(&mut probs);
                    r = nr;
                    conf = nc;
                    second = ns;
                }
            }
        }
    }
    (r, conf, second, dist, Some(probs))
}

/// Reads a calculator key label: the whole label alphabet (letters, digits,
/// signs), so "sqrt" and "C" stay words while digits and operators are read
/// as themselves. The tiny marks use line position too.
pub(crate) fn classify_key_glyph(
    g: &Glyph,
    ctx: &GlyphCtx,
) -> (char, f64, char, f64, Option<HashMap<char, f64>>) {
    let bank = mask_bank();
    if bank.err.is_some() || g.bmp.is_empty() {
        return ('\0', 0.0, '\0', 0.0, None);
    }
    let mut use_size = true;
    let mut raw = g.raw;
    if raw.is_empty() {
        raw = g.rect;
    }
    if raw.h() <= 3 || (raw.h() <= 5 && raw.w() >= raw.h()) {
        use_size = false;
    }
    let Some(res) = classify_ref_set(g, ctx, &bank.key_refs, &bank.key_refs_by_h, use_size, 3)
    else {
        return ('\0', 0.0, '\0', 0.0, None);
    };
    let mut r = res.r;
    let mut conf = res.conf;
    let mut second = res.second;
    let dist = res.dist;
    let mut probs = res.probs;
    if apply_mark_prior(g, ctx, res.tight, &mut probs) {
        let (nr, nc, ns) = normalize_probs(&mut probs);
        r = nr;
        conf = nc;
        second = ns;
    }
    let (bmp, bw, bh) = glyph_mask_bitmap(g, ctx, res.tight);
    if !bmp.is_empty() && bw > 0 && bh > 0 {
        let (sr, sc) = read_sign_by_shape(&bmp, bw, bh);
        if sr != '\0' && sc >= 0.55 {
            if let Some(p) = probs.get(&sr).copied() {
                if p >= 0.08 {
                    probs.insert(sr, p * (1.0 + 4.0 * sc));
                    let (nr, nc, ns) = normalize_probs(&mut probs);
                    r = nr;
                    conf = nc;
                    second = ns;
                }
            }
        }
    }
    (r, conf, second, dist, Some(probs))
}

impl Glyph {
    /// Lets the glyph's rendered ink distribution decide its reading. The
    /// geometric forms still supply the entropy/grid evidence and are kept for
    /// validation, but below about 13 px they are too coarse to separate small
    /// digits and letters.
    pub(crate) fn validate_by_mask(
        &self,
        ctx: &GlyphCtx,
        mut s: GlyphScores,
        digits_expected: bool,
    ) -> GlyphScores {
        if self.bw == 0 {
            return s;
        }
        let (r, conf, probs) = if digits_expected {
            let (r, conf, _, _, probs) = classify_key_glyph(self, ctx);
            (r, conf, probs)
        } else {
            let (r, conf, _, _, probs) = classify_by_letters(self, ctx);
            (r, conf, probs)
        };
        if r == '\0' {
            return s;
        }
        if r != s.best {
            s.corrected = true;
        }
        s.best = r;
        s.conf = conf;
        s.s = probs.unwrap_or_default();
        s.validated = true;
        s.by_mask = true;
        s
    }
}

// ---- Debugging ---------------------------------------------------------------------

/// How a glyph of a line was read (the debugging tools).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DebugGlyph {
    pub rect: Rect,
    pub w: i32,
    pub h: i32,
    pub form: char,
    #[serde(rename = "formConf")]
    pub form_conf: f64,
    pub mask: char,
    #[serde(rename = "maskConf")]
    pub mask_conf: f64,
    #[serde(rename = "maskNext")]
    pub mask_next: char,
    #[serde(rename = "maskRefs")]
    pub mask_refs: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub font: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sign: String,
}

/// Reads a line's glyphs with both readers (forms and masks).
pub fn debug_read_digits(obs: &Arc<Observation>, line: Rect) -> Vec<DebugGlyph> {
    let px = pixels_reader(obs, "debug", true, false);
    let line = line.clamp(px.obs.w, px.obs.h);
    let bg = line_background(&px, line);
    let li = new_line_ink(
        &px,
        Rect::new(
            line.x0 - LINE_INK_PAD_X,
            line.y0 - LINE_INK_PAD_Y,
            line.x1 + LINE_INK_PAD_X,
            line.y1 + LINE_INK_PAD_Y,
        ),
        bg,
    );
    let line = expand_line(&li, line);
    let m = measure_line(&li, line);
    let bank = mask_bank();
    let ctx = GlyphCtx { px: &px, li: Some(&li), bg };
    let mut out = Vec::new();
    for b in segment_glyphs(&li, line, m) {
        let mut g = Glyph { rect: b, m, ..Glyph::default() };
        g.classify(&ctx);
        let fs = g.score(&ctx);
        let (r, conf, second) = classify_by_mask_in(&g, &ctx, true);
        let mut font = String::new();
        for ref_ in &bank.mask_refs {
            if ref_.r == r && ref_.f.h == g.bh {
                font = ref_.font.clone();
                break;
            }
        }
        let (bmp_s, w_s, h_s) = recut_ink(&g, &ctx);
        let f_s = measure_sign(&bmp_s, w_s, h_s);
        out.push(DebugGlyph {
            rect: b,
            w: g.bw,
            h: g.bh,
            form: fs.best,
            form_conf: fs.conf,
            mask: r,
            mask_conf: conf,
            mask_next: second,
            mask_refs: bank.mask_refs.len() as i32,
            font,
            sign: format!(
                "h{} v{} holes{} dots{} bare{} d{:.2}/{:.2} c{}",
                f_s.h_bands, f_s.v_bands, f_s.holes, f_s.dots, f_s.bare, f_s.diag0, f_s.diag1, f_s.centred
            ),
        });
    }
    out
}

/// The ink of the glyph's box grown by two pixels, cut to the ink's own
/// extent (a glyph box with a border of background around it).
pub(crate) fn recut_ink(g: &Glyph, ctx: &GlyphCtx) -> (Vec<bool>, i32, i32) {
    // The search grows well past the classified box (a cut may have lost a
    // row or two of the glyph), but not into the neighbouring glyph: half a
    // glyph's width sideways, a glyph's height up and down within the line.
    let mut r = Rect::new(g.rect.x0 - 4, g.rect.y0 - 6, g.rect.x1 + 4, g.rect.y1 + 6);
    if g.m.xh > 3 {
        r.y0 = r.y0.max(g.m.asc_top - 2);
        r.y1 = r.y1.min(g.m.desc_bot + 2);
    }
    let r = r.clamp(ctx.px.obs.w, ctx.px.obs.h);
    if r.is_empty() {
        return (g.bmp.clone(), g.bw, g.bh);
    }
    // Ink is the glyph's own tone: half of the darkest pixel's distance from
    // the background, so faint anti-aliased edges are not strokes (the
    // rendered references are cut the same way).
    let mut tone = 0;
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            tone = tone.max(glyph_tone(ctx, x, y));
        }
    }
    // Ink well past the anti-aliased edge; a grey unfocused label (a low
    // tone) spreads its darkness over more pixels, so its edge is nearer.
    // (Two fifths of the tone was tried for galculator's grey key labels:
    // it thickened a 7 px glyph's strokes until 6 and 9 lost their loops
    // and read as 5 and 1.) TH_INK_PCT overrides the share for experiments.
    let mut pct = 62;
    if tone < 170 {
        pct = 48;
    }
    if let Ok(v) = std::env::var("TH_INK_PCT") {
        if let Ok(n) = v.parse::<i32>() {
            if (10..=90).contains(&n) {
                pct = n;
            }
        }
    }
    let mut thr = 40.max(tone * pct / 100);
    if tone < 170 {
        thr = 35.max(tone * pct / 100);
    }
    let ink = |x: i32, y: i32| -> bool { g.ink(ctx, x, y, thr) };
    let mut box_ = Rect::new(r.x1, r.y1, 0, 0);
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            if ink(x, y) {
                box_.x0 = box_.x0.min(x);
                box_.y0 = box_.y0.min(y);
                box_.x1 = box_.x1.max(x + 1);
                box_.y1 = box_.y1.max(y + 1);
            }
        }
    }
    if box_.is_empty() || box_.w() > 60 || box_.h() > 48 {
        return (g.bmp.clone(), g.bw, g.bh);
    }
    let (w, h) = (box_.w(), box_.h());
    let mut bmp = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            bmp[(y * w + x) as usize] = ink(box_.x0 + x, box_.y0 + y);
        }
    }
    (bmp, w, h)
}

/// A glyph's ink as text rows (the debugging tools).
pub fn debug_glyph_bitmap(obs: &Arc<Observation>, r: Rect) -> Vec<String> {
    let px = pixels_reader(obs, "debug", false, false);
    let bg = line_background(&px, r.pad(6));
    let mut out = Vec::new();
    for y in r.y0..r.y1 {
        let mut row = String::with_capacity(r.w().max(0) as usize);
        for x in r.x0..r.x1 {
            let d = dist(px.at(x, y), bg);
            if d > 90 {
                row.push('#');
            } else if d > 45 {
                row.push('+');
            } else if d > 20 {
                row.push('.');
            } else {
                row.push(' ');
            }
        }
        out.push(row);
    }
    out
}

// ---- Reading a calculator display --------------------------------------------------

/// Reads the number written in a display rect (a calculator's display): the
/// glyphs are segmented and read by the same ink-distribution model as every
/// other line, restricted to the digit/operator alphabet.
pub fn read_digits_in(obs: &Arc<Observation>, r: Rect) -> String {
    if mask_bank().err.is_some() {
        return String::new();
    }
    let r = r.clamp(obs.w, obs.h);
    if r.w() < 6 || r.h() < 6 {
        return String::new();
    }
    let px = pixels_reader(obs, "verify", true, true);
    let bg = line_background(&px, r);
    // A display rect is often the whole display box (its frame lines, empty
    // field and digits): find the rows of ink the lines are on, ignoring the
    // frame's columns and rules, and read them. A display box may hold more
    // than the number: xcalc puts its digits on the top line and its mode
    // labels (DEG DEC, RAD/GRAD, HEX/OCT/BIN) at the bottom of the same box.
    // The first line that reads as a number wins; a line that reads as
    // letters (the mode labels) is never taken for the number.
    let mut bands = digit_row_bands(&px, r, bg);
    if bands.is_empty() {
        bands = vec![r];
    }
    let mut first = String::new();
    for band in bands {
        let text: String = read_line(&px, band, None).text.replace(' ', "");
        if text.is_empty() {
            continue;
        }
        if is_numeric_reading(&text) {
            return text;
        }
        // The window's menu bar row ("File Edit View Calculator Help") sits
        // right under the header, and a display box that reaches up over it
        // reads the menu names: they are never the display's value. A menu-row
        // reading never overrides the number the display shows.
        if menu_row_reading(&text) || band_in_menu_bar(obs, band) {
            continue;
        }
        if first.is_empty() {
            first = text;
        }
    }
    first
}

/// Counts how many menu-bar words a text contains (Go's `countMenuWords`,
/// defined in calculator.go; kept here so the display reader does not depend
/// on the calculator module).
fn count_menu_words(text: &str) -> i32 {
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

/// Reports whether a line read off a display box is a window's menu bar
/// ("File Edit View Calculator Help") rather than a value: several menu names
/// and no digit at all.
pub(crate) fn menu_row_reading(text: &str) -> bool {
    if text.is_empty() || is_numeric_reading(text) {
        return false;
    }
    for r in text.chars() {
        if r.is_ascii_digit() {
            return false;
        }
    }
    count_menu_words(text) >= 2
}

/// Reports whether a row band lies in a menu bar the frame knows (the
/// calculator parts prober marks the window's menu bar row, right under the
/// header).
fn band_in_menu_bar(obs: &Observation, band: Rect) -> bool {
    if band.is_empty() {
        return false;
    }
    for e in obs.evidence("ui.menu-bar") {
        if e.rect.is_empty() {
            continue;
        }
        if band.intersection(&e.rect).area() * 2 >= band.area() && band.h() <= e.rect.h() + 10 {
            return true;
        }
    }
    false
}

/// Reports whether a display reading is a number with the signs a calculator
/// shows ("25", "-3.5", "1,234", "5×3"): at least one digit and nothing but
/// digits, signs and separators.
pub(crate) fn is_numeric_reading(s: &str) -> bool {
    let mut digits = 0;
    for r in s.chars() {
        if r.is_ascii_digit() {
            digits += 1;
        } else if ".,+-*/%=()×÷−".contains(r) {
            // a sign or separator
        } else {
            return false;
        }
    }
    digits > 0
}

/// Returns the row bands of ink a display rect holds, top to bottom, tallest
/// first (a stable order for equal heights): frame columns (ink over the
/// whole height) and horizontal rules (ink across the whole width) are left
/// out, and a band's x extent is the ink's own.
pub(crate) fn digit_row_bands(px: &Pixels, r: Rect, bg: Rgb) -> Vec<Rect> {
    let w = r.w();
    let h = r.h();
    if w < 2 || h < 2 {
        return Vec::new();
    }
    let mut ink = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            ink[(y * w + x) as usize] = dist(px.at(r.x0 + x, r.y0 + y), bg) > 36;
        }
    }
    // A frame column is a line the height of the box: its ink count is a
    // large share of the tallest column in the rect. A glyph's stroke is
    // shorter than the box (the box has padding above and below the digits),
    // and the oval's side reaches most rows while the arc's mid columns do
    // not — the remaining columns still hold the band together.
    let mut col_count = vec![0i32; w as usize];
    let mut max_col = 0;
    for x in 0..w {
        let mut n = 0;
        for y in 0..h {
            if ink[(y * w + x) as usize] {
                n += 1;
            }
        }
        col_count[x as usize] = n;
        max_col = max_col.max(n);
    }
    let mut frame_col = vec![false; w as usize];
    let mut non_frame = 0;
    let lim = (max_col * 55 + 99) / 100;
    for x in 0..w {
        if col_count[x as usize] >= lim && col_count[x as usize] * 2 >= h {
            frame_col[x as usize] = true;
        } else {
            non_frame += 1;
        }
    }
    if non_frame == 0 {
        return Vec::new();
    }
    let mut rows = vec![0i32; h as usize];
    let mut rule = vec![false; h as usize];
    for y in 0..h {
        let mut n = 0;
        for x in 0..w {
            if frame_col[x as usize] || !ink[(y * w + x) as usize] {
                continue;
            }
            n += 1;
        }
        rows[y as usize] = n;
        rule[y as usize] = n * 100 >= non_frame * 70;
    }
    // Every contiguous run of ink rows that are not rules: the lines of the
    // display box.
    let mut out: Vec<Rect> = Vec::new();
    let mut y = 0;
    while y < h {
        if rows[y as usize] == 0 || rule[y as usize] {
            y += 1;
            continue;
        }
        let y0 = y;
        while y < h && rows[y as usize] > 0 && !rule[y as usize] {
            y += 1;
        }
        if y - y0 < 2 {
            continue;
        }
        // The ink's x extent inside the band.
        let mut x0 = w;
        let mut x1 = 0;
        for yy in y0..y {
            for x in 0..w {
                if frame_col[x as usize] || !ink[(yy * w + x) as usize] {
                    continue;
                }
                x0 = x0.min(x);
                x1 = x1.max(x + 1);
            }
        }
        if x1 > x0 {
            out.push(Rect::new(r.x0 + x0, r.y0 + y0, r.x0 + x1, r.y0 + y));
        }
    }
    // Tallest first; the sort is stable, so equal heights stay top to bottom.
    out.sort_by(|a, b| b.h().cmp(&a.h()));
    out
}

// ---- Sign shapes -------------------------------------------------------------------

/// What a sign is made of as geometric primitives: strokes across, strokes
/// down, diagonals, dots — the concept space's description of the glyph (an
/// attribute of its glyph concept, seeded in `symbol_for`), read by
/// `read_sign_by_shape`. A sign a few pixels tall is better told by its
/// strokes than by font masks (× and + are one blob apart at 5 px; a grey key
/// label's − is three pixels of dash).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct GlyphShape {
    /// Strokes across.
    #[serde(rename = "hStrokes")]
    pub h: i32,
    /// Strokes down.
    #[serde(rename = "vStrokes")]
    pub v: i32,
    /// Diagonals inked.
    #[serde(rename = "diagonals")]
    pub diag: i32,
    /// Dots besides the strokes.
    pub dots: i32,
    /// Strokes across/down may be there (an asterisk has six arms).
    #[serde(rename = "anyAxes", default, skip_serializing_if = "is_false")]
    pub any_axes: bool,
    /// Ink expected off the strokes (an asterisk's arms; a + has none).
    pub arms: i32,
    /// The diagonals need not show (a five-pixel asterisk is a + with arms).
    #[serde(rename = "anyDiag", default, skip_serializing_if = "is_false")]
    pub any_diag: bool,
    /// Single pixels off the strokes are its arms' tips, not dots.
    #[serde(rename = "anyDots", default, skip_serializing_if = "is_false")]
    pub any_dots: bool,
    /// The sign is a dot itself.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dot: bool,
    /// Width / height, the least.
    #[serde(rename = "aspectLo")]
    pub aspect_lo: f64,
    /// Width / height, the most.
    #[serde(rename = "aspectHi")]
    pub aspect_hi: f64,
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Lists the sign shapes in a fixed order (the map alone would make '-' and
/// '−' tie nondeterministically, so the plain hyphen is canonical).
const SIGN_SHAPE_ORDER: [char; 9] = ['+', '-', '=', '×', '*', '÷', '/', '%', '.'];

/// The signs a calculator's keys show, by their strokes.
pub fn glyph_shapes() -> &'static HashMap<char, GlyphShape> {
    static SHAPES: OnceLock<HashMap<char, GlyphShape>> = OnceLock::new();
    SHAPES.get_or_init(|| {
        let mut m: HashMap<char, GlyphShape> = HashMap::new();
        m.insert('+', GlyphShape { h: 1, v: 1, aspect_lo: 0.6, aspect_hi: 1.6, ..GlyphShape::default() });
        m.insert('-', GlyphShape { h: 1, aspect_lo: 1.8, aspect_hi: 12.0, ..GlyphShape::default() });
        m.insert('−', GlyphShape { h: 1, aspect_lo: 1.8, aspect_hi: 12.0, ..GlyphShape::default() });
        m.insert('=', GlyphShape { h: 2, aspect_lo: 1.5, aspect_hi: 12.0, ..GlyphShape::default() });
        m.insert('×', GlyphShape { diag: 2, aspect_lo: 0.6, aspect_hi: 1.6, ..GlyphShape::default() });
        // An asterisk: six arms — across, down and both diagonals; at five
        // pixels tall the diagonals are single pixels off the strokes.
        m.insert(
            '*',
            GlyphShape {
                diag: 2,
                any_axes: true,
                any_dots: true,
                arms: 2,
                aspect_lo: 0.5,
                aspect_hi: 1.8,
                ..GlyphShape::default()
            },
        );
        m.insert('÷', GlyphShape { h: 1, dots: 2, aspect_lo: 0.6, aspect_hi: 1.6, ..GlyphShape::default() });
        m.insert('/', GlyphShape { diag: 1, aspect_lo: 0.2, aspect_hi: 0.8, ..GlyphShape::default() });
        m.insert('%', GlyphShape { diag: 1, dots: 2, aspect_lo: 0.5, aspect_hi: 2.0, ..GlyphShape::default() });
        m.insert('.', GlyphShape { dot: true, ..GlyphShape::default() });
        m
    })
}

/// The glyph shape of one sign rune, if it has one.
pub fn glyph_shape(r: char) -> Option<&'static GlyphShape> {
    glyph_shapes().get(&r)
}

/// Measures a glyph's ink: bands of rows (columns) that are strokes (six
/// tenths of the width inked), the two diagonals' ink, the connected pieces
/// and the dots among them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SignFeatures {
    pub h_bands: i32,
    pub v_bands: i32,
    pub comps: i32,
    pub dots: i32,
    /// Enclosed background (a digit's loops; no sign has one).
    pub holes: i32,
    /// Ink off the strokes (an asterisk's arms).
    pub bare: i32,
    pub diag0: f64,
    pub diag1: f64,
    /// The strokes cross the middle of the glyph.
    pub centred: bool,
}

pub(crate) fn measure_sign(bmp: &[bool], w: i32, h: i32) -> SignFeatures {
    let mut f = SignFeatures::default();
    if w <= 0 || h <= 0 || bmp.len() < (w * h) as usize {
        return f;
    }
    let mut row_band = vec![false; h as usize];
    let mut col_band = vec![false; w as usize];
    for y in 0..h {
        let mut n = 0;
        for x in 0..w {
            if bmp[(y * w + x) as usize] {
                n += 1;
            }
        }
        if w >= 4 && n as f64 / w as f64 >= 0.6 {
            row_band[y as usize] = true;
        }
    }
    for x in 0..w {
        let mut n = 0;
        for y in 0..h {
            if bmp[(y * w + x) as usize] {
                n += 1;
            }
        }
        if h >= 4 && n as f64 / h as f64 >= 0.6 {
            col_band[x as usize] = true;
        }
    }
    let bands = |v: &[bool]| -> (i32, f64) {
        let mut n = 0;
        let mut first = -1;
        let mut last = -1;
        let mut sum = 0i64;
        for (i, b) in v.iter().enumerate() {
            if *b {
                if i == 0 || !v[i - 1] {
                    n += 1;
                }
                if first < 0 {
                    first = i as i32;
                }
                last = i as i32;
                sum += i as i64;
            }
        }
        if n == 0 {
            return (0, 0.0);
        }
        (n, sum as f64 / (last - first + 1) as f64)
    };
    let (hb, hc) = bands(&row_band);
    let (vb, vc) = bands(&col_band);
    f.h_bands = hb;
    f.v_bands = vb;
    // The ink off the strokes.
    let mut bare = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let b = bmp[(y * w + x) as usize] && !row_band[y as usize] && !col_band[x as usize];
            bare[(y * w + x) as usize] = b;
            if b {
                f.bare += 1;
            }
        }
    }
    // The strokes cross the middle: a + has its bar at mid-height and its
    // stem at mid-width; a 4's stem is to the right, a t's bar is high.
    f.centred = (f.h_bands == 0 || (hc - (h - 1) as f64 / 2.0).abs() <= h as f64 * 0.25)
        && (f.v_bands == 0 || (vc - (w - 1) as f64 / 2.0).abs() <= w as f64 * 0.25);
    // A diagonal's ink is the longest unbroken run along it, measured off
    // the strokes (the bar and the stem of a + are not its diagonals): a
    // slash is one stroke from corner to corner; the dots of a % lie on the
    // other diagonal in two short pieces, which is not a stroke.
    let diag = |x0: i32, y0: i32, dx: i32| -> f64 {
        let mut n = 0;
        let mut best = 0;
        let mut run = 0;
        for i in 0..h {
            let x = x0 + dx * i;
            let y = y0 + i;
            if x < 0 || x >= w || y < 0 || y >= h {
                continue;
            }
            n += 1;
            let mut here = false;
            for b in -1..=1 {
                let xx = x + b;
                if xx >= 0 && xx < w && bare[(y * w + xx) as usize] {
                    here = true;
                    break;
                }
            }
            if here {
                run += 1;
                best = best.max(run);
            } else {
                run = 0;
            }
        }
        if n == 0 {
            return 0.0;
        }
        best as f64 / n as f64
    };
    f.diag0 = diag(0, 0, 1); // top-left to bottom-right
    f.diag1 = diag(w - 1, 0, -1); // top-right to bottom-left
    // Connected pieces (eight-connected) and the dots among them.
    let mut seen = vec![false; (w * h) as usize];
    let mut sizes: Vec<i32> = Vec::new();
    for i in 0..(w * h) as usize {
        if !bmp[i] || seen[i] {
            continue;
        }
        let mut stack: Vec<usize> = vec![i];
        let mut n = 0;
        seen[i] = true;
        while let Some(p) = stack.pop() {
            n += 1;
            let px = (p as i32) % w;
            let py = (p as i32) / w;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let x = px + dx;
                    let y = py + dy;
                    if x < 0 || x >= w || y < 0 || y >= h {
                        continue;
                    }
                    let q = (y * w + x) as usize;
                    if bmp[q] && !seen[q] {
                        seen[q] = true;
                        stack.push(q);
                    }
                }
            }
        }
        sizes.push(n);
    }
    f.comps = sizes.len() as i32;
    // Holes: background pieces that do not reach the border (8 has two,
    // 0 6 9 one; no sign has any).
    let mut bg_seen = vec![false; (w * h) as usize];
    for i in 0..(w * h) as usize {
        if bmp[i] || bg_seen[i] {
            continue;
        }
        let mut stack: Vec<usize> = vec![i];
        let mut touches = false;
        bg_seen[i] = true;
        while let Some(p) = stack.pop() {
            let px = (p as i32) % w;
            let py = (p as i32) / w;
            if px == 0 || py == 0 || px == w - 1 || py == h - 1 {
                touches = true;
            }
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let x = px + dx;
                    let y = py + dy;
                    if x < 0 || x >= w || y < 0 || y >= h {
                        continue;
                    }
                    let q = (y * w + x) as usize;
                    if !bmp[q] && !bg_seen[q] {
                        bg_seen[q] = true;
                        stack.push(q);
                    }
                }
            }
        }
        if !touches {
            f.holes += 1;
        }
    }
    let mut biggest = 0;
    for n in &sizes {
        biggest = biggest.max(*n);
    }
    for n in &sizes {
        if *n <= 3 && *n != biggest {
            f.dots += 1;
        }
    }
    f
}

/// Reads a small glyph as a sign by its strokes against the concept space's
/// description of each sign; the reading and how well it matched (0 when
/// nothing fits well enough or two signs fit alike).
pub(crate) fn read_sign_by_shape(bmp: &[bool], w: i32, h: i32) -> (char, f64) {
    if bmp.len() != (w * h) as usize || w < 1 || h < 1 || h > 16 || w > 20 {
        return ('\0', 0.0);
    }
    let mut ink = 0;
    for b in bmp {
        if *b {
            ink += 1;
        }
    }
    if ink == 0 {
        return ('\0', 0.0);
    }
    // Blobs: a row of pixels is a minus, a few pixels a dot (the masks have
    // no reading for either at this size).
    if h == 1 && w >= 3 {
        return ('-', 0.75);
    }
    if w <= 3 && h <= 3 {
        if ink <= 6 {
            return ('.', 0.7);
        }
        return ('\0', 0.0);
    }
    if h <= 2 && w >= 3 && w >= h * 2 {
        return ('-', 0.75);
    }
    if w <= 2 && h >= 3 {
        return ('\0', 0.0); // a bar: no sign here
    }
    let f = measure_sign(bmp, w, h);
    if f.holes > 0 {
        return ('\0', 0.0); // a loop is a digit's (0 6 8 9), never a sign's
    }
    let mut diag = 0;
    if f.diag0 >= 0.5 {
        diag += 1;
    }
    if f.diag1 >= 0.5 {
        diag += 1;
    }
    let aspect = w as f64 / h as f64;
    let shapes = glyph_shapes();
    let mut fits: Vec<(char, f64)> = Vec::new();
    for r in SIGN_SHAPE_ORDER {
        let Some(sh) = shapes.get(&r) else {
            continue;
        };
        if sh.dot {
            continue;
        }
        let mut s = 1.0;
        if !sh.any_axes {
            s -= 0.35 * abs64(f.h_bands - sh.h) as f64;
            s -= 0.35 * abs64(f.v_bands - sh.v) as f64;
        } else if f.h_bands == 0 && f.v_bands == 0 {
            s -= 0.2; // an asterisk has an arm across or down; a × has none
        }
        // An asterisk so small (eight pixels or less) that its diagonals are
        // a few single pixels off its strokes: its arms say it; every other
        // sign is read by its diagonals.
        if sh.arms > 0
            && f.h_bands >= 1
            && f.v_bands >= 1
            && (f.bare >= sh.arms || f.dots >= 1)
            && f.bare <= 2 * sh.arms + 2
            && h <= 8
            && w <= 8
        {
            // At 6 px an asterisk's arms are single pixels off its strokes;
            // its arms say it even when the diagonals do not register.
            s -= 0.15 * abs64(diag - sh.diag) as f64;
        } else {
            s -= 0.4 * abs64(diag - sh.diag) as f64;
        }
        if !sh.any_dots {
            s -= 0.3 * abs64(f.dots - sh.dots) as f64;
        }
        if aspect < sh.aspect_lo || aspect > sh.aspect_hi {
            s -= 0.5;
        }
        if (sh.h > 0 && sh.v > 0) && !f.centred {
            s -= 0.6; // the strokes of a + cross the middle; a 4's or a t's do not
        }
        // A sign made of strokes has no ink off them (a + has none off its
        // bar and stem; a sign with dots has its dots off them).
        if sh.arms == 0 && sh.dots == 0 && (sh.h > 0 || sh.v > 0) && (f.bare >= 3 || f.dots >= 1) {
            s -= 0.5;
        }
        fits.push((r, clamp(s, 0.0, 1.0)));
    }
    fits.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    if fits.is_empty() || fits[0].1 < 0.55 {
        return ('\0', 0.0);
    }
    if fits.len() > 1 && fits[0].1 - fits[1].1 < 0.15 {
        return ('\0', 0.0);
    }
    (fits[0].0, round(fits[0].1, 2.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_render::render_text;

    fn bitmap(rows: &[&str]) -> (Vec<bool>, i32, i32) {
        let h = rows.len() as i32;
        let w = rows[0].len() as i32;
        let mut b = vec![false; (w * h) as usize];
        for (y, row) in rows.iter().enumerate() {
            for (x, c) in row.chars().enumerate() {
                b[y * w as usize + x] = c == '#';
            }
        }
        (b, w, h)
    }

    #[test]
    fn read_digits_in() {
        // The Go test's synthetic displays: the whole display rect is handed
        // in and the reader finds the digits' row band.
        for text in ["0", "1234", "1234.56", "-42", "3.14159265", "2026-12-29", "1,234.50"] {
            let Some((obs, box_)) = render_text(
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
                24,
                text,
            ) else {
                continue; // font not installed
            };
            assert_eq!(super::read_digits_in(&obs, box_), text, "read_digits_in({text:?})");
        }
    }

    #[test]
    fn read_digits_in_rejects_small_or_empty_rects() {
        let Some((obs, _box)) = render_text(
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            24,
            "42",
        ) else {
            return;
        };
        assert_eq!(super::read_digits_in(&obs, Rect::new(0, 0, 5, 5)), "");
        assert_eq!(super::read_digits_in(&obs, Rect::default()), "");
    }

    #[test]
    fn menu_row_reading_recognizes_menu_bars() {
        assert!(menu_row_reading("FileEditVewCalculatorHelp"));
        assert!(menu_row_reading("FileEditVew"));
        // Numbers and number-like readings are not menu rows.
        assert!(!menu_row_reading("96"));
        assert!(!menu_row_reading("-3.5"));
        assert!(!menu_row_reading(""));
        // A single menu word is too little.
        assert!(!menu_row_reading("File"));
        // A digit mixed in disqualifies the reading.
        assert!(!menu_row_reading("File Edit 2"));
    }

    #[test]
    fn numeric_reading_needs_a_digit_and_only_digit_signs() {
        for s in ["25", "-3.5", "1,234", "5×3", "0", "(12+3)/4", "1,234.50"] {
            assert!(is_numeric_reading(s), "{s:?} should be numeric");
        }
        for s in ["", ".", "-", "abc", "12a", "1/2x", "5 3"] {
            assert!(!is_numeric_reading(s), "{s:?} should not be numeric");
        }
    }

    #[test]
    fn sign_shapes_are_the_calculator_keys() {
        let shapes = glyph_shapes();
        assert_eq!(shapes[&'+'].h, 1);
        assert_eq!(shapes[&'+'].v, 1);
        assert_eq!(shapes[&'-'].h, 1);
        assert_eq!(shapes[&'-'].aspect_lo, 1.8);
        assert_eq!(shapes[&'='].h, 2);
        assert_eq!(shapes[&'×'].diag, 2);
        assert_eq!(shapes[&'÷'].dots, 2);
        assert!(shapes[&'.'].dot);
        assert!(glyph_shape('+').is_some());
        assert!(glyph_shape('z').is_none());
        // '-' and '−' share their geometry; the plain hyphen is canonical.
        assert_eq!(glyph_shape('-').unwrap().h, glyph_shape('−').unwrap().h);
    }

    #[test]
    fn measures_a_plus_sign() {
        let (b, w, h) = bitmap(&["..#..", "..#..", "#####", "..#..", "..#.."]);
        let f = measure_sign(&b, w, h);
        assert_eq!(f.h_bands, 1);
        assert_eq!(f.v_bands, 1);
        assert_eq!(f.comps, 1);
        assert_eq!(f.dots, 0);
        assert_eq!(f.holes, 0);
        assert_eq!(f.bare, 0);
        assert!(f.centred);
        assert_eq!(read_sign_by_shape(&b, w, h), ('+', 1.0));
    }

    #[test]
    fn measures_an_equals_sign() {
        let (b, w, h) = bitmap(&["######", "......", "######"]);
        let f = measure_sign(&b, w, h);
        assert_eq!(f.h_bands, 2);
        assert_eq!(f.v_bands, 0, "the bars leave the end columns mostly empty");
        assert_eq!(f.comps, 2);
        assert_eq!(f.holes, 0);
        assert_eq!(read_sign_by_shape(&b, w, h), ('=', 1.0));
    }

    #[test]
    fn reads_small_blobs_as_signs() {
        // A row of pixels is a minus.
        let (b, w, h) = bitmap(&["####"]);
        assert_eq!(read_sign_by_shape(&b, w, h), ('-', 0.75));
        // A few pixels are a dot.
        let (b, w, h) = bitmap(&["##", "##"]);
        assert_eq!(read_sign_by_shape(&b, w, h), ('.', 0.7));
        // A two-row bar is a minus too.
        let (b, w, h) = bitmap(&["#####", "#####"]);
        assert_eq!(read_sign_by_shape(&b, w, h), ('-', 0.75));
        // A vertical bar is no sign.
        let (b, w, h) = bitmap(&["#", "#", "#", "#"]);
        assert_eq!(read_sign_by_shape(&b, w, h), ('\0', 0.0));
        // A loop is a digit's, never a sign's.
        let (b, w, h) = bitmap(&["###", "#.#", "###"]);
        let f = measure_sign(&b, w, h);
        assert_eq!(f.holes, 1);
        assert_eq!(read_sign_by_shape(&b, w, h), ('\0', 0.0));
        // Nothing inked: nothing read.
        let (b, w, h) = bitmap(&["...", "...", "..."]);
        assert_eq!(read_sign_by_shape(&b, w, h), ('\0', 0.0));
    }

    #[test]
    fn reads_times_and_divide_signs() {
        let (b, w, h) = bitmap(&["#...#", ".#.#.", "..#..", ".#.#.", "#...#"]);
        assert_eq!(read_sign_by_shape(&b, w, h), ('×', 1.0));
        // Dots above and below a full-width bar, in a tall enough box that the
        // centre column is not a stroke.
        let (b, w, h) = bitmap(&[
            "....#....",
            "....#....",
            ".........",
            ".........",
            "#########",
            ".........",
            ".........",
            "....#....",
            "....#....",
        ]);
        assert_eq!(read_sign_by_shape(&b, w, h), ('÷', 1.0));
    }

    #[test]
    fn digit_row_bands_find_rows_and_ignore_frames() {
        let mut f = Frame::filled(60, 40, [255, 255, 255, 255]);
        let ink = [0, 0, 0, 255];
        // A frame column over the whole height.
        for y in 0..40 {
            f.set(0, y, ink);
        }
        // A horizontal rule across the width.
        for x in 2..58 {
            f.set(x, 20, ink);
        }
        // Two bands of ink: a small one above the rule, a taller one below.
        for y in 5..13 {
            for x in 10..20 {
                f.set(x, y, ink);
            }
        }
        for y in 25..36 {
            for x in 10..30 {
                f.set(x, y, ink);
            }
        }
        let obs = Observation::new_shared(1, Some(Arc::new(f)), None);
        let px = pixels_reader(&obs, "test", false, false);
        let bands = digit_row_bands(&px, Rect::new(0, 0, 60, 40), Rgb::new(255, 255, 255));
        assert_eq!(bands, vec![Rect::new(10, 25, 30, 36), Rect::new(10, 5, 20, 13)]);
        // A blank area has no bands.
        let blank = Frame::filled(30, 20, [255, 255, 255, 255]);
        let bobs = Observation::new_shared(1, Some(Arc::new(blank)), None);
        let bpx = pixels_reader(&bobs, "test", false, false);
        assert!(digit_row_bands(&bpx, Rect::new(0, 0, 30, 20), Rgb::new(255, 255, 255)).is_empty());
    }

    #[test]
    fn reads_key_labels_by_mask() {
        // A standalone rendered digit is read as that digit by the key reader.
        let Some((obs, box_)) = render_text("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 24, "7")
        else {
            return;
        };
        let px = pixels_reader(&obs, "test", true, false);
        let bg = line_background(&px, box_.pad(6));
        let li = new_line_ink(&px, box_, bg);
        let line = expand_line(&li, box_);
        let m = measure_line(&li, line);
        let ctx = GlyphCtx { px: &px, li: Some(&li), bg };
        for b in segment_glyphs(&li, line, m) {
            let mut g = Glyph { rect: b, m, ..Glyph::default() };
            g.classify(&ctx);
            let (r, conf, _) = classify_by_mask_in(&g, &ctx, true);
            assert_eq!(r, '7');
            assert!(conf > 0.5, "conf {conf}");
            assert_eq!(
                lookalike_digit('O'),
                '0',
                "the oval of an O stands for a 0 on a key"
            );
        }
    }
}
