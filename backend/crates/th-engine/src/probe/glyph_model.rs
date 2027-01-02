//! Port of `backend/internal/execution-engine/concept-space/v1/glyph_model.go`.
//!
//! The glyph shape model: a glyph is represented as a small probability map
//! (how much ink, 0..1 after anti-aliasing, falls in each cell of a 12×16 grid
//! over its tight bounding box). The references are the same distributions
//! rendered with the fonts installed on the machine; a reading is the rune
//! whose rendered distribution lies closest, weighted by the line's x-height
//! and cap-height so a 14 px capital does not match a 20 px lowercase glyph.

use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::*;

// Local copies of the Go package helpers used here (a module-level item
// shadows any glob-imported one, so a shared `round`/`clamp`/`abs64` from
// `probers.rs` never conflicts).

/// Rounds to `digits` decimal places (Go's `round`: half away from zero for
/// positive values, truncating toward zero after adding 0.5).
fn round(v: f64, digits: f64) -> f64 {
    let mut p = 1.0;
    let n = digits as i32;
    for _ in 0..n {
        p *= 10.0;
    }
    ((v * p + 0.5) as i64) as f64 / p
}

/// Clamps `v` to `[lo, hi]`.
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// The absolute value of an integer.
fn abs64(v: i32) -> i32 {
    if v < 0 {
        -v
    } else {
        v
    }
}

// ---- Font rendering (the Rust counterpart of Go's x/image/font face) --------

/// The engine's own font (JetBrains Mono), embedded in the binary: it is the
/// font the entropy reference is measured with and a shape reference like any
/// other.
pub(crate) const EMBEDDED_FONT: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf");

/// A parsed TrueType/OpenType font with its unscaled metrics (Go's
/// `*opentype.Font`). Cloning is cheap (the font data is shared).
#[derive(Clone)]
pub(crate) struct ParsedFont {
    font: FontArc,
    units_per_em: f32,
    height_unscaled: f32,
}

impl ParsedFont {
    /// Parses a font file.
    pub fn parse(raw: &[u8]) -> Result<ParsedFont, ab_glyph::InvalidFont> {
        let font = FontArc::try_from_vec(raw.to_vec())?;
        let units_per_em = font.units_per_em().unwrap_or(1000.0);
        let height_unscaled = match font.height_unscaled() {
            h if h > 0.0 => h,
            _ => 1.0,
        };
        Ok(ParsedFont { font, units_per_em, height_unscaled })
    }

    /// A face of this font at a pixel size (Go's
    /// `opentype.NewFace(f, &opentype.FaceOptions{Size: px, DPI: 72, Hinting: HintingNone})`):
    /// an em of `px` pixels.
    pub fn face(&self, px: i32) -> GlyphFace {
        // ab_glyph's PxScale is the text height (ascent - descent), while
        // Go's DPI 72 size is the em: convert so one em is `px` pixels.
        let scale = PxScale::from(px as f32 * self.height_unscaled / self.units_per_em);
        GlyphFace {
            font: self.font.clone(),
            scale,
            upem: self.units_per_em,
        }
    }
}

/// A font at a pixel size: draws glyphs black over a frame (the counterpart of
/// Go's `font.Face` + `font.Drawer` at `fixed.P(x, y)`).
#[derive(Clone)]
pub(crate) struct GlyphFace {
    font: FontArc,
    scale: PxScale,
    /// The font's units per em (Go's `Font.UnitsPerEm()`), for the
    /// Go-faithful 26.6 outline scaling below.
    upem: f32,
}

impl GlyphFace {
    /// The ascent in whole pixels, rounded up (Go's `Metrics().Ascent.Ceil()`).
    pub fn ascent_ceil(&self) -> i32 {
        self.ascent().ceil() as i32
    }

    /// The ascent in pixels (fractional).
    pub fn ascent(&self) -> f32 {
        let scaled = self.font.as_scaled(self.scale);
        scaled.ascent()
    }

    /// The horizontal advance of a rune in pixels (Go's `face.GlyphAdvance`,
    /// which rounds to the 1/64 px fixed-point grid).
    ///
    /// The ab_glyph text painter below (`advance`/`kern`/`draw_string`/
    /// `draw_char`) is now only used to draw synthetic screens in tests: the
    /// glyph mask bank itself renders through the Go-faithful
    /// `go_glyph_mask` above.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn advance(&self, r: char) -> f32 {
        let scaled = self.font.as_scaled(self.scale);
        let adv = scaled.h_advance(self.font.glyph_id(r));
        (adv * 64.0).round() / 64.0
    }

    /// The kerning between two runes in pixels (Go's `face.Kern`, rounded to
    /// 1/64 px).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn kern(&self, prev: char, next: char) -> f32 {
        let scaled = self.font.as_scaled(self.scale);
        let k = scaled.kern(self.font.glyph_id(prev), self.font.glyph_id(next));
        (k * 64.0).round() / 64.0
    }

    /// Draws a string black on the frame with its baseline origin at (`dot_x`,
    /// `dot_y`), advancing and kerning like Go's `font.Drawer.DrawString`.
    /// Returns the pen position after the last rune.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn draw_string(&self, frame: &mut Frame, text: &str, dot_x: f32, dot_y: f32) -> f32 {
        let mut x = dot_x;
        let mut prev: Option<char> = None;
        for c in text.chars() {
            if let Some(p) = prev {
                x += self.kern(p, c);
            }
            let id = self.font.glyph_id(c);
            if id.0 == 0 {
                continue;
            }
            self.draw_char(frame, c, x, dot_y);
            x += self.advance(c);
            prev = Some(c);
        }
        x
    }

    /// Draws one rune in black (alpha coverage over the existing pixels) with
    /// its baseline origin at pixel position (`dot_x`, `dot_y`); the position
    /// may be fractional (sub-pixel phase). A rune the font has no glyph for
    /// draws nothing (Go's `font.Face.Glyph` returns `ok == false`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn draw_char(&self, frame: &mut Frame, r: char, dot_x: f32, dot_y: f32) {
        let id = self.font.glyph_id(r);
        if id.0 == 0 {
            return;
        }
        let glyph = id.with_scale_and_position(self.scale, ab_glyph::point(dot_x, dot_y));
        let Some(outlined) = self.font.outline_glyph(glyph) else {
            return;
        };
        // `draw` reports pixel offsets inside the glyph's pixel bounds.
        let bounds = outlined.px_bounds();
        let bx = bounds.min.x as i32;
        let by = bounds.min.y as i32;
        outlined.draw(|gx, gy, coverage| {
            let x = bx + gx as i32;
            let y = by + gy as i32;
            if !frame.contains(x, y) {
                return;
            }
            let c = coverage.clamp(0.0, 1.0) as f32;
            let f = 1.0 - c;
            let p = frame.at(x, y);
            // Source-over of black over the destination (Go's draw.over with a
            // uniform black source and an alpha mask).
            let r = (p[0] as f32 * f).round().clamp(0.0, 255.0) as u8;
            let g = (p[1] as f32 * f).round().clamp(0.0, 255.0) as u8;
            let b = (p[2] as f32 * f).round().clamp(0.0, 255.0) as u8;
            frame.set(x, y, [r, g, b, 255]);
        });
    }
}

// ---- The Go-faithful glyph rasteriser ------------------------------------------
//
// Go renders glyphs with `golang.org/x/image/font/opentype` on top of
// `x/image/vector`'s fixed-point rasteriser: the glyph outline is loaded in
// 26.6 fixed point (sfnt rounds every point to 1/64 px), the glyph's bounds
// and dot bias are 26.6 integers, and the area accumulation is 9-bit fixed
// point truncated to 8 bits. ab_glyph's float rasteriser agrees with it in
// the glyph's box and within ~2/255 of coverage, which is enough to flip a
// pixel at the reference entropy's ink threshold and — through
// `dominantColor`'s 8-level colour buckets — a whole 4×3 ink-grid cell.
// The port below reproduces Go's coverage masks bit for bit (checked against
// Go for all 94 reference glyphs at 8, 12, 16, 24, 32 and 48 px), so the
// reference table in `reference.rs` is Go's table.
//
// Port of: x/image/font/opentype.(*Face).Glyph, x/image/font/sfnt's scale(),
// and x/image/vector's fixed-point rasteriser (raster_fixed.go, vector.go).

/// A glyph's 8-bit coverage mask as Go's `font.Face.Glyph` returns it: the
/// pixel rectangle `(x0, y0, w, h)` in frame coordinates and its row-major
/// alpha values.
pub(crate) struct GoGlyphMask {
    pub x0: i32,
    pub y0: i32,
    pub w: i32,
    pub h: i32,
    pub alpha: Vec<u8>,
}

/// `x/image/vector`'s fixed-point constants (ϕ = 9 binary digits after the
/// point).
const GO_PHI: i32 = 9;
const GO_FX_ONE: i32 = 1 << GO_PHI;
const GO_FX_ONE_AND_A_HALF: i32 = (1 << GO_PHI) + (1 << (GO_PHI - 1));

fn go_fixed_floor(x: i32) -> i32 {
    x >> GO_PHI
}

fn go_fixed_ceil(x: i32) -> i32 {
    (x + GO_FX_ONE - 1) >> GO_PHI
}

/// sfnt's `scale(x, unitsPerEm)`: a font-unit coordinate times the ppem
/// (26.6) rounded to the nearest 1/64 px (half away from zero).
fn go_sfnt_scale(x: i64, upem: i64) -> i64 {
    let x = if x >= 0 { x + upem / 2 } else { x - upem / 2 };
    x / upem
}

fn go_lerp(t: f32, px: f32, py: f32, qx: f32, qy: f32) -> (f32, f32) {
    (px + t * (qx - px), py + t * (qy - py))
}

fn go_dev_squared(ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32) -> f32 {
    let devx = ax - 2.0 * bx + cx;
    let devy = ay - 2.0 * by + cy;
    devx * devx + devy * devy
}

/// A port of `x/image/vector.Rasterizer` in its fixed-point mode (masks up
/// to 512×512, the `floatingPointMathThreshold`).
struct GoRaster {
    w: i32,
    h: i32,
    buf: Vec<u32>,
    pen_x: f32,
    pen_y: f32,
    first_x: f32,
    first_y: f32,
}

impl GoRaster {
    fn new(w: i32, h: i32) -> GoRaster {
        GoRaster {
            w,
            h,
            buf: vec![0u32; (w * h) as usize],
            pen_x: 0.0,
            pen_y: 0.0,
            first_x: 0.0,
            first_y: 0.0,
        }
    }

    fn move_to(&mut self, ax: f32, ay: f32) {
        self.first_x = ax;
        self.first_y = ay;
        self.pen_x = ax;
        self.pen_y = ay;
    }

    fn line_to(&mut self, bx: f32, by: f32) {
        self.fixed_line_to(bx, by);
    }

    fn quad_to(&mut self, bx: f32, by: f32, cx: f32, cy: f32) {
        let (ax, ay) = (self.pen_x, self.pen_y);
        let devsq = go_dev_squared(ax, ay, bx, by, cx, cy);
        if devsq >= 0.333 {
            // Go's subdivision count, computed in float64.
            let n = 1 + (3.0 * devsq as f64).sqrt().sqrt() as i32;
            let n_inv = 1.0f32 / n as f32;
            let mut t = 0.0f32;
            for _ in 0..n - 1 {
                t += n_inv;
                let (abx, aby) = go_lerp(t, ax, ay, bx, by);
                let (bcx, bcy) = go_lerp(t, bx, by, cx, cy);
                let (x, y) = go_lerp(t, abx, aby, bcx, bcy);
                self.line_to(x, y);
            }
        }
        self.line_to(cx, cy);
    }

    fn cube_to(&mut self, bx: f32, by: f32, cx: f32, cy: f32, dx: f32, dy: f32) {
        let (ax, ay) = (self.pen_x, self.pen_y);
        let devsq = go_dev_squared(ax, ay, bx, by, dx, dy);
        let devsq_alt = go_dev_squared(ax, ay, cx, cy, dx, dy);
        let devsq = if devsq < devsq_alt { devsq_alt } else { devsq };
        if devsq >= 0.333 {
            let n = 1 + (3.0 * devsq as f64).sqrt().sqrt() as i32;
            let n_inv = 1.0f32 / n as f32;
            let mut t = 0.0f32;
            for _ in 0..n - 1 {
                t += n_inv;
                let (abx, aby) = go_lerp(t, ax, ay, bx, by);
                let (bcx, bcy) = go_lerp(t, bx, by, cx, cy);
                let (cdx, cdy) = go_lerp(t, cx, cy, dx, dy);
                let (abcx, abcy) = go_lerp(t, abx, aby, bcx, bcy);
                let (bcdx, bcdy) = go_lerp(t, bcx, bcy, cdx, cdy);
                let (x, y) = go_lerp(t, abcx, abcy, bcdx, bcdy);
                self.line_to(x, y);
            }
        }
        self.line_to(dx, dy);
    }

