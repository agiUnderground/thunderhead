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
        // The reference table (and its rune index) is fetched once for all of
        // the candidates, not once per candidate form.
        let table = glyph_reference_at(self.m.font_px()).ok();
        if let Some(t) = table.as_deref() {
            for (&r, &sc) in s.s.iter() {
                let Some(g) = t.by_rune.get(&r).and_then(|i| t.glyphs.get(*i)) else {
                    continue;
                };
                if g.grid.len() != grid.len() {
                    continue;
                }
                cands.push((r, sc, grid_distance(&grid, &g.grid)));
            }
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
#[allow(dead_code)]
fn reference_grid(r: char, font_px: i32) -> Option<Vec<f64>> {
    let t = glyph_reference_at(font_px).ok()?;
    t.by_rune.get(&r).and_then(|i| t.glyphs.get(*i)).map(|g| g.grid.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics(font_px: i32) -> LineMetrics {
        let span = (font_px as f64 * 0.72).round() as i32;
        LineMetrics {
            x_top: 100,
            base: 100 + span,
            asc_top: 100,
            desc_bot: 100 + span,
            xh: span,
            thr: 30,
            seg_thr: 76,
        }
    }

    #[test]
    fn font_px_from_the_ascender_band() {
        let m = LineMetrics { base: 100, asc_top: 28, ..Default::default() };
        assert_eq!(m.font_px(), 100);
        // Nothing taller than the baseline: unknown.
        assert_eq!(LineMetrics { base: 30, asc_top: 30, ..Default::default() }.font_px(), 0);
        assert_eq!(LineMetrics { base: 29, asc_top: 30, ..Default::default() }.font_px(), 0);
        // A tiny band is clamped to the smallest font.
        assert_eq!(LineMetrics { base: 32, asc_top: 30, ..Default::default() }.font_px(), 6);
    }

    #[test]
    fn ink_grid_is_the_ink_share_per_cell() {
        let (w, h) = (8, 9);
        let mut bmp = vec![false; w * h];
        for y in 0..h {
            for x in 0..w / 2 {
                bmp[y * w + x] = true;
            }
        }
        let g = Glyph { bw: w as i32, bh: h as i32, bmp, ..Glyph::default() };
        let grid = g.ink_grid(4, 3);
        assert_eq!(grid, vec![1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0]);
        // An empty glyph has no grid.
        assert!(Glyph::default().ink_grid(4, 3).is_empty());
    }

    #[test]
    fn ink_grid_never_leaves_an_empty_cell() {
        // A one-column glyph still gives every cell a share (cells are at
        // least one pixel wide).
        let g = Glyph { bw: 1, bh: 1, bmp: vec![true], ..Glyph::default() };
        let grid = g.ink_grid(4, 3);
        assert_eq!(grid.len(), 12);
        assert!(grid.iter().all(|v| *v == 1.0));
    }

    fn glyph_from_reference(r: char) -> (Glyph, LineMetrics) {
        let table = glyph_reference().expect("reference");
        let rg = table.glyphs.iter().find(|g| g.rune == r).expect("rune in the table");
        // Realise the reference 4×3 grid as a 40×30 bitmap (10×10 px cells).
        let (w, h) = (40i32, 30i32);
        let mut bmp = vec![false; (w * h) as usize];
        for cy in 0..3 {
            for cx in 0..4 {
                let share = rg.grid[(cy * 4 + cx) as usize];
                let n = (share * 100.0).round() as i32;
                for k in 0..n {
                    let x = cx * 10 + k % 10;
                    let y = cy * 10 + k / 10;
                    bmp[(y * w + x) as usize] = true;
                }
            }
        }
        let m = metrics(24);
        (Glyph { bw: w, bh: h, bmp, m, ..Glyph::default() }, m)
    }

    #[test]
    fn validates_a_reading_whose_grid_fits() {
        let (g, _m) = glyph_from_reference('o');
        let mut s = GlyphScores::default();
        s.best = 'o';
        s.conf = 0.6;
        s.s.insert('o', 0.60);
        s.s.insert('l', 0.58);
        let out = g.validate_by_entropy(s);
        assert!(out.validated);
        assert_eq!(out.best, 'o');
        assert!(!out.corrected);
        assert_eq!(out.grid.len(), 12);
        assert!(out.dist < 0.05, "dist {}", out.dist);
        assert!(out.conf > 0.6);
        assert!(out.conf <= 1.0);
    }

    #[test]
    fn corrects_a_reading_another_forms_grid_fits_better() {
        let (g, _m) = glyph_from_reference('o');
        let mut s = GlyphScores::default();
        s.best = 'l';
        s.conf = 0.6;
        s.s.insert('l', 0.60);
        s.s.insert('o', 0.58);
        let out = g.validate_by_entropy(s);
        assert!(out.validated);
        assert!(out.corrected);
        assert_eq!(out.best, 'o');
        assert!(out.dist < 0.05, "dist {}", out.dist);
    }

    #[test]
    fn does_not_swap_for_a_clearly_worse_form() {
        let (g, _m) = glyph_from_reference('o');
        let mut s = GlyphScores::default();
        s.best = 'o';
        s.conf = 0.9;
        s.s.insert('o', 0.90);
        s.s.insert('c', 0.40);
        let out = g.validate_by_entropy(s);
        assert_eq!(out.best, 'o');
        assert!(!out.corrected);
    }

    #[test]
    fn leaves_scores_alone_without_a_bitmap_or_candidates() {
        let mut s = GlyphScores::default();
        s.best = 'a';
        s.s.insert('a', 0.5);
        let out = Glyph::default().validate_by_entropy(s.clone());
        assert_eq!(out.best, 'a');
        assert!(!out.validated);
        let out = Glyph { bw: 2, bh: 2, bmp: vec![true; 4], ..Glyph::default() }
            .validate_by_entropy(GlyphScores::default());
        assert!(!out.validated);
    }

    #[test]
    fn reference_grid_only_for_known_runes() {
        assert!(reference_grid('o', 24).is_some());
        assert!(reference_grid('\u{4e00}', 24).is_none());
    }
}
