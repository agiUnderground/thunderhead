//! Port of `backend/internal/execution-engine/concept-space/v1/glyph_entropy.go`.
//!
//! The entropy validator of a letter: a letter's form is read geometrically
//! (strokes, holes, arches); the reading is then confirmed by its entropy: the
//! share of ink in each cell of a grid over the letter's bitmap — the raw
//! argument list of its glyph concept — is compared with the reference grid
//! of each candidate form. When two forms read alike (o / c, n / r, i / l at a
//! small size), the one whose ink layout fits better wins. The granularity of
//! the grid (cells across × down) can be changed; the font size the boxes
//! imply is what it would be tuned with.

use crate::*;

/// The grid of the entropy validator.
const VALIDATOR_COLS: i32 = 4;
const VALIDATOR_ROWS: i32 = 3;
/// Candidates within this of the best form compete.
const VALIDATOR_SWAP_SCORE: f64 = 0.25;
/// …and win by at least this much grid distance.
const VALIDATOR_SWAP_MARGIN: f64 = 0.08;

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

impl Glyph {
    /// The share of ink in each cell of a `cols` × `rows` grid over the glyph's
    /// bitmap, row by row (the validator's raw arguments).
    pub(crate) fn ink_grid(&self, cols: i32, rows: i32) -> Vec<f64> {
        if self.bmp.is_empty() || self.bw == 0 || self.bh == 0 || cols <= 0 || rows <= 0 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity((cols * rows) as usize);
        for cy in 0..rows {
            for cx in 0..cols {
                let x0 = cx * self.bw / cols;
                let x1 = (cx * self.bw / cols + 1).max((cx + 1) * self.bw / cols);
                let y0 = cy * self.bh / rows;
                let y1 = (cy * self.bh / rows + 1).max((cy + 1) * self.bh / rows);
                let mut ink = 0;
                let mut n = 0;
                let mut y = y0;
                while y < y1 && y < self.bh {
                    let mut x = x0;
                    while x < x1 && x < self.bw {
                        n += 1;
                        if self.bmp[(y * self.bw + x) as usize] {
                            ink += 1;
                        }
                        x += 1;
                    }
                    y += 1;
                }
                if n == 0 {
                    out.push(0.0);
                } else {
                    out.push(round(ink as f64 / n as f64, 3.0));
                }
            }
        }
        out
    }

    /// Confirms or corrects a letter's reading with the entropy validator: its
    /// ink grid against the reference grids of its best candidate forms. The
    /// confidence becomes the form's and the grid's: a reading whose layout
    /// fits its reference well is confirmed, one that fits another candidate
    /// better is corrected to it.
    pub(crate) fn validate_by_entropy(&self, mut s: GlyphScores) -> GlyphScores {
        if self.bmp.is_empty() || s.s.is_empty() {
            return s;
        }
        let grid = self.ink_grid(VALIDATOR_COLS, VALIDATOR_ROWS);
        let mut cands: Vec<(char, f64, f64)> = Vec::new();
        let font_px = self.m.font_px();
        for (&r, &sc) in s.s.iter() {
            let Some(ref_grid) = reference_grid(r, font_px) else {
                continue;
            };
            if ref_grid.len() != grid.len() {
                continue;
            }
            cands.push((r, sc, grid_distance(&grid, &ref_grid)));
        }
        if cands.is_empty() {
            return s;
        }
        // Ties are ordered by rune so the reading is deterministic (Go's map
        // iteration order is random).
        cands.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        if cands.len() > 4 {
            cands.truncate(4);
        }
        let first = cands[0];
        let mut best = first;
        for c in cands.iter().skip(1) {
            if c.1 >= best.1 - VALIDATOR_SWAP_SCORE && c.2 + VALIDATOR_SWAP_MARGIN <= best.2 {
                best = *c;
            }
        }
        s.best = best.0;
        // The form counts for seven parts, the entropy for three: a grid that
        // fits its reference (distance → 0) confirms, one that does not lowers.
        s.conf = round(clamp(best.1 * 0.7 + (1.0 - (1.0f64).min(best.2 * 2.0)) * 0.3, 0.0, 1.0), 3.0);
        s.grid = grid;
        s.dist = best.2;
        s.validated = true;
        if best.0 != first.0 {
            s.corrected = true;
        }
        s
    }
}

impl LineMetrics {
    /// The font size a line's letters imply: the ascender band of a Latin font
    /// is about 0.72 of its em.
    pub(crate) fn font_px(&self) -> i32 {
        if self.base <= self.asc_top {
            return 0;
        }
        let v = (self.base - self.asc_top) as f64 / 0.72 + 0.5;
        6.max(v as i32)
    }
}

/// The reference ink grid of a glyph, taken at the reference font size nearest
/// to the one the reading implies.
fn reference_grid(r: char, font_px: i32) -> Option<Vec<f64>> {
    let t = glyph_reference_at(font_px).ok()?;
    for g in &t.glyphs {
        if g.rune == r {
            return Some(g.grid.clone());
        }
    }
    None
}