    /// `buf[i] += v` for `i := clamp(i, width)` while inside the buffer (Go's
    /// slice of row `y`; the index `width` lands on the next row's first
    /// sample, which is how the running accumulation is reset per row).
    #[inline]
    fn add(&mut self, y: i32, i: i32, v: u32) {
        let i = if i < 0 {
            0
        } else if i < self.w {
            i
        } else {
            self.w
        };
        let idx = y * self.w + i;
        if idx < 0 || idx >= self.w * self.h {
            return;
        }
        let k = idx as usize;
        self.buf[k] = self.buf[k].wrapping_add(v);
    }

    fn fixed_line_to(&mut self, bx: f32, by: f32) {
        let (mut ax, mut ay) = (self.pen_x, self.pen_y);
        self.pen_x = bx;
        self.pen_y = by;
        let mut dir: i32 = 1;
        let (mut bx, mut by) = (bx, by);
        if ay > by {
            dir = -1;
            std::mem::swap(&mut ax, &mut bx);
            std::mem::swap(&mut ay, &mut by);
        }
        if by - ay <= 0.000001 {
            return;
        }
        let dxdy = (bx - ax) / (by - ay);
        let ay_f = (ay * GO_FX_ONE as f32) as i32;
        let by_f = (by * GO_FX_ONE as f32) as i32;
        let mut x = (ax * GO_FX_ONE as f32) as i32;
        let mut y = go_fixed_floor(ay_f);
        let mut y_max = go_fixed_ceil(by_f);
        if y_max > self.h {
            y_max = self.h;
        }
        while y < y_max {
            let dy = ((y + 1) << GO_PHI).min(by_f) - (y << GO_PHI).max(ay_f);
            let x_next = x.wrapping_add((dy as f32 * dxdy) as i32);
            if y < 0 {
                x = x_next;
                y += 1;
                continue;
            }
            let d = dy.wrapping_mul(dir);
            let (x0, x1) = if x > x_next { (x_next, x) } else { (x, x_next) };
            let x0i = go_fixed_floor(x0);
            let x0_floor = x0i << GO_PHI;
            let x1i = go_fixed_ceil(x1);
            let x1_ceil = x1i << GO_PHI;
            if x1i <= x0i + 1 {
                let xmf = ((x + x_next) >> 1) - x0_floor;
                self.add(y, x0i, d.wrapping_mul(GO_FX_ONE - xmf) as u32);
                self.add(y, x0i + 1, d.wrapping_mul(xmf) as u32);
            } else {
                let one_over_s = x1 - x0;
                let two_over_s = 2 * one_over_s;
                let x0f = x0 - x0_floor;
                let one_minus_x0f = GO_FX_ONE - x0f;
                let one_minus_x0f_sq = one_minus_x0f * one_minus_x0f;
                let x1f = x1 - x1_ceil + GO_FX_ONE;
                let x1f_sq = x1f * x1f;
                {
                    let mut dd = one_minus_x0f_sq;
                    dd = dd.wrapping_mul(d);
                    dd /= two_over_s;
                    self.add(y, x0i, dd as u32);
                }
                if x1i == x0i + 2 {
                    let mut dd = (two_over_s << GO_PHI)
                        .wrapping_sub(one_minus_x0f_sq)
                        .wrapping_sub(x1f_sq);
                    dd = dd.wrapping_mul(d);
                    dd /= two_over_s;
                    self.add(y, x0i + 1, dd as u32);
                } else {
                    let mut dd = (GO_FX_ONE_AND_A_HALF - x0f) << (GO_PHI + 1);
                    dd = dd.wrapping_sub(one_minus_x0f_sq);
                    dd = dd.wrapping_mul(d);
                    dd /= two_over_s;
                    self.add(y, x0i + 1, dd as u32);
                    let d_times_s = ((d << (2 * GO_PHI)) / one_over_s) as u32;
                    let mut xi = x0i + 2;
                    while xi < x1i - 1 {
                        self.add(y, xi, d_times_s);
                        xi += 1;
                    }
                    {
                        const C: i32 =
                            (1 << (GO_PHI + 2)) - (GO_FX_ONE_AND_A_HALF << 1);
                        let mut dd = (x1f << 1) + C;
                        dd <<= GO_PHI;
                        dd = dd.wrapping_sub(x1f_sq);
                        dd = dd.wrapping_mul(d);
                        dd /= two_over_s;
                        self.add(y, x1i - 1, dd as u32);
                    }
                }
                {
                    let mut dd = x1f_sq;
                    dd = dd.wrapping_mul(d);
                    dd /= two_over_s;
                    self.add(y, x1i, dd as u32);
                }
            }
            x = x_next;
            y += 1;
        }
    }

    /// `fixedAccumulateOpSrc`: a running area accumulator over the whole
    /// buffer, truncated to 8 bits per pixel and clamped to `0xff`.
    fn accumulate_op_src(&self) -> Vec<u8> {
        let mut acc: i32 = 0;
        let mut dst = vec![0u8; self.buf.len()];
        for (i, v) in self.buf.iter().enumerate() {
            acc = acc.wrapping_add(*v as i32);
            let mut a = acc;
            if a < 0 {
                a = a.wrapping_neg();
            }
            a >>= 2 * GO_PHI - 8;
            if a > 0xff {
                a = 0xff;
            }
            dst[i] = a as u8;
        }
        dst
    }
}

impl GlyphFace {
    /// Rasterises a rune the way Go's `opentype.Face.Glyph` does at the dot
    /// `(dot_x, dot_y)` (whole pixels; the reference renders at
    /// `fixed.P(px, ascent+px/2)`): the outline is scaled from font units
    /// into 26.6 fixed point, offset by the glyph's 26.6 bounds, and drawn by
    /// the ported fixed-point rasteriser. `None` when the font has no glyph
    /// for the rune.
    pub(crate) fn go_glyph_mask(&self, r: char, px: i32, dot_x: i32, dot_y: i32) -> Option<GoGlyphMask> {
        self.go_glyph_mask_fx(r, px, (dot_x as i64) << 6, (dot_y as i64) << 6)
    }

    /// The same at a sub-pixel dot: `dot_x`, `dot_y` are 26.6 fixed point
    /// (Go's `fixed.Point26_6`; a whole pixel is `<< 6`), the pen position a
    /// `font.Drawer` has when text is drawn at a fractional advance.
    pub(crate) fn go_glyph_mask_fx(
        &self,
        r: char,
        px: i32,
        dot_x: i64,
        dot_y: i64,
    ) -> Option<GoGlyphMask> {
        // Go's `Face.Glyph` loads glyph 0 (the .notdef box) when the cmap has
        // no entry for the rune, and `font.Drawer.DrawString` draws whatever
        // mask has a non-empty rect (it ignores `ok`, which Go computes as
        // `glyphIndex != 0`). A font without the Latin alphabet therefore
        // still contributes .notdef references to the bank — Droid Sans
        // Fallback does — so glyph 0 is rasterised like any other glyph.
        let id = self.font.glyph_id(r);
        let outline = self.font.outline(id)?;
        if outline.curves.is_empty() {
            return None;
        }
        let upem_i = (self.upem as f64).round() as i64;
        if upem_i == 0 {
            return None;
        }
        // Go: fixed.Int26_6(0.5 + Size*DPI*64/72), DPI 72, Size = px.
        let ppem = (0.5 + px as f64 * 64.0) as i64;
        let s = |v: f32| -> i64 { go_sfnt_scale(v as i64 * ppem, upem_i) };
        enum Seg {
            Move(i64, i64),
            Line(i64, i64),
            Quad(i64, i64, i64, i64),
            Cube(i64, i64, i64, i64, i64, i64),
        }
        let mut segs: Vec<Seg> = Vec::new();
        let mut last_end: Option<(i64, i64)> = None;
        for c in &outline.curves {
            match c {
                ab_glyph::OutlineCurve::Line(p0, p1) => {
                    let a = (s(p0.x), -s(p0.y));
                    if last_end != Some(a) {
                        segs.push(Seg::Move(a.0, a.1));
                    }
                    let b = (s(p1.x), -s(p1.y));
                    segs.push(Seg::Line(b.0, b.1));
                    last_end = Some(b);
                }
                ab_glyph::OutlineCurve::Quad(p0, p1, p2) => {
                    let a = (s(p0.x), -s(p0.y));
                    if last_end != Some(a) {
                        segs.push(Seg::Move(a.0, a.1));
                    }
                    let b = (s(p1.x), -s(p1.y));
                    let c2 = (s(p2.x), -s(p2.y));
                    segs.push(Seg::Quad(b.0, b.1, c2.0, c2.1));
                    last_end = Some(c2);
                }
                ab_glyph::OutlineCurve::Cubic(p0, p1, p2, p3) => {
                    let a = (s(p0.x), -s(p0.y));
                    if last_end != Some(a) {
                        segs.push(Seg::Move(a.0, a.1));
                    }
                    let b = (s(p1.x), -s(p1.y));
                    let c2 = (s(p2.x), -s(p2.y));
                    let d = (s(p3.x), -s(p3.y));
                    segs.push(Seg::Cube(b.0, b.1, c2.0, c2.1, d.0, d.1));
                    last_end = Some(d);
                }
            }
        }
        // Go's Segments.Bounds(): min/max over every segment argument.
        let mut min_x = i64::MAX;
        let mut min_y = i64::MAX;
        let mut max_x = i64::MIN;
        let mut max_y = i64::MIN;
        let mut upd = |x: i64, y: i64| {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        };
        for sg in &segs {
            match sg {
                Seg::Move(x, y) | Seg::Line(x, y) => upd(*x, *y),
                Seg::Quad(bx, by, cx, cy) => {
                    upd(*bx, *by);
                    upd(*cx, *cy);
                }
                Seg::Cube(bx, by, cx, cy, dx, dy) => {
                    upd(*bx, *by);
                    upd(*cx, *cy);
                    upd(*dx, *dy);
                }
            }
        }
        let dr_min_x = (min_x + dot_x) >> 6;
        let dr_min_y = (min_y + dot_y) >> 6;
        let dr_max_x = (max_x + dot_x + 63) >> 6;
        let dr_max_y = (max_y + dot_y + 63) >> 6;
        let w = (dr_max_x - dr_min_x) as i32;
        let h = (dr_max_y - dr_min_y) as i32;
        if w < 0 || h < 0 {
            return None;
        }
        let bias_x = dot_x - (dr_min_x << 6);
        let bias_y = dot_y - (dr_min_y << 6);
        let mut rast = GoRaster::new(w, h);
        for sg in &segs {
            match sg {
                Seg::Move(x, y) => rast.move_to(
                    (x + bias_x) as f32 / 64.0,
                    (y + bias_y) as f32 / 64.0,
                ),
                Seg::Line(x, y) => rast.line_to(
                    (x + bias_x) as f32 / 64.0,
                    (y + bias_y) as f32 / 64.0,
                ),
                Seg::Quad(bx, by, cx, cy) => rast.quad_to(
                    (bx + bias_x) as f32 / 64.0,
                    (by + bias_y) as f32 / 64.0,
                    (cx + bias_x) as f32 / 64.0,
                    (cy + bias_y) as f32 / 64.0,
                ),
                Seg::Cube(bx, by, cx, cy, dx, dy) => rast.cube_to(
                    (bx + bias_x) as f32 / 64.0,
                    (by + bias_y) as f32 / 64.0,
                    (cx + bias_x) as f32 / 64.0,
                    (cy + bias_y) as f32 / 64.0,
                    (dx + bias_x) as f32 / 64.0,
                    (dy + bias_y) as f32 / 64.0,
                ),
            }
        }
        Some(GoGlyphMask {
            x0: dr_min_x as i32,
            y0: dr_min_y as i32,
            w,
            h,
            alpha: rast.accumulate_op_src(),
        })
    }
}

/// Resets a canvas to white paper.
fn clear_white(im: &mut Frame) {
    for px in im.data.chunks_exact_mut(4) {
        px.copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
    }
}

// ---- Constants ------------------------------------------------------------------

/// What the digit/operator classifier may read where digits are expected:
/// digits and the operators a calculator shows.
pub(crate) const DIGIT_ALPHABET: &str = "0123456789+-*/=.(),%×÷−";

/// What a label is read with: the letters (both cases), the digits and the
/// punctuation and math marks a desktop message or a key shows.
pub(crate) const LETTER_ALPHABET: &str =
    "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789.,:;!?'\"-_/()[]&%#@+*=<>|~$";

pub(crate) const GLYPH_GRID_W: usize = 12;
pub(crate) const GLYPH_GRID_H: usize = 16;
pub(crate) const GLYPH_GRID_N: usize = GLYPH_GRID_W * GLYPH_GRID_H;

/// `maskRefSizes` are the reference render sizes. The normalized 12×16 map
/// tolerates a size step of one or two pixels; rendering every common size
/// keeps hinting differences small.
const MASK_REF_SIZES: [i32; 12] = [8, 10, 12, 14, 16, 18, 20, 24, 28, 32, 40, 48];

/// `maskSizes` are the square-grid sizes of the small glyph entropy masks
/// exposed through GlyphMask/DigitMasks.
#[allow(dead_code)]
const MASK_SIZES: [i32; 4] = [3, 4, 5, 6];

/// `uiFontPaths` are common desktop fonts, used in addition to the installed
/// font directories. Fonts are only shape references (pixels), never an OCR
/// engine.
const UI_FONT_PATHS: [&str; 15] = [
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSansNarrow-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
    "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
    "/usr/share/fonts/truetype/ubuntu/Ubuntu-B.ttf",
    "/usr/share/fonts/truetype/ubuntu/UbuntuMono-R.ttf",
    "/usr/share/fonts/truetype/freefont/FreeSans.ttf",
    "/usr/share/fonts/truetype/freefont/FreeSansBold.ttf",
];

// ---- Glyph features ---------------------------------------------------------------

/// A glyph as the shape model sees it (also the raw entropy arguments: the
/// grid cells are its ink distribution).
#[derive(Clone, Copy, Debug)]
pub(crate) struct GlyphFeatures {
    pub w: i32,
    pub h: i32,
    /// Mean ink probability inside the tight box.
    pub ink: f64,
    /// Width / height.
    pub aspect: f64,
    pub dense: [u8; GLYPH_GRID_N],
    pub valid: bool,
}

impl Default for GlyphFeatures {
    fn default() -> Self {
        GlyphFeatures { w: 0, h: 0, ink: 0.0, aspect: 0.0, dense: [0; GLYPH_GRID_N], valid: false }
    }
}

/// One rendered reference glyph with its features and the font metrics of the
/// size it was rendered at.
#[derive(Clone, Debug)]
pub(crate) struct MaskRef {
    pub r: char,
    pub font: String,
    /// Index into the reference fonts: the match loop compares ids, not strings.
    pub font_id: i16,
    pub px: i32,
    pub xh: i32,
    pub cap_h: i32,
    pub f: GlyphFeatures,
}

/// A font file (the raw bytes are parsed once per worker).
#[derive(Clone)]
pub(crate) struct RefFont {
    pub name: String,
    pub raw: Vec<u8>,
}

/// The tight ink box found inside a coverage measurement, in the coordinates
/// of the measured rectangle.
#[derive(Clone, Debug)]
struct TightCoverage {
    cov: Vec<f64>,
    w: i32,
    h: i32,
    x0: i32,
    y0: i32,
}

impl TightCoverage {
    fn none() -> Option<TightCoverage> {
        None
    }
}

/// Measures a binary bitmap (kept for tests/debug helpers).
#[allow(dead_code)]
pub(crate) fn glyph_features_of(bmp: &[bool], w: i32, h: i32) -> GlyphFeatures {
    if w <= 0 || h <= 0 || bmp.len() < (w * h) as usize {
        return GlyphFeatures::default();
    }
    let mut cov = vec![0.0f64; (w * h) as usize];
    for (i, slot) in cov.iter_mut().enumerate() {
        if bmp[i] {
            *slot = 1.0;
        }
    }
    features_from_coverage(&cov, w, h)
}

/// Builds the normalized ink probability map from a coverage image (0..1),
/// tight to its non-zero extent.
fn features_from_coverage(cov: &[f64], w: i32, h: i32) -> GlyphFeatures {
    if w <= 0 || h <= 0 || cov.len() < (w * h) as usize {
        return GlyphFeatures::default();
    }
    let mut ink = 0.0;
    for v in cov.iter().take((w * h) as usize) {
        ink += *v;
    }
    let mut f = GlyphFeatures {
        w,
        h,
        aspect: w as f64 / h as f64,
        ink: ink / (w as f64 * h as f64),
        valid: true,
        ..GlyphFeatures::default()
    };
    // Bilinear resample to the canonical grid at cell centres.
    let mut buf = [0.0f64; GLYPH_GRID_N];
    let at = |x: i32, y: i32| -> f64 {
        if x < 0 || y < 0 || x >= w || y >= h {
            return 0.0;
        }
        cov[(y * w + x) as usize]
    };
    let mut xs = [0i32; GLYPH_GRID_W];
    let mut xts = [0.0f64; GLYPH_GRID_W];
    for i in 0..GLYPH_GRID_W {
        let fx = (i as f64 + 0.5) * w as f64 / GLYPH_GRID_W as f64 - 0.5;
        let x0 = fx.floor() as i32;
        xs[i] = x0;
        xts[i] = fx - x0 as f64;
    }
    for j in 0..GLYPH_GRID_H {
        let fy = (j as f64 + 0.5) * h as f64 / GLYPH_GRID_H as f64 - 0.5;
        let y0 = fy.floor() as i32;
        let ty = fy - y0 as f64;
        for i in 0..GLYPH_GRID_W {
            let x0 = xs[i];
            let tx = xts[i];
            let v = (1.0 - ty) * ((1.0 - tx) * at(x0, y0) + tx * at(x0 + 1, y0))
                + ty * ((1.0 - tx) * at(x0, y0 + 1) + tx * at(x0 + 1, y0 + 1));
            let v = if v < 0.0 {
                0.0
            } else if v > 1.0 {
                1.0
            } else {
                v
            };
            buf[j * GLYPH_GRID_W + i] = v;
        }
    }
    // A light 3×3 blur absorbs hinting and sub-pixel shift noise.
    let mut blur = [0.0f64; GLYPH_GRID_N];
    const GW: usize = GLYPH_GRID_W;
    for j in 0..GLYPH_GRID_H {
        for i in 0..GLYPH_GRID_W {
            let b = j * GW + i;
            if i > 0 && i < GW - 1 && j > 0 && j < GLYPH_GRID_H - 1 {
                // Interior cell: the eight neighbours all exist (the sum is
                // accumulated in the same order as the loop below).
                let s = 0.5 * buf[b - GW - 1] + 0.5 * buf[b - GW] + 0.5 * buf[b - GW + 1]
                    + 0.5 * buf[b - 1] + buf[b] + 0.5 * buf[b + 1]
                    + 0.5 * buf[b + GW - 1] + 0.5 * buf[b + GW] + 0.5 * buf[b + GW + 1];
                blur[b] = s / 5.0;
                continue;
            }
            let mut s = 0.0;
            let mut wt = 0.0;
            for dy in -1..=1i32 {
                for dx in -1..=1i32 {
                    let x = i as i32 + dx;
                    let y = j as i32 + dy;
                    if x < 0 || y < 0 || x >= GW as i32 || y >= GLYPH_GRID_H as i32 {
                        continue;
                    }
                    let wgt = if dx != 0 || dy != 0 { 0.5 } else { 1.0 };
                    s += wgt * buf[(y as usize) * GW + x as usize];
                    wt += wgt;
                }
            }
            blur[b] = s / wt;
        }
    }
    for i in 0..GLYPH_GRID_N {
        let v = (clamp(blur[i], 0.0, 1.0) * 255.0).round() as i64;
        f.dense[i] = v.clamp(0, 255) as u8;
    }
    f
}

/// `coverage_from_tones` with an optional ownership mask (aligned to the w×h
/// rectangle): pixels belonging to a neighbouring glyph are ignored, so
/// overlapping kerned letters do not pollute the shape.
fn coverage_from_masked_tones<F: Fn(i32, i32) -> i32>(
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    mask: Option<&[bool]>,
    tone: F,
) -> Option<TightCoverage> {
    if w <= 0 || h <= 0 {
        return TightCoverage::none();
    }
    let n = (w * h) as usize;
    let mut vals = vec![0i32; n];
    let mut max_tone = 0;
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if let Some(m) = mask {
                if i >= m.len() || !m[i] {
                    continue;
                }
            }
            let d = tone(x0 + x, y0 + y);
            vals[i] = d;
            max_tone = max_tone.max(d);
        }
    }
    let t = coverage_from_vals(&vals, w, h, max_tone)?;
    Some(TightCoverage { cov: t.cov, w: t.w, h: t.h, x0: x0 + t.x0, y0: y0 + t.y0 })
}

/// Finishes a glyph's coverage from an already-measured w×h tone map (the
/// distance of each pixel from the background): it trims the map to the
/// glyph's ink extent and returns the normalized ink probability
/// (anti-aliasing is a probability) and the tight box inside the map.
fn coverage_from_vals(vals: &[i32], w: i32, h: i32, max_tone: i32) -> Option<TightCoverage> {
    if max_tone < 22 {
        return None;
    }
    // The tight box is the glyph's ink mass: a column (or row) belongs to it
    // when it carries a real share of the glyph's ink. A per-pixel cut is
    // brittle — an anti-aliased edge column carries 10-15% of the tone, so
    // the same stem renders 3 columns wide at one sub-pixel phase and 4 at
    // another, and its aspect ratio changes with it.
    let thr = 4.max(max_tone * 8 / 100);
    let mut col_sum = vec![0.0f64; w as usize];
    let mut row_sum = vec![0.0f64; h as usize];
    for y in 0..h {
        for x in 0..w {
            let v = vals[(y * w + x) as usize];
            if v > thr {
                let d = (v - thr) as f64;
                col_sum[x as usize] += d;
                row_sum[y as usize] += d;
            }
        }
    }
    let mut max_col = 0.0f64;
    let mut max_row = 0.0f64;
    for v in &col_sum {
        max_col = f64::max(max_col, *v);
    }
    for v in &row_sum {
        max_row = f64::max(max_row, *v);
    }
    if max_col <= 0.0 || max_row <= 0.0 {
        return None;
    }
    let (mut bx0, mut by0, mut bx1, mut by1) = (w, h, 0, 0);
    for x in 0..w {
        if col_sum[x as usize] >= 0.05 * max_col {
            bx0 = bx0.min(x);
            bx1 = bx1.max(x + 1);
        }
    }
    for y in 0..h {
        if row_sum[y as usize] >= 0.05 * max_row {
            by0 = by0.min(y);
            by1 = by1.max(y + 1);
        }
    }
    if bx1 <= bx0 || by1 <= by0 {
        return None;
    }
    let (sw, sh) = (bx1 - bx0, by1 - by0);
    let mut cov = vec![0.0f64; (sw * sh) as usize];
    let den = f64::max(1.0, (max_tone - thr) as f64);
    for y in 0..sh {
        for x in 0..sw {
            let v = (vals[((by0 + y) * w + (bx0 + x)) as usize] - thr) as f64 / den;
            cov[(y * sw + x) as usize] = clamp(v, 0.0, 1.0);
        }
    }
    Some(TightCoverage { cov, w: sw, h: sh, x0: bx0, y0: by0 })
}

/// The tone (distance from the line background) at (x, y): the line's tone
/// map when there is one, the counted pixel reader otherwise.
pub(crate) fn glyph_tone(ctx: &GlyphCtx, x: i32, y: i32) -> i32 {
    if let Some(li) = ctx.li {
        li.at(x, y)
    } else {
        dist(ctx.px.at(x, y), ctx.bg)
    }
}

/// Extracts a glyph's ink probability map, tight to its half-tone core. It
/// returns the feature and its tight box.
pub(crate) fn soft_glyph_features(g: &Glyph, ctx: &GlyphCtx) -> Option<(GlyphFeatures, Rect)> {
    let mut box_ = g.raw;
    if box_.w() <= 0 || box_.h() <= 0 {
        box_ = g.rect;
    }
    if box_.w() <= 0 || box_.h() <= 0 {
        return None;
    }
    let mut mask: Option<&[bool]> = None;
    if !g.mask.is_empty() && g.mask.len() == (box_.w() * box_.h()) as usize {
        mask = Some(&g.mask);
    }
    let t = coverage_from_masked_tones(box_.x0, box_.y0, box_.w(), box_.h(), mask, |x, y| {
        glyph_tone(ctx, x, y)
    })?;
    if t.w == 0 || t.h == 0 || t.w > 80 || t.h > 64 {
        return None;
    }
    let f = features_from_coverage(&t.cov, t.w, t.h);
    if !f.valid {
        return None;
    }
    Some((f, Rect::new(t.x0, t.y0, t.x0 + t.w, t.y0 + t.h)))
}

/// Extracts a glyph's ink probabilities from a rendered frame (white paper,
/// black ink).
fn image_coverage(img: &Frame, bg: Rgb) -> Option<GlyphFeatures> {
    let t = coverage_from_frame(img, bg)?;
    if t.w == 0 || t.h == 0 {
        return None;
    }
    let f = features_from_coverage(&t.cov, t.w, t.h);
    if f.valid {
        Some(f)
    } else {
        None
    }
}

/// The fast path for an RGBA frame: reads the pixel buffer directly, finds the
/// ink bounding box in one pass over the paper, and only then builds the tone
/// map for the area that actually carries ink.
fn coverage_from_frame(im: &Frame, bg: Rgb) -> Option<TightCoverage> {
    let w = im.w as i32;
    let h = im.h as i32;
    if w <= 0 || h <= 0 {
        return None;
    }
    let bg_r = bg.r as i32;
    let bg_g = bg.g as i32;
    let bg_b = bg.b as i32;
    let (mut ix0, mut iy0, mut ix1, mut iy1) = (w, h, 0, 0);
    let mut max_tone = 0;
    let white = bg_r == 255 && bg_g == 255 && bg_b == 255;
    let pix = &im.data;
    let row_bytes = w as usize * 4;
    if white {
        // Black on white paper (the reference renders): a background pixel
        // is one test, and the tone is 255 - min(r,g,b) (the same max channel
        // distance as below, without the three absences).
        for y in 0..h {
            let base = y as usize * row_bytes;
            let mut ink_row = false;
            for x in 0..w {
                let i = base + x as usize * 4;
                let (r, g, b) = (pix[i], pix[i + 1], pix[i + 2]);
                if r & g & b == 0xff {
                    continue;
                }
                ink_row = true;
                let d = 255 - r.min(g.min(b)) as i32;
                if x < ix0 {
                    ix0 = x;
                }
                if x + 1 > ix1 {
                    ix1 = x + 1;
                }
                if d > max_tone {
                    max_tone = d;
                }
            }
            if ink_row {
                if y < iy0 {
                    iy0 = y;
                }
                iy1 = y + 1;
            }
        }
    } else {
        for y in 0..h {
            let base = y as usize * row_bytes;
            let mut ink_row = false;
            for x in 0..w {
                let i = base + x as usize * 4;
                let d = (pix[i] as i32 - bg_r)
                    .abs()
                    .max((pix[i + 1] as i32 - bg_g).abs())
                    .max((pix[i + 2] as i32 - bg_b).abs());
                if d > 0 {
                    ink_row = true;
                    if x < ix0 {
                        ix0 = x;
                    }
                    if x + 1 > ix1 {
                        ix1 = x + 1;
                    }
                    if d > max_tone {
                        max_tone = d;
                    }
                }
            }
            if ink_row {
                if y < iy0 {
                    iy0 = y;
                }
                iy1 = y + 1;
            }
        }
    }
    if max_tone < 22 || ix1 <= ix0 || iy1 <= iy0 {
        return None;
    }
    let bw = ix1 - ix0;
    let bh = iy1 - iy0;
    let mut vals = vec![0i32; (bw * bh) as usize];
    if white {
        for y in 0..bh {
            let base = (iy0 + y) as usize * row_bytes + ix0 as usize * 4;
            for x in 0..bw {
                let i = base + x as usize * 4;
                vals[(y * bw + x) as usize] =
                    255 - pix[i].min(pix[i + 1].min(pix[i + 2])) as i32;
            }
        }
    } else {
        for y in 0..bh {
            let base = (iy0 + y) as usize * row_bytes + ix0 as usize * 4;
            for x in 0..bw {
                let i = base + x as usize * 4;
                vals[(y * bw + x) as usize] = (pix[i] as i32 - bg_r)
                    .abs()
                    .max((pix[i + 1] as i32 - bg_g).abs())
                    .max((pix[i + 2] as i32 - bg_b).abs());
            }
        }
    }
    let t = coverage_from_vals(&vals, bw, bh, max_tone)?;
    Some(TightCoverage { cov: t.cov, w: t.w, h: t.h, x0: ix0 + t.x0, y0: iy0 + t.y0 })
}

/// The drawing canvas for a reference glyph at `px`: the same dot position as
/// a full square canvas, cropped to the area a glyph can ink (blank paper
/// costs a scan for every glyph rendered).
fn mask_canvas_size(asc: i32, px: i32) -> (i32, i32) {
    // The dot sits at (px/2+4, asc+px); the widest rune of the reference
    // alphabet reaches a little over 1.1× its size to the right and its
    // descender about px/8 below the baseline, so the canvas only needs a
    // small margin around that ink: every pixel of blank paper costs a scan
    // in the coverage measurement, and the bank renders every glyph.
    (px / 2 + 4 + px * 11 / 10 + 4, asc + px + px / 8 + 6)
}

/// Draws a Go coverage mask black on white paper: Go's `font.Drawer` paints
/// through `image/draw`'s `drawGlyphOver`, which over a uniform black source
/// and white dst leaves the channel at exactly `255 - alpha` (`drawGlyphOver`
/// computes `(dst*a + 0*ma)/0xffff >> 8` with `a = (0xffff - ma) * 0x101`,
/// which telescopes to `255 - alpha`); pixels outside the mask stay white and
/// the mask is clipped to the canvas.
fn blit_go_mask_white(canvas: &mut Frame, mask: &GoGlyphMask) {
    for my in 0..mask.h {
        for mx in 0..mask.w {
            let x = mask.x0 + mx;
            let y = mask.y0 + my;
            if !canvas.contains(x, y) {
                continue;
            }
            let a = mask.alpha[(my * mask.w + mx) as usize];
            let v = 255 - a;
            canvas.set(x, y, [v, v, v, 255]);
        }
    }
}

/// Draws one rune black on white into a reusable canvas and measures its ink
/// probability map. `phase` is the sub-pixel x offset in 1/64 px units (0 for
/// the reference render). The glyph is rasterised by the Go-faithful port
/// (`go_glyph_mask_fx`, i.e. x/image/font/opentype + x/image/vector's
/// fixed-point rasteriser) at Go's dot position — `fixed.P(px/2+4, asc+px)`,
/// or that dot with `phase` added to X — so the measured probabilities are
/// Go's own.
fn render_mask_glyph_canvas(
    canvas: &mut Frame,
    face: &GlyphFace,
    r: char,
    px: i32,
    phase: i32,
) -> Option<GlyphFeatures> {
    clear_white(canvas);
    let asc = face.ascent_ceil();
    // Go's `font.Drawer.Dot`: fixed.P(px/2+4, asc+px) for phase 0;
    // fixed.Point26_6{X: ((px/2+4)<<6) + phase, Y: (asc+px)<<6} otherwise.
    let dot_x = ((px / 2 + 4) as i64) << 6;
    let dot_y = ((asc + px) as i64) << 6;
    let mask = face.go_glyph_mask_fx(r, px, dot_x + phase as i64, dot_y)?;
    blit_go_mask_white(canvas, &mask);
    let f = image_coverage(canvas, Rgb::new(255, 255, 255))?;
    if f.w > 80 || f.h > 64 {
        return None;
    }
    Some(f)
}

/// Renders one rune black on white and measures its ink probability map.
fn render_mask_glyph(face: &GlyphFace, r: char, px: i32) -> Option<GlyphFeatures> {
    let (w, h) = mask_canvas_size(face.ascent_ceil(), px);
    let mut img = Frame::filled(w as u32, h as u32, [0xff, 0xff, 0xff, 0xff]);
    render_mask_glyph_canvas(&mut img, face, r, px, 0)
}

/// Renders a glyph at a sub-pixel x phase (0..63 in 1/64 px units). Text
/// renderers position glyphs at fractional advances, so the same letter can
/// have a slightly different anti-aliased bitmap from one word to the next;
/// phase references cover that variation.
fn render_mask_glyph_phase(face: &GlyphFace, r: char, px: i32, phase: i32) -> Option<GlyphFeatures> {
    let (w, h) = mask_canvas_size(face.ascent_ceil(), px);
    let mut img = Frame::filled(w as u32, h as u32, [0xff, 0xff, 0xff, 0xff]);
    render_mask_glyph_canvas(&mut img, face, r, px, phase)
}

/// The rendered pixel height of a rune at a size (0 when it renders nothing).
#[allow(dead_code)]
pub(crate) fn render_glyph_height(face: &GlyphFace, r: char, px: i32) -> i32 {
    match render_mask_glyph(face, r, px) {
        Some(f) => f.h,
        None => 0,
    }
}

/// The squared distance between two glyph ink distributions: the 12×16
/// probability maps, plus aspect and overall ink density. A smaller number is
/// a closer shape; the probability of a reading is a softmax over these
/// distances (see `probability_from_distances`).
pub(crate) fn mask_distance(a: &GlyphFeatures, b: &GlyphFeatures) -> f64 {
    if !a.valid || !b.valid {
        return 1e9;
    }
    let mut sum: i32 = 0;
    let mut i = 0;
    while i < GLYPH_GRID_N {
        for k in 0..8 {
            let d = a.dense[i + k] as i32 - b.dense[i + k] as i32;
            sum += d * d;
        }
        i += 8;
    }
    let d = sum as f64 / (GLYPH_GRID_N as f64 * 255.0 * 255.0);
    let da = a.aspect - b.aspect;
    let di = a.ink - b.ink;
    d + 0.8 * da * da + 0.8 * di * di
}

// ---- The reference font bank ------------------------------------------------------

/// Lists the fonts used as shape references: the engine's own font, common
/// desktop fonts, and every non-italic TrueType/OpenType face installed on the
/// machine. All are pixel references, not a recognition library.
pub(crate) fn font_candidates() -> Vec<RefFont> {
    let mut out: Vec<RefFont> = Vec::new();
    let mut seen_name: HashMap<String, bool> = HashMap::new();
    fn add_raw(
        out: &mut Vec<RefFont>,
        seen_name: &mut HashMap<String, bool>,
        name: String,
        raw: Vec<u8>,
    ) {
        let name = name.to_lowercase();
        if name.is_empty() || seen_name.contains_key(&name) {
            return;
        }
        seen_name.insert(name.clone(), true);
        out.push(RefFont { name, raw });
    }
    add_raw(&mut out, &mut seen_name, "jetbrains-mono".to_string(), EMBEDDED_FONT.to_vec());
    let mut paths: BTreeSet<String> = BTreeSet::new();
    for p in UI_FONT_PATHS {
        paths.insert(p.to_string());
    }
    let mut dirs: Vec<String> = vec!["/usr/share/fonts".into(), "/usr/local/share/fonts".into()];
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            dirs.push(Path::new(&home).join(".local/share/fonts").to_string_lossy().into_owned());
            dirs.push(Path::new(&home).join(".fonts").to_string_lossy().into_owned());
        }
    }
    for dir in &dirs {
        walk_font_dir(Path::new(dir), &mut paths);
    }
    let all: Vec<String> = paths.into_iter().collect();
    // Priority: common UI sans/mono families first, then other sans/mono,
    // then serif/display faces. At most 32 faces keep the reference bank
    // fast while covering everything a Linux desktop normally draws text in.
    let priority = |name: &str| -> i32 {
        let n = name.to_lowercase();
        for fam in [
            "dejavusans",
            "liberationsans",
            "noto",
            "ubuntu",
            "freesans",
            "nimbussans",
            "quicksand",
            "jetbrains",
            "hack",
            "droid",
        ] {
            if n.starts_with(fam) {
                return 0;
            }
        }
        if n.contains("sans") || n.contains("mono") || n.contains("gothic") {
            return 1;
        }
        2
    };
    let mut cands: Vec<(String, i32, String)> = Vec::new();
    for p in &all {
        if !is_font_path(p) {
            continue;
        }
        let base = base_name(p);
        let stem = match base.rfind('.') {
            Some(i) => &base[..i],
            None => base,
        };
        let name = stem.to_lowercase();
        cands.push((p.clone(), priority(&name), name));
    }
    cands.sort_by(|a, b| {
        if a.1 != b.1 {
            a.1.cmp(&b.1)
        } else {
            a.0.cmp(&b.0)
        }
    });
    const MAX_REF_FONTS: usize = 32;
    let mut n = 0;
    for (path, _pri, name) in cands {
        if n >= MAX_REF_FONTS {
            break;
        }
        if seen_name.contains_key(&name) {
            continue;
        }
        let Ok(raw) = std::fs::read(&path) else {
            continue;
        };
        add_raw(&mut out, &mut seen_name, name, raw);
        n += 1;
    }
    out
}

/// True for a `.ttf`/`.otf` path that is a usable (non-italic, non-light) shape
/// reference.
fn is_font_path(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext != "ttf" && ext != "otf" {
        return false;
    }
    true
}

/// Collects every `.ttf`/`.otf` under `dir` (recursively).
fn walk_font_dir(dir: &Path, out: &mut BTreeSet<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            walk_font_dir(&path, out);
            continue;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let Some(ext) = Path::new(&name).extension().map(|e| e.to_string_lossy().to_lowercase()) else {
            continue;
        };
        if ext != "ttf" && ext != "otf" {
            continue;
        }
        let s = path.to_string_lossy().into_owned();
        if skip_font(&s) {
            continue;
        }
        out.insert(s);
    }
}

/// Italic variants, very light strokes and symbol fonts are not shape
/// references.
fn skip_font(path: &str) -> bool {
    let low = path.to_lowercase();
    if low.contains("italic") || low.contains("oblique") {
        return true;
    }
    let base = base_name(path).to_lowercase();
    let stem = match base.rfind('.') {
        Some(i) => &base[..i],
        None => &base,
    };
    let stem = stem.to_string();
    // Italic variants are often abbreviated (Ubuntu-BI, C059-Ita, ...).
    for suffix in ["-bi", "-li", "-mi", "-ri", "-it", "-ita", "-bdita"] {
        if stem.ends_with(suffix) {
            return true;
        }
    }
    // Very light strokes lose the same shape as normal text at tiny sizes.
    if stem.contains("light") || stem.contains("thin") || stem == "ubuntu-l" || stem == "ubuntu-th" {
        return true;
    }
    if stem.contains("d050000l") || stem.contains("standardsymbolsps") {
        return true;
    }
    false
}

/// Buckets reference indices by their rendered glyph height.
fn build_ref_index(refs: &[MaskRef]) -> Vec<Vec<i32>> {
    let mut by_h: Vec<Vec<i32>> = vec![Vec::new(); 64];
    for (i, r) in refs.iter().enumerate() {
        let h = r.f.h;
        if h >= 0 && h < 64 {
            by_h[h as usize].push(i as i32);
        }
    }
    by_h
}

/// Every rune the references render (deterministic order).
fn union_alphabet() -> Vec<char> {
    let mut seen: HashMap<char, bool> = HashMap::new();
    let mut out: Vec<char> = Vec::new();
    for set in [LETTER_ALPHABET, DIGIT_ALPHABET] {
        for r in set.chars() {
            if !seen.contains_key(&r) {
                seen.insert(r, true);
                out.push(r);
            }
        }
    }
    out
}

/// The reference glyph bank: every rendered reference of the installed fonts,
/// indexed by height, plus the parsed fonts (for sub-pixel phase variants).
pub(crate) struct MaskBank {
    pub mask_refs: Vec<MaskRef>,
    pub letter_refs: Vec<MaskRef>,
    pub key_refs: Vec<MaskRef>,
    pub mask_refs_by_h: Vec<Vec<i32>>,
    pub letter_refs_by_h: Vec<Vec<i32>>,
    pub key_refs_by_h: Vec<Vec<i32>>,
    pub parsed: HashMap<String, ParsedFont>,
    /// Set when no reference glyph could be rendered at all (Go's `maskErr`).
    pub err: Option<String>,
}

struct FontResult {
    mask_refs: Vec<MaskRef>,
    letter_refs: Vec<MaskRef>,
}

static MASK_BANK: OnceLock<MaskBank> = OnceLock::new();

/// The reference glyph bank, rendered once (Go's `maskOnce.Do(buildMaskRefs)`).
pub(crate) fn mask_bank() -> &'static MaskBank {
    MASK_BANK.get_or_init(build_mask_bank)
}

/// Renders every reference glyph for the installed fonts. The work is split
/// by font (each worker renders its own face) and combined in a deterministic
/// order.
fn build_mask_bank() -> MaskBank {
    let fonts = font_candidates();
    let mut parsed: HashMap<String, ParsedFont> = HashMap::new();
    for bf in &fonts {
        if let Ok(p) = ParsedFont::parse(&bf.raw) {
            parsed.insert(bf.name.clone(), p);
        }
    }
    let results: Vec<Mutex<Option<FontResult>>> = fonts.iter().map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    let workers = fonts.len().clamp(1, 8);
    let alphabet = union_alphabet();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let fi = next.fetch_add(1, Ordering::Relaxed);
                if fi >= fonts.len() {
                    break;
                }
                let bf = &fonts[fi];
                let Some(parsed_font) = parsed.get(&bf.name) else {
                    continue;
                };
                let mut fr = FontResult { mask_refs: Vec::new(), letter_refs: Vec::new() };
                for px in MASK_REF_SIZES {
                    let face = parsed_font.face(px);
                    let (cw, ch) = mask_canvas_size(face.ascent_ceil(), px);
                    let mut canvas = Frame::filled(cw as u32, ch as u32, [0xff, 0xff, 0xff, 0xff]);
                    let mut xh = 0;
                    if let Some(f) = render_mask_glyph_canvas(&mut canvas, &face, 'x', px, 0) {
                        xh = f.h;
                    }
                    let mut cap_h = 0;
                    if let Some(f) = render_mask_glyph_canvas(&mut canvas, &face, 'H', px, 0) {
                        cap_h = f.h;
                    }
                    if xh == 0 || cap_h == 0 {
                        continue; // symbol fonts and fonts without Latin shapes
                    }
                    for r in &alphabet {
                        let Some(feat) = render_mask_glyph_canvas(&mut canvas, &face, *r, px, 0)
                        else {
                            continue;
                        };
                        let ref_ = MaskRef {
                            r: *r,
                            font: bf.name.clone(),
                            font_id: fi as i16,
                            px,
                            xh,
                            cap_h,
                            f: feat,
                        };
                        if DIGIT_ALPHABET.contains(*r) {
                            fr.mask_refs.push(ref_.clone());
                        }
                        if LETTER_ALPHABET.contains(*r) {
                            fr.letter_refs.push(ref_);
                        }
                    }
                }
                if let Ok(mut slot) = results[fi].lock() {
                    *slot = Some(fr);
                }
            });
        }
    });
    let mut mask_refs: Vec<MaskRef> = Vec::new();
    let mut letter_refs: Vec<MaskRef> = Vec::new();
    for slot in &results {
        if let Ok(guard) = slot.lock() {
            if let Some(fr) = guard.as_ref() {
                mask_refs.extend(fr.mask_refs.iter().cloned());
                letter_refs.extend(fr.letter_refs.iter().cloned());
            }
        }
    }
    let mut key_refs: Vec<MaskRef> = Vec::new();
    if mask_refs.is_empty() && letter_refs.is_empty() {
        return MaskBank {
            mask_refs,
            letter_refs,
            key_refs,
            mask_refs_by_h: Vec::new(),
            letter_refs_by_h: Vec::new(),
            key_refs_by_h: Vec::new(),
            parsed,
            err: Some("no reference fonts".into()),
        };
    }
    let mask_refs_by_h = build_ref_index(&mask_refs);
    let letter_refs_by_h = build_ref_index(&letter_refs);
    // A calculator's key labels also show ×, ÷ and −, which are not in the
    // ordinary text alphabet. They are the same concept glyphs, read by the
    // same ink distributions.
    key_refs.extend(letter_refs.iter().cloned());
    for r in &mask_refs {
        if !LETTER_ALPHABET.contains(r.r) {
            key_refs.push(r.clone());
        }
    }
    let key_refs_by_h = build_ref_index(&key_refs);
    MaskBank {
        mask_refs,
        letter_refs,
        key_refs,
        mask_refs_by_h,
        letter_refs_by_h,
        key_refs_by_h,
        parsed,
        err: None,
    }
}

/// Checks the reference's font size against the observed line's x-height and
/// cap/ascender band. This stops a 14 px capital from matching a lowercase
/// glyph rendered at 20 px, which has the same pixel height.
pub(crate) fn ref_size_fits(ref_: &MaskRef, g: &Glyph) -> bool {
    if g.m.xh <= 0 {
        return true;
    }
    let xh = g.m.xh;
    let mut line_h = g.m.base - g.m.asc_top.min(g.m.x_top) + 1;
    if line_h < 1 {
        line_h = xh;
    }
    // A glyph itself may be the whole observed text (a lone key label): its
    // height can stand for either x-height or cap-height. The height filter
    // on the glyph already constrains the class; here we only need the font
    // size to match one of the line's two scales.
    // The reference bank is rendered at fixed sizes (… 28, 32, 40, 48 …): a
    // display's digits at a size between two of them (a calculator's 34 px
    // display: 26 px tall) must still find a reference of their size, or a
    // letter reference (an 's' for a '5') takes their place. A font's
    // x-height/cap-height drifts a few pixels across sizes, so ±4 px is the
    // same size, ±2 px was too narrow on a desktop whose only font is DejaVu.
    if ref_.xh > 0 && abs64(ref_.xh - xh) <= 4 {
        return true;
    }
    if ref_.cap_h > 0 && abs64(ref_.cap_h - line_h) <= 4 {
        return true;
    }
    false
}

/// The reference indices whose pixel height is close to `h`.
fn candidate_hits(by_h: &[Vec<i32>], h: i32) -> Vec<i32> {
    if h < 0 || h >= by_h.len() as i32 {
        return Vec::new();
    }
    let mut out: Vec<i32> = Vec::new();
    for dh in -2..=2 {
        let hh = h + dh;
        if hh >= 0 && hh < by_h.len() as i32 {
            out.extend_from_slice(&by_h[hh as usize]);
        }
    }
    out
}

/// The four quarter-pixel renderings of a reference (phase 0 is the stored
/// reference). They are computed on demand and cached: only glyphs/sizes
/// actually seen on screen pay for the extra renders.
fn phase_variants(ref_: &MaskRef, bank: &MaskBank) -> Arc<[GlyphFeatures; 4]> {
    let key = (ref_.font.clone(), ref_.px, ref_.r);
    static PHASE_CACHE: OnceLock<Mutex<HashMap<(String, i32, char), Arc<[GlyphFeatures; 4]>>>>
        = OnceLock::new();
    let cache = PHASE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(v) = guard.get(&key) {
            return v.clone();
        }
    }
    let mut out = [ref_.f; 4];
    if let Some(fnt) = bank.parsed.get(&ref_.font) {
        let face = fnt.face(ref_.px);
        for (i, ph) in [16, 32, 48].into_iter().enumerate() {
            if let Some(f) = render_mask_glyph_phase(&face, ref_.r, ref_.px, ph) {
                out[i + 1] = f;
            }
        }
    }
    let out = Arc::new(out);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, out.clone());
    }
    out
}

/// Reports whether `r` is an ASCII letter.
pub(crate) fn is_letter_rune(r: char) -> bool {
    r.is_ascii_uppercase() || r.is_ascii_lowercase()
}

/// The observed line's scale, computed once per classification:
/// `shape_distance` adds the size/class/height priors for every reference and
/// the observed side of those ratios does not change between them.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ShapeScale {
    xh: i32,
    line_h: i32,
    has_xh: bool,
}

/// Builds the line scale of a glyph (`None` when the line metrics are absent).
pub(crate) fn new_shape_scale(g: Option<&Glyph>) -> ShapeScale {
    let Some(g) = g else {
        return ShapeScale::default();
    };
    if g.m.xh <= 0 {
        return ShapeScale::default();
    }
    let xh = g.m.xh;
    let mut line_h = g.m.base - g.m.asc_top.min(g.m.x_top) + 1;
    if line_h < 1 {
        line_h = xh;
    }
    ShapeScale { xh, line_h, has_xh: true }
}

impl ShapeScale {
    /// The shape distance between an observed glyph feature and one reference
    /// feature: ink distribution plus size/class/height priors that stop a
    /// same-shaped glyph at another font size or case winning a tie.
    /// The observed glyph's height ratios against the line scale.
    fn observed_ratios(&self, f: &GlyphFeatures) -> (f64, f64) {
        if self.has_xh {
            (
                f.h as f64 / f64::from(1.max(self.xh)),
                f.h as f64 / f64::from(1.max(self.line_h)),
            )
        } else {
            (0.0, 0.0)
        }
    }

    pub(crate) fn shape_distance(
        &self,
        f: &GlyphFeatures,
        ref_: &MaskRef,
        rf: &GlyphFeatures,
    ) -> f64 {
        // The observed side of the class ratios is the same for every
        // reference: compute it once per call.
        let (ratio_xh, ratio_line) = self.observed_ratios(f);
        self.shape_distance_ratios(f, ref_, rf, ratio_xh, ratio_line)
    }

    /// The distance with the observed glyph's height ratios already computed
    /// (`shape_distance`'s ratio_xh / ratio_line).
    fn shape_distance_ratios(
        &self,
        f: &GlyphFeatures,
        ref_: &MaskRef,
        rf: &GlyphFeatures,
        ratio_xh: f64,
        ratio_line: f64,
    ) -> f64 {
        let mut d = mask_distance(f, rf) + 0.005 * abs64(f.h - rf.h) as f64;
        if self.has_xh {
            // Prefer the reference whose x-height/cap-height is closest to the
            // observed line scale.
            let size_delta = abs64(ref_.xh - self.xh).min(abs64(ref_.cap_h - self.line_h));
            if size_delta > 1 {
                d += 0.003 * (size_delta - 1) as f64;
            }
            // Compare the glyph's height relative to the line's x-height/cap
            // band with the reference's own relative height. This separates an
            // uppercase I from an ascender l even when they tie as normalized
            // bars (a larger-size I used to match a smaller l exactly). Digits
            // and signs are exempt: their glyphs are often one pixel taller than
            // the font's cap-height, and a numeric line has no lowercase band.
            if is_letter_rune(ref_.r) {
                let ref_xh = rf.h as f64 / f64::from(1.max(ref_.xh));
                let ref_cap = rf.h as f64 / f64::from(1.max(ref_.cap_h));
                let class_delta = (ratio_xh - ref_xh).abs().min((ratio_line - ref_cap).abs());
                if class_delta > 0.18 {
                    d += 0.02 * (class_delta - 0.18);
                }
            }
        }
        d
    }
}

// ---- The classification memo --------------------------------------------------------

/// The key is everything `classify_ref_set` depends on; the memo is bounded
/// so a long run cannot grow without limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClassifyKey {
    set: u8,
    use_size: bool,
    w: i16,
    h: i16,
    xh: i16,
    line_h: i16,
    ink: u64,
    aspect: u64,
    dense: [u8; GLYPH_GRID_N],
}

/// The key is hashed by folding its 12x16 grid into one word first: the map's
/// hasher would otherwise mix all 192 bytes one at a time on every lookup.
impl std::hash::Hash for ClassifyKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.set.hash(state);
        self.use_size.hash(state);
        self.w.hash(state);
        self.h.hash(state);
        self.xh.hash(state);
        self.line_h.hash(state);
        self.ink.hash(state);
        self.aspect.hash(state);
        let mut g: u64 = 0x9e37_79b9_7f4a_7c15;
        for c in self.dense.chunks_exact(8) {
            let v = u64::from_le_bytes(c.try_into().unwrap());
            g = (g ^ v).wrapping_mul(0x100_0000_01b3);
        }
        let rest = self.dense.chunks_exact(8).remainder();
        let mut t: u64 = rest.len() as u64;
        for &b in rest {
            t = (t << 8) | b as u64;
        }
        g = (g ^ t).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        g.hash(state);
    }
}

#[derive(Clone, Debug)]
struct ClassifyVal {
    r: char,
    second: char,
    conf: f64,
    dist: f64,
    tight: Rect,
    probs: HashMap<char, f64>,
}

#[derive(Default)]
struct ClassifyMemo {
    m: HashMap<ClassifyKey, ClassifyVal>,
    order: Vec<ClassifyKey>,
}

const CLASSIFY_MEMO_LIMIT: usize = 8192;

static CLASSIFY_MEMO: OnceLock<Mutex<ClassifyMemo>> = OnceLock::new();

fn classify_memo() -> &'static Mutex<ClassifyMemo> {
    CLASSIFY_MEMO.get_or_init(|| Mutex::new(ClassifyMemo::default()))
}

fn clone_probs(p: &HashMap<char, f64>) -> HashMap<char, f64> {
    p.clone()
}

/// The size of the per-rune arrays in the match loop: one slot per ASCII rune,
/// then the calculator's × ÷ − and a spare bucket for any other rune a
/// reference set might hold.
const RUNE_SLOTS: usize = 132;

fn rune_slot(r: char) -> usize {
    let c = r as u32;
    if c < 128 {
        return c as usize;
    }
    match r {
        '×' => 128,
        '÷' => 129,
        '−' => 130,
        _ => 131,
    }
}

fn any_seen(b: &[bool; RUNE_SLOTS]) -> bool {
    b.iter().any(|v| *v)
}

#[derive(Clone, Copy, Debug)]
struct CandRef {
    d: f64,
    idx: i32,
}

impl Default for CandRef {
    fn default() -> Self {
        CandRef { d: f64::INFINITY, idx: 0 }
    }
}

#[derive(Clone, Default)]
struct FontCands {
    font_id: i16,
    font: String,
    n: usize,
    list: [CandRef; 3],
}

/// The result of matching one glyph against a reference set.
#[derive(Clone, Debug)]
pub(crate) struct ClassifyResult {
    pub r: char,
    pub conf: f64,
    pub second: char,
    pub dist: f64,
    pub tight: Rect,
    pub probs: HashMap<char, f64>,
}

/// The match loop: best distance per rune and, for each rune, the best
/// reference of each font (up to three sizes of every font).
#[allow(clippy::too_many_arguments)]
fn match_refs(
    f: &GlyphFeatures,
    g: &Glyph,
    idxs: &[i32],
    refs: &[MaskRef],
    scale: &ShapeScale,
    apply_size: bool,
    use_size: bool,
    est_px: i32,
    best_by_rune: &mut [f64; RUNE_SLOTS],
    seen_rune: &mut [bool; RUNE_SLOTS],
    slot_rune: &mut [char; RUNE_SLOTS],
    by_font: &mut [Vec<FontCands>; RUNE_SLOTS],
) -> f64 {
    for i in 0..RUNE_SLOTS {
        best_by_rune[i] = 0.0;
        seen_rune[i] = false;
        slot_rune[i] = '\0';
        by_font[i].clear();
    }
    let mut dist = f64::INFINITY;
    let (ratio_xh, ratio_line) = scale.observed_ratios(f);
    for ii in idxs {
        let ref_ = &refs[*ii as usize];
        if apply_size && !ref_size_fits(ref_, g) {
            continue;
        }
        // No size fit at all: fall back to the estimated font size, not
        // to a huge glyph whose normalized aspect happens to match.
        if !apply_size && use_size && est_px > 0 && abs64(ref_.px - est_px) > 4 {
            continue;
        }
        let d = scale.shape_distance_ratios(f, ref_, &ref_.f, ratio_xh, ratio_line);
        let sl = rune_slot(ref_.r);
        if !seen_rune[sl] || d < best_by_rune[sl] {
            best_by_rune[sl] = d;
            seen_rune[sl] = true;
            slot_rune[sl] = ref_.r;
        }
        let fcs = &mut by_font[sl];
        let gi = match fcs.iter().position(|fc| fc.font_id == ref_.font_id) {
            Some(i) => i,
            None => {
                fcs.push(FontCands {
                    font_id: ref_.font_id,
                    font: ref_.font.clone(),
                    n: 0,
                    list: [CandRef::default(); 3],
                });
                fcs.len() - 1
            }
        };
        let fc = &mut fcs[gi];
        let mut pos = fc.n;
        for i in 0..fc.n {
            if d < fc.list[i].d {
                pos = i;
                break;
            }
        }
        if pos < 3 {
            if fc.n < 3 {
                fc.n += 1;
            }
            let mut i = fc.n - 1;
            while i > pos {
                fc.list[i] = fc.list[i - 1];
                i -= 1;
            }
            fc.list[pos] = CandRef { d, idx: *ii };
        }
        if d < dist {
            dist = d;
        }
    }
    dist
}

/// Matches a glyph's ink distribution against one reference set. It returns
/// the best rune, its posterior, the runner-up, the best distance, the tight
/// box and the full posterior map. When `use_size` is set, references whose
/// font size does not match the observed line are rejected; if that rejects
/// everything, the filter is dropped once so a strange line metric can never
/// make a glyph unreadable.
pub(crate) fn classify_ref_set(
    g: &Glyph,
    ctx: &GlyphCtx,
    refs: &[MaskRef],
    by_h: &[Vec<i32>],
    use_size: bool,
    set: u8,
) -> Option<ClassifyResult> {
    let (f, tight_box) = soft_glyph_features(g, ctx)?;
    let h = f.h;
    if h <= 0 || h >= 64 {
        return None;
    }
    let idxs = candidate_hits(by_h, h);
    if idxs.is_empty() {
        return None;
    }
    let mut memo_key = ClassifyKey {
        set,
        use_size,
        w: f.w as i16,
        h: f.h as i16,
        xh: 0,
        line_h: 0,
        ink: f.ink.to_bits(),
        aspect: f.aspect.to_bits(),
        dense: f.dense,
    };
    if g.m.xh > 0 {
        let line_h = g.m.base - g.m.asc_top.min(g.m.x_top) + 1;
        memo_key.xh = g.m.xh as i16;
        memo_key.line_h = line_h as i16;
    }
    if let Ok(guard) = classify_memo().lock() {
        if let Some(cached) = guard.m.get(&memo_key) {
            return Some(ClassifyResult {
                r: cached.r,
                conf: cached.conf,
                second: cached.second,
                dist: cached.dist,
                tight: cached.tight,
                probs: clone_probs(&cached.probs),
            });
        }
    }
    let mut best_by_rune = [0.0f64; RUNE_SLOTS];
    let mut seen_rune = [false; RUNE_SLOTS];
    let mut slot_rune = ['\0'; RUNE_SLOTS];
    let mut by_font: [Vec<FontCands>; RUNE_SLOTS] = std::array::from_fn(|_| Vec::new());
    let scale = new_shape_scale(Some(g));
    let mut est_px = 0;
    if g.m.xh > 0 {
        let line_h = g.m.base - g.m.asc_top.min(g.m.x_top) + 1;
        if line_h > 0 {
            est_px = (line_h as f64 / 0.72).round() as i32;
        }
    }
    // The first two passes only fill the per-rune arrays (best distance,
    // best per font); the overall best distance is recomputed after the
    // phase refinement.
    match_refs(
        &f,
        g,
        &idxs,
        refs,
        &scale,
        use_size,
        use_size,
        est_px,
        &mut best_by_rune,
        &mut seen_rune,
        &mut slot_rune,
        &mut by_font,
    );
    if !idxs.is_empty() && !any_seen(&seen_rune) && use_size {
        match_refs(
            &f,
            g,
            &idxs,
            refs,
            &scale,
            false,
            use_size,
            est_px,
            &mut best_by_rune,
            &mut seen_rune,
            &mut slot_rune,
            &mut by_font,
        );
    }
    if !any_seen(&seen_rune) {
        return None;
    }
    // Refine the closest rune candidates with quarter-pixel reference phases.
    // The single-phase bank narrows the candidates; this pass removes the
    // 1-pixel differences that a fractional glyph advance causes in real text.
    struct Rc {
        r: char,
        d: f64,
        slot: usize,
    }
    let mut rank: Vec<Rc> = Vec::with_capacity(idxs.len() / 8 + 8);
    let mut dmin = f64::INFINITY;
    for sl in 0..RUNE_SLOTS {
        if !seen_rune[sl] {
            continue;
        }
        rank.push(Rc { r: slot_rune[sl], d: best_by_rune[sl], slot: sl });
        dmin = dmin.min(best_by_rune[sl]);
    }
    if rank.is_empty() {
        return None;
    }
    rank.sort_by(|a, b| {
        if a.d != b.d {
            a.d.partial_cmp(&b.d).unwrap_or(std::cmp::Ordering::Equal)
        } else {
            a.r.cmp(&b.r)
        }
    });
    let mut n_refine = rank.len();
    for i in 1..rank.len() {
        if rank[i].d > dmin + 0.10 || i >= 16 {
            n_refine = i;
            break;
        }
    }
    let bank = mask_bank();
    let phase_refine = |sl: usize, best_by_rune: &mut [f64; RUNE_SLOTS]| {
        let fm = &by_font[sl];
        if fm.is_empty() {
            return;
        }
        // Pick the closest fonts first, then include each font's two closest
        // sizes: the exact font/size may not be the single lowest raw score
        // before phase correction.
        struct FontGroup {
            name: String,
            d: f64,
            n: usize,
            list: [CandRef; 3],
        }
        let mut groups: Vec<FontGroup> = Vec::with_capacity(fm.len());
        for fc in fm {
            let mut gd = f64::INFINITY;
            for k in 0..fc.n {
                gd = gd.min(fc.list[k].d);
            }
            groups.push(FontGroup { name: fc.font.clone(), d: gd, n: fc.n, list: fc.list });
        }
        groups.sort_by(|a, b| {
            if a.d != b.d {
                a.d.partial_cmp(&b.d).unwrap_or(std::cmp::Ordering::Equal)
            } else {
                a.name.cmp(&b.name)
            }
        });
        if groups.len() > 20 {
            groups.truncate(20);
        }
        let mut best_refined = best_by_rune[sl];
        let (ratio_xh, ratio_line) = scale.observed_ratios(&f);
        for grp in &groups {
            for k in 0..grp.n {
                let ref_ = &refs[grp.list[k].idx as usize];
                let pv = phase_variants(ref_, bank);
                for p in 0..4 {
                    let rf = &pv[p];
                    if !rf.valid {
                        continue;
                    }
                    let dd = scale.shape_distance_ratios(&f, ref_, rf, ratio_xh, ratio_line);
                    if dd < best_refined {
                        best_refined = dd;
                    }
                }
            }
        }
        best_by_rune[sl] = best_refined;
    };
    phase_refine(rank[0].slot, &mut best_by_rune);
    for i in 1..n_refine {
        phase_refine(rank[i].slot, &mut best_by_rune);
    }
    let mut best: HashMap<char, f64> = HashMap::with_capacity(rank.len());
    let mut d = f64::INFINITY;
    for sl in 0..RUNE_SLOTS {
        if !seen_rune[sl] {
            continue;
        }
        best.insert(slot_rune[sl], best_by_rune[sl]);
        if best_by_rune[sl] < d {
            d = best_by_rune[sl];
        }
    }
    let (r, conf, second, probs) = probability_from_distances(&best);
    if r == '\0' {
        return None;
    }
    if let Ok(mut guard) = classify_memo().lock() {
        if !guard.m.contains_key(&memo_key) {
            if guard.order.len() >= CLASSIFY_MEMO_LIMIT {
                let drop = CLASSIFY_MEMO_LIMIT / 4;
                let old: Vec<ClassifyKey> = guard.order.drain(..drop).collect();
                for k in old {
                    guard.m.remove(&k);
                }
            }
            guard.order.push(memo_key);
        }
        guard.m.insert(
            memo_key,
            ClassifyVal {
                r,
                second,
                conf,
                dist: d,
                tight: tight_box,
                probs: clone_probs(&probs),
            },
        );
    }
    Some(ClassifyResult { r, conf, second, dist: d, tight: tight_box, probs })
}

/// Renormalizes a posterior map and picks its best and second runes
/// deterministically.
pub(crate) fn normalize_probs(probs: &mut HashMap<char, f64>) -> (char, f64, char) {
    let mut sum = 0.0;
    for p in probs.values() {
        sum += *p;
    }
    if sum <= 0.0 {
        return ('\0', 0.0, '\0');
    }
    for p in probs.values_mut() {
        *p = round(*p / sum, 4.0);
    }
    let mut v: Vec<(char, f64)> = probs.iter().map(|(r, p)| (*r, *p)).collect();
    v.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });
    let best_r = v[0].0;
    let best_p = v[0].1;
    let second_r = if v.len() > 1 { v[1].0 } else { '\0' };
    (best_r, round(best_p, 4.0), second_r)
}

/// Multiplies one rune's posterior if it is already a candidate.
pub(crate) fn boost_prob(probs: &mut HashMap<char, f64>, r: char, factor: f64) {
    if let Some(v) = probs.get_mut(&r) {
        *v *= factor;
    }
}

fn prob_of(probs: &HashMap<char, f64>, r: char) -> f64 {
    *probs.get(&r).unwrap_or(&0.0)
}

fn set_prob(probs: &mut HashMap<char, f64>, r: char, v: f64) {
    probs.insert(r, v);
}

fn ensure_prob(probs: &mut HashMap<char, f64>, r: char, base: f64) {
    if prob_of(probs, r) < base {
        probs.insert(r, base);
    }
}

/// Resolves punctuation that is too small to carry a font shape: a dot on the
/// baseline is '.', a dot below it is ',', a mark above the x-height is a
/// quote, a wide short bar is a hyphen, and two stacked dots are a colon. The
/// dense shape model gives the candidates; the line position supplies the
/// semantics. Returns true when the posterior was changed.
pub(crate) fn apply_mark_prior(
    g: &Glyph,
    ctx: &GlyphCtx,
    tight: Rect,
    probs: &mut HashMap<char, f64>,
) -> bool {
    if g.m.xh <= 0 || probs.is_empty() {
        return false;
    }
    let xh = g.m.xh as f64;
    let h = tight.h() as f64;
    let w = tight.w() as f64;
    if h > f64::max(4.0, 0.70 * xh) && w > f64::max(4.0, 0.55 * xh) {
        return false;
    }
    let mut changed = false;
    let mid_y = (tight.y0 + tight.y1 - 1) as f64 / 2.0;
    let above_base = g.m.base as f64 - mid_y; // how far above the baseline the mark sits
    // A line whose whole height is the mark itself (a lone minus or dot
    // label) has no baseline to place the mark on: position cannot say
    // "at the baseline" or "above the middle".
    let line_h = g.m.base - g.m.asc_top.min(g.m.x_top) + 1;
    let degenerate = g.m.base - g.m.x_top <= 1 || (line_h <= 4 && tight.h() >= line_h - 1);
    let below = tight.y1 > g.m.base + 1 + 1.max(g.m.xh / 8);
    let above = !degenerate && tight.y1 <= g.m.x_top + 1.max(g.m.xh / 4);
    let at_base = above_base <= 0.18 * xh;
    // A wide, short bar floating between the baseline and the x-height is a
    // hyphen/minus; the same bar sitting on the baseline is a period (a
    // 10 px decimal point is two pixels wide and one tall).
    // A hyphen is a horizontal bar: wider than tall (a 1-px stroke with its
    // anti-aliased row is 3x2), floating at the middle or the whole line.
    if h <= f64::max(2.0, 0.30 * xh)
        && w > h
        && w * 2.0 >= h * 3.0
        && w >= 2.0
        && (above_base >= 0.18 * xh || degenerate)
        && !below
    {
        set_prob(probs, '-', f64::max(prob_of(probs, '-'), 0.85));
        boost_prob(probs, '_', 0.15);
        boost_prob(probs, '.', 0.2);
        boost_prob(probs, ',', 0.2);
        changed = true;
    } else if w <= f64::max(3.0, 0.55 * xh) && h <= f64::max(4.0, 0.70 * xh) {
        // Tiny compact marks carry almost no shape at 2–3 px: their place on
        // the line is the evidence that decides punctuation.
        ensure_prob(probs, '.', 0.01);
        ensure_prob(probs, ',', 0.01);
        ensure_prob(probs, '\'', 0.01);
        ensure_prob(probs, '"', 0.01);
        ensure_prob(probs, ':', 0.01);
        ensure_prob(probs, ';', 0.01);
        if above {
            set_prob(probs, '\'', f64::max(prob_of(probs, '\'') * 4.0, 0.65));
            set_prob(probs, '"', f64::max(prob_of(probs, '"') * 2.0, 0.2));
            set_prob(probs, '`', f64::max(prob_of(probs, '`') * 2.0, 0.1));
            set_prob(probs, '.', prob_of(probs, '.') * 0.2);
            set_prob(probs, ',', prob_of(probs, ',') * 0.2);
            set_prob(probs, '-', prob_of(probs, '-') * 0.2);
        } else if below {
            set_prob(probs, ',', f64::max(prob_of(probs, ',') * 5.0, 0.75));
            set_prob(probs, ';', f64::max(prob_of(probs, ';') * 2.0, 0.15));
            set_prob(probs, '.', prob_of(probs, '.') * 0.2);
            set_prob(probs, '-', prob_of(probs, '-') * 0.2);
            set_prob(probs, '\'', prob_of(probs, '\'') * 0.2);
            set_prob(probs, '"', prob_of(probs, '"') * 0.2);
        } else if at_base {
            set_prob(probs, '.', f64::max(prob_of(probs, '.') * 4.0, 0.8));
            set_prob(probs, ',', prob_of(probs, ',') * 0.25);
            set_prob(probs, '\'', prob_of(probs, '\'') * 0.2);
            set_prob(probs, '-', prob_of(probs, '-') * 0.15);
        }
        changed = true;
    }
    // Two stacked dots: ':' or ';' (a semicolon descends below the baseline).
    if h >= 0.35 * xh && h <= 0.85 * xh && w <= 0.5 * xh {
        let (bmp, bw, bh) = glyph_mask_bitmap(g, ctx, tight);
        if !bmp.is_empty() && bw > 0 && bh > 0 {
            let f = measure_sign(&bmp, bw, bh);
            if f.comps == 2 && f.holes == 0 {
                if below {
                    boost_prob(probs, ';', 4.0);
                } else {
                    boost_prob(probs, ':', 4.0);
                }
                changed = true;
            }
        }
    }
    changed
}

/// Turns per-rune best distances into a calibrated probability distribution:
/// p(r) ∝ exp(-(d(r)-min)/T). The temperature adapts to the best distance
/// (renderer/hinting noise), so an exact font match gives a sharp posterior
/// while a novel font stays soft enough for the word context to resolve close
/// forms.
pub(crate) fn probability_from_distances(
    best: &HashMap<char, f64>,
) -> (char, f64, char, HashMap<char, f64>) {
    if best.is_empty() {
        return ('\0', 0.0, '\0', HashMap::new());
    }
    let mut dmin = f64::INFINITY;
    let mut best_r = '\0';
    for (&r, &d) in best.iter() {
        if d < dmin || (d == dmin && r < best_r) {
            dmin = d;
            best_r = r;
        }
    }
    let mut temp = 0.004 + 0.55 * dmin;
    if temp < 0.004 {
        temp = 0.004;
    }
    if temp > 0.012 {
        temp = 0.012;
    }
    let mut sum = 0.0;
    let mut probs: HashMap<char, f64> = HashMap::with_capacity(best.len());
    for (&r, &d) in best.iter() {
        let p = (-(d - dmin) / temp).exp();
        probs.insert(r, p);
        sum += p;
    }
    if sum <= 0.0 {
        return ('\0', 0.0, '\0', HashMap::new());
    }
    for p in probs.values_mut() {
        *p = round(*p / sum, 4.0);
    }
    let best_p = *probs.get(&best_r).unwrap_or(&0.0);
    let mut second_r = '\0';
    let mut second_p = 0.0;
    for (&r, &p) in probs.iter() {
        if r == best_r {
            continue;
        }
        if p > second_p || (p == second_p && (second_r == '\0' || r < second_r)) {
            second_p = p;
            second_r = r;
        }
    }
    (best_r, round(best_p, 4.0), second_r, probs)
}

/// The file name of a path.
pub(crate) fn base_name(p: &str) -> &str {
    match p.rfind('/') {
        Some(i) => &p[i + 1..],
        None => p,
    }
}

// ---- The legacy square masks (DigitMasks) ------------------------------------------

#[allow(dead_code)]
static DIGIT_MASKS: OnceLock<HashMap<char, Vec<GlyphMask>>> = OnceLock::new();

/// Returns the approximate mask numbers of a digit or operator as the concept
/// space holds them: the UI font's rendering at 10 px, else the engine's
/// font. This is the public entropy-mask view used when seeding symbol
/// concepts.
#[allow(dead_code)]
pub fn digit_masks(r: char) -> Vec<GlyphMask> {
    let bank = mask_bank();
    if bank.err.is_some() {
        return Vec::new();
    }
    let masks = DIGIT_MASKS.get_or_init(|| {
        let mut digit_masks: HashMap<char, Vec<GlyphMask>> = HashMap::new();
        let fonts = font_candidates();
        if fonts.is_empty() {
            return digit_masks;
        }
        // Prefer DejaVu Sans when present, else the first usable font.
        let mut best_idx = None;
        for (i, f) in fonts.iter().enumerate() {
            if f.name.contains("dejavusans") && !f.name.contains("mono") {
                best_idx = Some(i);
                break;
            }
        }
        let best_idx = best_idx.unwrap_or(0);
        let Ok(parsed) = ParsedFont::parse(&fonts[best_idx].raw) else {
            return digit_masks;
        };
        let face = parsed.face(10);
        for rr in DIGIT_ALPHABET.chars() {
            if render_mask_glyph(&face, rr, 10).is_none() {
                continue;
            }
            digit_masks.insert(rr, render_mask_glyph_masks(&face, rr));
        }
        digit_masks
    });
    masks.get(&r).cloned().unwrap_or_default()
}

/// Renders a rune and returns its legacy 3..6 square ink-share masks (at a 40%
/// tone cut, tight to its ink).
#[allow(dead_code)]
fn render_mask_glyph_masks(face: &GlyphFace, r: char) -> Vec<GlyphMask> {
    const SIZE: i32 = 64;
    let mut img = Frame::filled(SIZE as u32, SIZE as u32, [0xff, 0xff, 0xff, 0xff]);
    let dot_y = face.ascent_ceil() + 10;
    // Go: `d.Dot = fixed.P(6, face.Metrics().Ascent.Ceil()+10)` over a 64×64
    // canvas, drawn through the Go-faithful mask so the 40% tone cut sees
    // Go's coverage.
    let Some(mask) = face.go_glyph_mask(r, 10, 6, dot_y) else {
        return Vec::new();
    };
    blit_go_mask_white(&mut img, &mask);
    let (mut bx0, mut by0, mut bx1, mut by1) = (SIZE, SIZE, 0, 0);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let c = img.at(x, y);
            if (c[0] as i32 + c[1] as i32 + c[2] as i32) < 450 {
                bx0 = bx0.min(x);
                by0 = by0.min(y);
                bx1 = bx1.max(x + 1);
                by1 = by1.max(y + 1);
            }
        }
    }
    if bx1 <= bx0 || by1 <= by0 || bx1 - bx0 > 60 || by1 - by0 > 60 {
        return Vec::new();
    }
    let w = bx1 - bx0;
    let h = by1 - by0;
    let mut bmp = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let c = img.at(bx0 + x, by0 + y);
            bmp[(y * w + x) as usize] = (c[0] as i32 + c[1] as i32 + c[2] as i32) < 450;
        }
    }
    masks_from_bitmap(&bmp, w, h)
}

/// Computes the legacy square masks over a binary glyph.
#[allow(dead_code)]
fn masks_from_bitmap(bmp: &[bool], w: i32, h: i32) -> Vec<GlyphMask> {
    if w == 0 || h == 0 || bmp.len() < (w * h) as usize {
        return Vec::new();
    }
    let mut ink = 0;
    for b in bmp.iter().take((w * h) as usize) {
        if *b {
            ink += 1;
        }
    }
    if ink == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for k in MASK_SIZES {
        let mut vals = vec![0.0f64; (k * k) as usize];
        for y in 0..h {
            let cy = (k - 1).min(y * k / h);
            for x in 0..w {
                if bmp[(y * w + x) as usize] {
                    let cx = (k - 1).min(x * k / w);
                    vals[(cy * k + cx) as usize] += 1.0;
                }
            }
        }
        let mut m = GlyphMask {
            k,
            vals: vec![0.0; vals.len()],
            rel: vec![0.0; vals.len()],
        };
        for i in 0..vals.len() {
            let v = vals[i] / (w * h) as f64;
            m.vals[i] = round(v, 4.0);
            m.rel[i] = round(v / ink as f64, 4.0);
        }
        out.push(m);
    }
    out
}

/// A small debug helper naming a reference.
#[allow(dead_code)]
pub(crate) fn fmt_font_ref(ref_: &MaskRef) -> String {
    format!("{}@{}", ref_.font, ref_.px)
}

// ---- Test support: rendering text lines -------------------------------------------

#[cfg(test)]
pub(crate) mod test_render {
    use super::*;
    use std::sync::Arc;

    /// Renders text black on white at a pixel size into a 1400×90 frame and
    /// returns the observation and a box around the drawn line (the Go tests'
    /// `renderReadText`).
    pub(crate) fn render_text(path: &str, px: i32, text: &str) -> Option<(Arc<Observation>, Rect)> {
        let raw = std::fs::read(path).ok()?;
        let parsed = ParsedFont::parse(&raw).ok()?;
        let face = parsed.face(px);
        let (w, h) = (1400u32, 90u32);
        let mut img = Frame::filled(w, h, [0xff, 0xff, 0xff, 0xff]);
        let asc = face.ascent_ceil();
        let pen = face.draw_string(&mut img, text, 20.0, (25 + asc) as f32);
        let width = (pen - 20.0).ceil() as i32;
        let box_ = Rect::new(12, 15, (20 + width + 12).min(1400), 75);
        Some((Observation::new_shared(1, Some(Arc::new(img)), None), box_))
    }

    /// Renders text in a bold face at a pixel size, optionally smeared with
    /// the left neighbour's ink the way LCD sub-pixel anti-aliasing leaves
    /// fringes that bridge glyphs (the Go tests' `renderBoldLine`).
    pub(crate) fn render_bold_line(
        path: &str,
        px: i32,
        text: &str,
        smear: f64,
    ) -> Option<(Arc<Observation>, Rect)> {
        let raw = std::fs::read(path).ok()?;
        let parsed = ParsedFont::parse(&raw).ok()?;
        let face = parsed.face(px);
        let (w, h) = (400u32, 60u32);
        let mut img = Frame::filled(w, h, [0xff, 0xff, 0xff, 0xff]);
        let asc = face.ascent_ceil();
        let pen = face.draw_string(&mut img, text, 20.0, (25 + asc) as f32);
        if smear > 0.0 {
            let src = img.data.clone();
            for y in 0..h as i32 {
                for x in 1..w as i32 {
                    let i = ((y * w as i32 + x) * 4) as usize;
                    let pi = ((y * w as i32 + x - 1) * 4) as usize;
                    let ink = (255.0 - src[i] as f64) + smear * (255.0 - src[pi] as f64);
                    let v = (255.0 - ink).max(0.0) as u8;
                    img.set(x, y, [v, v, v, 255]);
                }
            }
        }
        let width = (pen - 20.0).ceil() as i32;
        let box_ = Rect::new(12, 15, (20 + width + 12).min(400), 45);
        Some((Observation::new_shared(1, Some(Arc::new(img)), None), box_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn features_of_a_full_block() {
        let bmp = vec![true; 4 * 4];
        let f = glyph_features_of(&bmp, 4, 4);
        assert!(f.valid);
        assert_eq!((f.w, f.h), (4, 4));
        assert!((f.ink - 1.0).abs() < 1e-9);
        assert!((f.aspect - 1.0).abs() < 1e-9);
        // The resampling blurs the border cells down; the interior is solid.
        assert!(f.dense.iter().all(|v| *v > 100));
        assert_eq!(f.dense[8 * GLYPH_GRID_W + 6], 255);
    }

    #[test]
    fn features_of_an_empty_or_invalid_input() {
        assert!(!glyph_features_of(&[], 0, 0).valid);
        let f = glyph_features_of(&[false; 16], 4, 4);
        assert!(f.valid);
        assert_eq!(f.ink, 0.0);
        assert!(f.dense.iter().all(|v| *v == 0));
    }

    #[test]
    fn features_from_coverage_marks_ink_side() {
        // Left half ink, right half paper.
        let (w, h) = (8, 6);
        let mut cov = vec![0.0; w * h];
        for y in 0..h {
            for x in 0..w / 2 {
                cov[y * w + x] = 1.0;
            }
        }
        let f = features_from_coverage(&cov, w as i32, h as i32);
        assert!(f.valid);
        assert!((f.ink - 0.5).abs() < 1e-9);
        let left = f.dense[8 * GLYPH_GRID_W + 2];
        let right = f.dense[8 * GLYPH_GRID_W + 9];
        assert!(left > 200, "left cell {left}");
        assert!(right < 40, "right cell {right}");
    }

    #[test]
    fn mask_distance_orders_shapes() {
        let a = features_from_coverage(&vec![1.0; 64], 8, 8);
        let b = features_from_coverage(&vec![1.0; 64], 8, 8);
        let mut other = vec![0.0; 64];
        for y in 0..8 {
            for x in 0..4 {
                other[y * 8 + x] = 1.0;
            }
        }
        let c = features_from_coverage(&other, 8, 8);
        assert_eq!(mask_distance(&a, &b), 0.0);
        assert!(mask_distance(&a, &c) > mask_distance(&a, &b));
        let invalid = GlyphFeatures::default();
        assert_eq!(mask_distance(&a, &invalid), 1e9);
    }

    #[test]
    fn probability_from_distances_is_a_posterior() {
        let mut best = HashMap::new();
        best.insert('o', 0.10);
        best.insert('c', 0.20);
        let (r, conf, second, probs) = probability_from_distances(&best);
        assert_eq!(r, 'o');
        assert_eq!(second, 'c');
        assert!(conf > 0.5);
        let sum: f64 = probs.values().sum();
        assert!((sum - 1.0).abs() < 0.02, "sum {sum}");
        assert!(probs[&'o'] > probs[&'c']);
        let (r0, _, _, empty) = probability_from_distances(&HashMap::new());
        assert_eq!(r0, '\0');
        assert!(empty.is_empty());
    }

    #[test]
    fn probability_from_distances_breaks_ties_by_rune() {
        let mut best = HashMap::new();
        best.insert('o', 0.1);
        best.insert('c', 0.1);
        let (r, _, second, _) = probability_from_distances(&best);
        assert_eq!(r, 'c');
        assert_eq!(second, 'o');
    }

    #[test]
    fn normalize_probs_renormalizes_and_orders() {
        let mut probs = HashMap::new();
        probs.insert('a', 1.0);
        probs.insert('b', 3.0);
        probs.insert('c', 0.0);
        let (r, conf, second) = normalize_probs(&mut probs);
        assert_eq!(r, 'b');
        assert_eq!(conf, 0.75);
        assert_eq!(second, 'a');
        assert_eq!(probs[&'a'], 0.25);
    }

    #[test]
    fn shape_scale_priors_separate_case() {
        // A 14 px line: x-height 8, ascender band 10.
        let g = Glyph {
            m: LineMetrics { x_top: 30, base: 37, asc_top: 28, desc_bot: 40, xh: 8, thr: 30, seg_thr: 76 },
            ..Glyph::default()
        };
        let sc = new_shape_scale(Some(&g));
        assert!(sc.has_xh);
        assert_eq!((sc.xh, sc.line_h), (8, 10));
        let none = new_shape_scale(None);
        assert!(!none.has_xh);

        let mut ref_i = MaskRef {
            r: 'I',
            font: "f".into(),
            font_id: 0,
            px: 14,
            xh: 8,
            cap_h: 10,
            f: GlyphFeatures::default(),
        };
        let mut ref_l = ref_i.clone();
        ref_l.r = 'l';
        let f_obs = GlyphFeatures { w: 2, h: 10, aspect: 0.2, ink: 0.7, valid: true, ..Default::default() };
        let rf = GlyphFeatures { w: 2, h: 10, aspect: 0.2, ink: 0.7, valid: true, ..Default::default() };
        // An uppercase bar matches the capital reference, not the ascender one.
        ref_i.cap_h = 10;
        ref_l.cap_h = 13;
        let di = sc.shape_distance(&f_obs, &ref_i, &rf);
        let dl = sc.shape_distance(&f_obs, &ref_l, &rf);
        assert!(di <= dl, "I {di} should not be worse than l {dl}");
    }

    #[test]
    fn reference_render_produces_features() {
        let parsed = ParsedFont::parse(EMBEDDED_FONT).expect("embedded font parses");
        let face = parsed.face(14);
        let f = render_mask_glyph(&face, 'x', 14).expect("x renders");
        assert!(f.valid);
        assert!(f.w >= 4 && f.h >= 5, "x is {}x{}", f.w, f.h);
        let h = render_glyph_height(&face, 'H', 14);
        assert!(h > f.h, "H {h} taller than x {}", f.h);
        assert_eq!(render_glyph_height(&face, ' ', 14), 0);
    }

    #[test]
    fn reference_sizes_fit_the_line() {
        let g = Glyph {
            m: LineMetrics { x_top: 30, base: 37, asc_top: 28, desc_bot: 40, xh: 8, thr: 30, seg_thr: 76 },
            ..Glyph::default()
        };
        let mk = |xh, cap_h| MaskRef {
            r: 'x',
            font: "f".into(),
            font_id: 0,
            px: 14,
            xh,
            cap_h,
            f: GlyphFeatures::default(),
        };
        assert!(ref_size_fits(&mk(8, 10), &g));
        assert!(ref_size_fits(&mk(12, 14), &g)); // cap fits within ±4
        assert!(!ref_size_fits(&mk(20, 24), &g));
    }

    #[test]
    fn rune_slots_cover_ascii_and_signs() {
        assert_eq!(rune_slot('A'), 'A' as usize);
        assert_eq!(rune_slot('×'), 128);
        assert_eq!(rune_slot('÷'), 129);
        assert_eq!(rune_slot('−'), 130);
        assert_eq!(rune_slot('é'), 131);
    }

    #[test]
    fn base_name_is_the_last_path_segment() {
        assert_eq!(base_name("/usr/share/fonts/a.TTF"), "a.TTF");
        assert_eq!(base_name("plain.ttf"), "plain.ttf");
    }

    /// The mask bank renders glyphs the way Go does: `go_glyph_mask` (the
    /// ported x/image/font/opentype + x/image/vector fixed-point rasteriser)
    /// at Go's dot, blitted through `drawGlyphOver`'s `255 - alpha` and
    /// measured with Go's coverage / tight-box rules. These values are Go's
    /// own `buildMaskRefs` output for the embedded font at 24 px
    /// (JetBrainsMono-Regular.ttf) — the same numbers `reference.rs` pins for
    /// the reference table — so a rasteriser or threshold drift cannot move
    /// the shape model silently.
    #[test]
    fn mask_bank_matches_go_rendering() {
        let bank = mask_bank();
        if bank.err.is_some() {
            return;
        }
        let get = |r: char| {
            bank.mask_refs
                .iter()
                .chain(bank.letter_refs.iter())
                .find(|m| m.font == "jetbrains-mono" && m.px == 24 && m.r == r)
                .unwrap_or_else(|| panic!("jetbrains-mono@24 {r:?} missing from the mask bank"))
        };
        let z = get('0');
        assert_eq!((z.xh, z.cap_h), (14, 18));
        assert_eq!((z.f.w, z.f.h), (11, 18));
        assert_eq!(z.f.dense[0..6], [23, 52, 101, 148, 177, 187]);
        assert_eq!(z.f.dense[36..42], [206, 191, 143, 66, 24, 11]);
        assert!((z.f.ink - 0.439350956).abs() < 1e-9, "0 ink {}", z.f.ink);
        let one = get('1');
        assert_eq!((one.f.w, one.f.h), (11, 18));
        assert_eq!(one.f.dense[0..6], [4, 16, 47, 93, 145, 174]);
        assert!((one.f.ink - 0.321470019).abs() < 1e-9, "1 ink {}", one.f.ink);
        let h = get('H');
        assert_eq!((h.f.w, h.f.h), (11, 18));
        assert_eq!(h.f.dense[0..6], [147, 136, 92, 32, 5, 0]);
        let x = get('x');
        assert_eq!((x.f.w, x.f.h), (12, 14));
        assert_eq!(x.f.dense[0..6], [49, 74, 86, 48, 13, 0]);

        // A font without the alphabet still contributes references: Go's
        // `Face.Glyph` loads glyph 0 (.notdef) for a rune its cmap lacks and
        // `font.Drawer` draws it (it ignores the `ok` flag). Droid Sans
        // Fallback is such a font, so every rune it is asked for renders the
        // same .notdef box.
        let droid: Vec<&MaskRef> = bank
            .mask_refs
            .iter()
            .filter(|m| m.font == "droidsansfallbackfull" && m.px == 8)
            .collect();
        if let (Some(a), Some(b)) = (
            droid.iter().find(|m| m.r == '0'),
            droid.iter().find(|m| m.r == '1'),
        ) {
            assert_eq!(a.f.dense, b.f.dense, "fallback font renders .notdef for every rune");
            assert_eq!((a.xh, a.cap_h, a.f.w, a.f.h), (6, 6, 4, 6));
        }
    }
}
