//! Port of `backend/internal/execution-engine/concept-space/v1/probe.go`.
//!
//! `Pixels` is the instrumented pixel reader handed to probers: every read
//! is counted per prober so the UI can show how much of the screen was
//! actually probed, and every sampling helper (color estimates, rectangle
//! confirmation, sequential tests, text-line detection) reads pixels only
//! through it.

use crate::*;

use std::cell::Cell;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// `Pixels` is the instrumented pixel reader handed to probers. Every read is
/// counted per prober so the UI can show how much of the screen was actually
/// probed; probers never touch the frame buffer directly.
pub struct Pixels {
    pub(crate) obs: Arc<Observation>,
    pub(crate) prober: String,
    reads: Cell<usize>,
    /// The read happens where digits are expected (a number pad, a
    /// calculator): small glyphs are read by their masks. A `Cell` because the
    /// letter prober turns it on for part of a run through `&Pixels`.
    pub(crate) digits: Cell<bool>,
    /// A numeric display: every glyph is one of the digit/operator symbols.
    pub(crate) digits_only: bool,
    /// Areas covered by another window lying over the thing being read
    /// (typically a message box over a terminal): their pixels read as
    /// `hide_rgb` (the surface's own background) so another window's text is
    /// never read as the thing's.
    pub(crate) hide: Vec<Rect>,
    pub(crate) hide_rgb: Rgb,
    /// Whether the space records individual pixel reads (debug overlay); read
    /// once when the reader is made so `at` stays a bounds check and a load.
    record: bool,
}

impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pixels")
            .field("prober", &self.prober)
            .field("reads", &self.reads.get())
            .field("digits", &self.digits.get())
            .field("digits_only", &self.digits_only)
            .field("hide", &self.hide.len())
            .finish()
    }
}

impl Pixels {
    /// An instrumented reader over `obs` attributed to the prober `prober`.
    pub fn new(obs: Arc<Observation>, prober: impl Into<String>) -> Pixels {
        let record = obs.space().is_some_and(|s| s.record_pixels());
        Pixels {
            obs,
            prober: prober.into(),
            reads: Cell::new(0),
            digits: Cell::new(false),
            digits_only: false,
            hide: Vec::new(),
            hide_rgb: Rgb::default(),
            record,
        }
    }

    /// Turns the "digits expected here" mode on or off for this reader.
    pub(crate) fn set_digits(&self, on: bool) {
        self.digits.set(on);
    }

    /// The observation being read.
    pub fn obs(&self) -> &Arc<Observation> {
        &self.obs
    }

    /// The prober this reader is attributed to.
    pub fn prober(&self) -> &str {
        &self.prober
    }

    /// The colour at (x, y); reads outside the frame are black.
    #[inline]
    pub fn at(&self, x: i32, y: i32) -> Rgb {
        let obs = &self.obs;
        if x < 0 || y < 0 || x >= obs.w || y >= obs.h {
            return Rgb::default();
        }
        if !self.hide.is_empty() {
            for h in &self.hide {
                if x >= h.x0 && x < h.x1 && y >= h.y0 && y < h.y1 {
                    self.add_reads(1);
                    return self.hide_rgb;
                }
            }
        }
        self.add_reads(1);
        if self.record {
            obs.record_read(x, y, &self.prober);
        }
        obs.pix.get((y * obs.w + x) as usize).copied().unwrap_or_default()
    }

    /// The frame's pixel buffer for bulk scans, when no overlay hides any
    /// pixels and reads are not being recorded (debug overlay): callers read
    /// the slice directly and add the read count with [`Pixels::add_reads`].
    #[inline]
    pub fn bulk_frame(&self) -> Option<&[Rgb]> {
        if self.hide.is_empty() && !self.record {
            Some(&self.obs.pix)
        } else {
            None
        }
    }

    /// The number of pixels read so far.
    pub fn reads(&self) -> usize {
        self.reads.get()
    }

    /// Record `n` pixel reads (for readers that scan a region directly).
    pub fn add_reads(&self, n: usize) {
        self.reads.set(self.reads.get() + n);
    }

    /// The frame dimensions.
    pub fn size(&self) -> (i32, i32) {
        (self.obs.w, self.obs.h)
    }

    /// A uniform random integer in `[0, n)` from the observation's
    /// deterministic random source (0 when `n <= 1`).
    pub fn rng_intn(&self, n: i32) -> i32 {
        if n <= 1 {
            return 0;
        }
        self.obs.next_intn(n)
    }

    /// A uniform random float in `[0, 1)` from the observation's
    /// deterministic random source.
    pub fn rng_f64(&self) -> f64 {
        self.obs.next_f64()
    }

    /// Sample `n` evenly spaced pixels of a row and return the dominant color.
    pub fn row_estimate(&self, y: i32, n: i32, tol: i32) -> ColorShare {
        let n = n.max(1).min(self.obs.w);
        let mut samples = Vec::with_capacity(n as usize);
        for i in 0..n {
            samples.push(self.at((i * 2 + 1) * self.obs.w / (n * 2), y));
        }
        dominant_of(&samples, tol)
    }

    /// Sample `n` evenly spaced pixels of a column and return the dominant
    /// color.
    pub fn line_estimate(&self, x: i32, n: i32, tol: i32) -> ColorShare {
        let n = n.max(1).min(self.obs.h);
        let mut samples = Vec::with_capacity(n as usize);
        for i in 0..n {
            samples.push(self.at(x, (i * 2 + 1) * self.obs.h / (n * 2)));
        }
        dominant_of(&samples, tol)
    }

    /// The fraction of `n` evenly spaced pixels of a row within `tol` of `c`.
    pub fn row_share(&self, y: i32, n: i32, c: Rgb, tol: i32) -> f64 {
        let n = n.max(1).min(self.obs.w);
        let mut hits = 0;
        for i in 0..n {
            if similar(self.at((i * 2 + 1) * self.obs.w / (n * 2), y), c, tol) {
                hits += 1;
            }
        }
        hits as f64 / n as f64
    }

    /// The fraction of `n` jittered pixels of `r` within `tol` of `c`.
    pub fn similar_share(&self, r: Rect, n: i32, c: Rgb, tol: i32) -> f64 {
        let r = r.clamp(self.obs.w, self.obs.h);
        if r.area() == 0 || n <= 0 {
            return 0.0;
        }
        let mut hits = 0;
        for _ in 0..n {
            let x = r.x0 + self.rng_intn(r.w());
            let y = r.y0 + self.rng_intn(r.h());
            if similar(self.at(x, y), c, tol) {
                hits += 1;
            }
        }
        hits as f64 / n as f64
    }

    /// The fraction of an evenly spaced 8×4 grid of samples of `r` within
    /// `tol` of `c`: deterministic, for checks that must not flicker.
    pub fn grid_share(&self, r: Rect, c: Rgb, tol: i32) -> f64 {
        let r = r.clamp(self.obs.w, self.obs.h);
        if r.area() == 0 {
            return 0.0;
        }
        let mut hits = 0;
        let mut total = 0;
        for gy in 0..4 {
            for gx in 0..8 {
                let x = r.x0 + (2 * gx + 1) * r.w() / 16;
                let y = r.y0 + (2 * gy + 1) * r.h() / 8;
                total += 1;
                if similar(self.at(x, y), c, tol) {
                    hits += 1;
                }
            }
        }
        hits as f64 / total as f64
    }

    /// Score a rectangle as one uniform color distinct from its surroundings:
    /// inside/border similarity to the color and outside dissimilarity.
    pub fn uniform_rect(&self, r: Rect, c: Rgb, tol: i32, n: i32) -> RectConfirm {
        let mut out = RectConfirm::default();
        let r = r.clamp(self.obs.w, self.obs.h);
        if r.area() == 0 {
            return out;
        }
        let inner = Rect::new(
            r.x0 + r.w() / 5,
            r.y0 + r.h() / 5,
            r.x1 - r.w() / 5,
            r.y1 - r.h() / 5,
        );
        if inner.area() > 0 {
            out.inside = self.similar_share(inner, n, c, tol);
        }
        let mut hits = 0;
        let mut total = 0;
        let per_edge = 2.max(n / 4);
        for i in 0..per_edge {
            let t = (i as f64 + 0.5) / per_edge as f64;
            let x = r.x0 + (t * r.w() as f64) as i32;
            let y = r.y0 + (t * r.h() as f64) as i32;
            for (px, py) in [(r.x0 + 1, y), (r.x1 - 2, y), (x, r.y0 + 1), (x, r.y1 - 2)] {
                total += 1;
                if similar(self.at(px, py), c, tol) {
                    hits += 1;
                }
            }
        }
        out.border = hits as f64 / total as f64;
        // Outside ring sampled directly along the four sides (a ring is thin
        // next to a big rectangle, so rejection sampling would collect too few
        // points and make the estimate flicker).
        let pad = 4.max(10.min(r.h() / 4));
        let mut hits = 0;
        let mut total = 0;
        for _ in 0..n.max(0) {
            let along = self.rng_f64();
            let off = 1 + self.rng_intn(pad);
            let side = self.rng_intn(4);
            let (x, y) = match side {
                0 => (r.x0 + (along * r.w() as f64) as i32, r.y0 - off),       // above
                1 => (r.x0 + (along * r.w() as f64) as i32, r.y1 + off),       // below
                2 => (r.x0 - off, r.y0 + (along * r.h() as f64) as i32),       // left
                _ => (r.x1 + off, r.y0 + (along * r.h() as f64) as i32),       // right
            };
            if x < 0 || y < 0 || x >= self.obs.w || y >= self.obs.h || r.contains_point(x, y) {
                continue;
            }
            total += 1;
            if similar(self.at(x, y), c, tol) {
                hits += 1;
            }
        }
        out.outside = hits as f64 / (total.max(1) as f64);
        out
    }

    /// Locate the exact edges of a uniform rectangle near a coarse estimate
    /// by binary-searching each edge with short line probes. Each edge is
    /// searched within ±`span` in whichever direction the color ends.
    pub fn refine_rect(&self, r: Rect, c: Rgb, tol: i32, span: i32) -> Rect {
        let mut r = r.clamp(self.obs.w, self.obs.h);
        if r.w() < 8 || r.h() < 8 {
            return r;
        }
        // Vertical probes use the middle 60% of the height (and vice versa) so
        // corners and small interior details do not disturb the edge search.
        let (vy0, vy1) = (r.y0 + r.h() / 5, r.y1 - r.h() / 5);
        let v_inside = |x: i32| -> bool {
            let mut hits = 0;
            for i in 0..8 {
                if similar(self.at(x, vy0 + (2 * i + 1) * (vy1 - vy0) / 16), c, tol) {
                    hits += 1;
                }
            }
            hits >= 6
        };
        if let Some(x) = boundary(0.max(r.x0 - span), (self.obs.w - 1).min(r.x0 + span), &v_inside) {
            if v_inside(x) {
                r.x0 = x;
            } else {
                r.x0 = x + 1;
            }
        }
        if let Some(x) =
            boundary(0.max(r.x1 - 1 - span), (self.obs.w - 1).min(r.x1 - 1 + span), &v_inside)
        {
            if v_inside(x) {
                r.x1 = x + 1;
            } else {
                r.x1 = x;
            }
        }
        let (hx0, hx1) = (r.x0 + r.w() / 5, r.x1 - r.w() / 5);
        let h_inside = |y: i32| -> bool {
            let mut hits = 0;
            for i in 0..8 {
                if similar(self.at(hx0 + (2 * i + 1) * (hx1 - hx0) / 16, y), c, tol) {
                    hits += 1;
                }
            }
            hits >= 6
        };
        if let Some(y) = boundary(0.max(r.y0 - span), (self.obs.h - 1).min(r.y0 + span), &h_inside) {
            if h_inside(y) {
                r.y0 = y;
            } else {
                r.y0 = y + 1;
            }
        }
        if let Some(y) =
            boundary(0.max(r.y1 - 1 - span), (self.obs.h - 1).min(r.y1 - 1 + span), &h_inside)
        {
            if h_inside(y) {
                r.y1 = y + 1;
            } else {
                r.y1 = y;
            }
        }
        if r.w() < 8 || r.h() < 8 {
            return Rect::default();
        }
        r
    }

    /// Sample `n` jittered pixels of a rectangle and return the dominant
    /// color.
    pub fn rect_estimate(&self, r: Rect, n: i32, tol: i32) -> ColorShare {
        let r = r.clamp(self.obs.w, self.obs.h);
        if r.area() == 0 || n <= 0 {
            return ColorShare::default();
        }
        let mut samples = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let x = r.x0 + self.rng_intn(r.w());
            let y = r.y0 + self.rng_intn(r.h());
            samples.push(self.at(x, y));
        }
        dominant_of(&samples, tol)
    }

    /// Sample `n` jittered pixels of `r` and count the ones that differ from
    /// `reference` by more than `tol`. The hits are summarized by a trimmed
    /// bounding box (outliers dropped) and a density factor: a solid rectangle
    /// occupying a fraction of the sampled area concentrates its hits there.
    pub fn region_estimate(&self, r: Rect, n: i32, reference: Rgb, tol: i32) -> RegionEstimate {
        let r = r.clamp(self.obs.w, self.obs.h);
        let mut out = RegionEstimate { n, ..Default::default() };
        if r.area() == 0 || n <= 0 {
            return out;
        }
        let mut xs = Vec::with_capacity(n as usize);
        let mut ys = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let x = r.x0 + self.rng_intn(r.w());
            let y = r.y0 + self.rng_intn(r.h());
            if dist(self.at(x, y), reference) > tol {
                out.hits += 1;
                xs.push(x);
                ys.push(y);
            }
        }
        out.fraction = out.hits as f64 / n as f64;
        if out.hits == 0 {
            return out;
        }
        let (bounds, density) = trimmed_bounds(&xs, &ys, r.area());
        out.bounds = bounds;
        out.density = density;
        out
    }

    /// Score how rectangular a foreground region is: the share of foreground
    /// pixels strictly inside, on the border lines, and just outside.
    pub fn confirm_rectangle(&self, r: Rect, reference: Rgb, tol: i32, n: i32) -> RectConfirm {
        let mut out = RectConfirm::default();
        let inner = r.clamp(self.obs.w, self.obs.h);
        if inner.area() == 0 {
            return out;
        }
        // Inside (shrunk by 20%): expect foreground.
        let ix0 = inner.x0 + inner.w() / 5;
        let iy0 = inner.y0 + inner.h() / 5;
        let ix1 = inner.x1 - inner.w() / 5;
        let iy1 = inner.y1 - inner.h() / 5;
        if ix1 > ix0 && iy1 > iy0 {
            out.inside =
                self.foreground_share(Rect::new(ix0, iy0, ix1, iy1), n, reference, tol);
        }
        // Border: points along the four edges, 1px inset.
        let mut hits = 0;
        let mut total = 0;
        let per_edge = 2.max(n / 4);
        for i in 0..per_edge {
            let t = (i as f64 + 0.5) / per_edge as f64;
            let x = inner.x0 + (t * inner.w() as f64) as i32;
            let y = inner.y0 + (t * inner.h() as f64) as i32;
            for (px, py) in
                [(x, inner.y0 + 1), (x, inner.y1 - 2), (inner.x0 + 1, y), (inner.x1 - 2, y)]
            {
                total += 1;
                if dist(self.at(px, py), reference) > tol {
                    hits += 1;
                }
            }
        }
        out.border = hits as f64 / total as f64;
        // Outside ring: expect background.
        let ring = inner.pad(4.max(10.min(inner.h() / 4))).clamp(self.obs.w, self.obs.h);
        let mut hits = 0;
        let mut total = 0;
        for _ in 0..n.max(0) * 2 {
            if total >= n {
                break;
            }
            let x = ring.x0 + self.rng_intn(ring.w().max(1));
            let y = ring.y0 + self.rng_intn(ring.h().max(1));
            if inner.contains_point(x, y) {
                continue;
            }
            total += 1;
            if dist(self.at(x, y), reference) > tol {
                hits += 1;
            }
        }
        out.outside = hits as f64 / (total.max(1) as f64);
        out
    }

    fn foreground_share(&self, r: Rect, n: i32, reference: Rgb, tol: i32) -> f64 {
        let r = r.clamp(self.obs.w, self.obs.h);
        if r.area() == 0 || n <= 0 {
            return 0.0;
        }
        let mut hits = 0;
        for _ in 0..n {
            let x = r.x0 + self.rng_intn(r.w());
            let y = r.y0 + self.rng_intn(r.h());
            if dist(self.at(x, y), reference) > tol {
                hits += 1;
            }
        }
        hits as f64 / n as f64
    }

    /// Find rows of text-like content in a region by sampling a row profile
    /// every few pixels: rows in which a small share of the samples differ
    /// from the region's background, grouped into bands of a few pixels.
    /// Returns the background color and the lines found.
    pub fn text_lines(&self, r: Rect, step: i32) -> (Rgb, Vec<TextLine>) {
        let r = r.clamp(self.obs.w, self.obs.h);
        if r.area() == 0 {
            return (Rgb::default(), Vec::new());
        }
        let bg = self.rect_estimate(r, 32, 24).color;
        let step = if step < 1 { 3 } else { step };
        const N: i32 = 24;
        let mut rows: Vec<(i32, f64)> = Vec::new();
        let mut y = r.y0 + 2;
        while y < r.y1 - 2 {
            let mut hits = 0;
            for i in 0..N {
                let x = r.x0 + (2 * i + 1) * r.w() / (2 * N);
                if dist(self.at(x, y), bg) > 48 {
                    hits += 1;
                }
            }
            rows.push((y, hits as f64 / N as f64));
            y += step;
        }
        let mut lines: Vec<TextLine> = Vec::new();
        let mut start = -1i32;
        let mut last = -1i32;
        let mut ink_sum = 0.0f64;
        let mut ink_n = 0i32;
        fn flush(
            lines: &mut Vec<TextLine>,
            start: &mut i32,
            last: i32,
            ink_sum: f64,
            ink_n: i32,
            r: Rect,
            step: i32,
        ) {
            if *start < 0 {
                return;
            }
            let h = last - *start + step;
            if (5..=45).contains(&h) {
                lines.push(TextLine {
                    rect: Rect::new(r.x0 + 4, *start, r.x1 - 4, last + 1),
                    ink: ink_sum / (ink_n.max(1) as f64),
                });
            }
            *start = -1;
        }
        for i in 0..rows.len() {
            let (ry, ink) = rows[i];
            if ink >= 0.06 {
                if start < 0 {
                    start = ry;
                    ink_sum = 0.0;
                    ink_n = 0;
                }
                last = ry;
                ink_sum += ink;
                ink_n += 1;
            } else if start >= 0 {
                if i + 1 < rows.len() && rows[i + 1].1 >= 0.06 {
                    continue; // a single gap row does not end a line
                }
                flush(&mut lines, &mut start, last, ink_sum, ink_n, r, step);
            }
        }
        flush(&mut lines, &mut start, last, ink_sum, ink_n, r, step);
        (bg, lines)
    }

    /// Narrow a coarse foreground region to where the foreground actually
    /// ends on each side (binary search with row/column probes against the
    /// background color).
    pub fn refine_foreground(&self, r: Rect, bg: Rgb, span: i32) -> Rect {
        let mut r = r.clamp(self.obs.w, self.obs.h);
        if r.w() < 16 || r.h() < 16 {
            return r;
        }
        let (rx0, rw) = (r.x0, r.w());
        let fg_row = |y: i32| -> bool {
            let mut hits = 0;
            let mut n = 0;
            for i in 0..12 {
                let x = rx0 + (2 * i + 1) * rw / 24;
                n += 1;
                if dist(self.at(x, y), bg) > 40 {
                    hits += 1;
                }
            }
            hits * 2 >= n
        };
        if let Some(v) = boundary(0.max(r.y0 - span), (self.obs.h - 1).min(r.y0 + span), &fg_row) {
            if fg_row(v) {
                r.y0 = v;
            } else {
                r.y0 = v + 1;
            }
        }
        if let Some(v) =
            boundary(0.max(r.y1 - 1 - span), (self.obs.h - 1).min(r.y1 - 1 + span), &fg_row)
        {
            if !fg_row(v) {
                r.y1 = v;
            } else {
                r.y1 = v + 1;
            }
        }
        let (ry0, rh) = (r.y0, r.h());
        let fg_col = |x: i32| -> bool {
            let mut hits = 0;
            let mut n = 0;
            for i in 0..12 {
                let y = ry0 + (2 * i + 1) * rh / 24;
                n += 1;
                if dist(self.at(x, y), bg) > 40 {
                    hits += 1;
                }
            }
            hits * 2 >= n
        };
        if let Some(v) = boundary(0.max(r.x0 - span), (self.obs.w - 1).min(r.x0 + span), &fg_col) {
            if fg_col(v) {
                r.x0 = v;
            } else {
                r.x0 = v + 1;
            }
        }
        if let Some(v) =
            boundary(0.max(r.x1 - 1 - span), (self.obs.w - 1).min(r.x1 - 1 + span), &fg_col)
        {
            if !fg_col(v) {
                r.x1 = v;
            } else {
                r.x1 = v + 1;
            }
        }
        if r.w() < 16 || r.h() < 16 {
            return Rect::default();
        }
        r
    }
}

/// Find the transition of `inside` between `lo` and `hi` (which must differ
/// in `inside`()); returns the coordinate of the transition.
fn boundary(lo: i32, hi: i32, inside: &dyn Fn(i32) -> bool) -> Option<i32> {
    let (mut lo, mut hi) = if hi < lo { (hi, lo) } else { (lo, hi) };
    let a = inside(lo);
    if a == inside(hi) {
        return None;
    }
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if inside(mid) == a {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some(hi)
}

/// A dominant color and the share of samples near it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ColorShare {
    pub color: Rgb,
    pub share: f64,
    pub n: i32,
}

/// Cluster samples by tolerance and return the most common color.
pub fn dominant_of(samples: &[Rgb], tol: i32) -> ColorShare {
    let Some(&first) = samples.first() else {
        return ColorShare::default();
    };
    let mut best = first;
    let mut best_n = 0usize;
    for &c in samples {
        let mut n = 0usize;
        for &o in samples {
            if similar(c, o, tol) {
                n += 1;
            }
        }
        if n > best_n {
            best = c;
            best_n = n;
        }
    }
    ColorShare {
        color: best,
        share: best_n as f64 / samples.len() as f64,
        n: samples.len() as i32,
    }
}

/// The bounding box of hits with up to 10% outliers dropped per side and the
/// hit density inside it.
pub fn trimmed_bounds(xs: &[i32], ys: &[i32], area: i32) -> (Rect, f64) {
    if xs.is_empty() || xs.len() != ys.len() {
        return (Rect::default(), 0.0);
    }
    let mut sx = xs.to_vec();
    let mut sy = ys.to_vec();
    sx.sort_unstable();
    sy.sort_unstable();
    // Drop a few outliers per side, but never more than a handful of samples
    // (a dense regular grid must not lose whole rows/columns).
    let mut trim = 0usize;
    if sx.len() >= 50 {
        trim = 3.min(sx.len() / 50);
    }
    let n = sx.len();
    if n < trim * 2 + 2 {
        trim = 0;
    }
    let b = Rect::new(
        sx[trim],
        sy[trim],
        sx[n - 1 - trim] + 1,
        sy[n - 1 - trim] + 1,
    );
    let mut inside = 0usize;
    for i in 0..xs.len() {
        if b.contains_point(xs[i], ys[i]) {
            inside += 1;
        }
    }
    let expected =
        xs.len() as f64 * b.area().max(1) as f64 / area.max(1) as f64;
    (b, inside as f64 / expected.max(1e-9))
}

/// The result of sampling a region for foreground pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RegionEstimate {
    pub n: i32,
    pub hits: i32,
    /// Hits / N.
    pub fraction: f64,
    /// Trimmed bounding box of the hits.
    pub bounds: Rect,
    /// Hit concentration inside Bounds relative to uniform (1 = uniform).
    pub density: f64,
}

/// How rectangular a foreground region is: the share of foreground pixels
/// strictly inside, on the border lines, and just outside.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectConfirm {
    pub inside: f64,
    pub border: f64,
    pub outside: f64,
}

/// A sequential probability ratio test over Bernoulli samples. It decides
/// how much confirmation a hypothesis needs: sampling stops as soon as the
/// log-likelihood ratio favors H1 (hit rate P1) or H0 (hit rate P0) by the
/// configured odds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeqTest {
    pub p0: f64,
    pub p1: f64,
    /// LLR needed to confirm.
    pub upper: f64,
    /// LLR needed to refute (negative).
    pub lower: f64,
    pub llr: f64,
    pub n: i32,
    pub hits: i32,
}

impl SeqTest {
    /// Create a test with symmetric thresholds at the given log-odds.
    pub fn new(p0: f64, p1: f64, log_odds: f64) -> SeqTest {
        SeqTest {
            p0: clamp(p0, 0.001, 0.99),
            p1: clamp(p1, 0.001, 0.999),
            upper: log_odds,
            lower: -log_odds,
            llr: 0.0,
            n: 0,
            hits: 0,
        }
    }

    /// Record a sample.
    pub fn add(&mut self, hit: bool) {
        self.n += 1;
        if hit {
            self.hits += 1;
            self.llr += (self.p1 / self.p0).ln();
            return;
        }
        self.llr += ((1.0 - self.p1) / (1.0 - self.p0)).ln();
    }

    /// Record `n` samples of which `h` hit.
    pub fn add_batch(&mut self, h: i32, n: i32) {
        for i in 0..n {
            self.add(i < h);
        }
    }

    /// "confirmed", "refuted" or "continue".
    pub fn status(&self) -> &'static str {
        if self.llr >= self.upper {
            "confirmed"
        } else if self.llr <= self.lower {
            "refuted"
        } else {
            "continue"
        }
    }

    /// Map the LLR to a probability with a neutral prior.
    pub fn confidence(&self) -> f64 {
        sigmoid(self.llr)
    }

    /// The UI form of the test.
    pub fn view(&self) -> TestView {
        TestView {
            status: self.status().to_string(),
            n: self.n,
            hits: self.hits,
            llr: round_to(self.llr, 2),
            p: round_to(self.confidence(), 3),
        }
    }
}

/// The UI form of a sequential test.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TestView {
    pub status: String,
    pub n: i32,
    pub hits: i32,
    pub llr: f64,
    pub p: f64,
}

/// A row of text-like content inside a region.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextLine {
    pub rect: Rect,
    /// Share of samples that differ from the background.
    pub ink: f64,
}

/// How evenly lines are spaced (0 = perfectly regular; 1 when fewer than
/// three lines).
pub fn line_regularity(lines: &[TextLine]) -> f64 {
    if lines.len() < 3 {
        return 1.0;
    }
    let mut pitches = Vec::with_capacity(lines.len() - 1);
    for i in 1..lines.len() {
        pitches.push((lines[i].rect.y0 - lines[i - 1].rect.y0) as f64);
    }
    let mean = pitches.iter().sum::<f64>() / pitches.len() as f64;
    if mean <= 0.0 {
        return 1.0;
    }
    let variance = pitches.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / pitches.len() as f64;
    variance.sqrt() / mean
}

/// Round to `digits` decimal places the way Go's `round` helper does
/// (`int64(v*p+0.5)/p`; truncation toward zero for negative values).
pub(crate) fn round_to(v: f64, digits: i32) -> f64 {
    let mut p = 1.0f64;
    for _ in 0..digits.max(0) {
        p *= 10.0;
    }
    ((v * p + 0.5) as i64) as f64 / p
}

#[cfg(test)]
mod tests {
    use super::*;
    use th_core::Frame;

    fn from_frame(f: Frame) -> Arc<Observation> {
        Observation::new_shared(0, Some(Arc::new(f)), None)
    }

    fn blank_obs(w: i32, h: i32, color: [u8; 4]) -> Arc<Observation> {
        from_frame(Frame::filled(w as u32, h as u32, color))
    }

    #[test]
    fn at_reads_and_counts() {
        let mut f = Frame::filled(4, 2, [10, 20, 30, 255]);
        f.set(1, 1, [100, 110, 120, 255]);
        let obs = from_frame(f);
        let px = Pixels::new(obs, "test");
        assert_eq!(px.size(), (4, 2));
        assert_eq!(px.at(1, 1), Rgb::new(100, 110, 120));
        assert_eq!(px.at(-1, 0), Rgb::default(), "outside the frame is black");
        assert_eq!(px.at(4, 0), Rgb::default());
        // Reads outside the frame are not counted.
        assert_eq!(px.reads(), 1);
    }

    #[test]
    fn hide_areas_read_as_hide_rgb() {
        let obs = blank_obs(10, 10, [0, 0, 0, 255]);
        let mut px = Pixels::new(obs, "test");
        px.hide = vec![Rect::new(2, 2, 5, 5)];
        px.hide_rgb = Rgb::new(200, 200, 200);
        assert_eq!(px.at(3, 3), Rgb::new(200, 200, 200));
        assert_eq!(px.at(5, 5), Rgb::new(0, 0, 0));
        assert_eq!(px.reads(), 2);
    }

    #[test]
    fn row_and_grid_shares() {
        let mut f = Frame::filled(80, 40, [0, 0, 0, 255]);
        for x in 0..80 {
            for y in 0..20 {
                f.set(x, y, [255, 255, 255, 255]);
            }
        }
        let obs = from_frame(f);
        let px = Pixels::new(obs, "test");
        let white = Rgb::new(255, 255, 255);
        let black = Rgb::default();
        assert_eq!(px.row_share(5, 16, white, 10), 1.0);
        assert_eq!(px.row_share(30, 16, white, 10), 0.0);
        assert_eq!(px.row_share(30, 16, black, 10), 1.0);
        let est = px.row_estimate(5, 16, 10);
        assert_eq!(est.color, white);
        assert_eq!(est.share, 1.0);
        let est = px.line_estimate(10, 16, 10);
        // Half the column is white, half black: the first sample (top) wins the tie.
        assert_eq!(est.color, white);
        assert!((est.share - 0.5).abs() < 1e-9);
        assert_eq!(px.grid_share(Rect::new(0, 0, 80, 20), white, 10), 1.0);
        assert_eq!(px.grid_share(Rect::new(0, 20, 80, 40), white, 10), 0.0);
        // Degenerate rects are empty estimates, not errors.
        assert_eq!(px.grid_share(Rect::default(), white, 10), 0.0);
        assert_eq!(px.similar_share(Rect::default(), 10, white, 10), 0.0);
        assert_eq!(px.rect_estimate(Rect::default(), 10, 10), ColorShare::default());
        // Rows/cols are clamped into the frame.
        assert_eq!(px.row_share(5, 0, white, 10), 1.0);
    }

    #[test]
    fn uniform_rect_of_a_solid_rectangle() {
        let mut f = Frame::filled(200, 200, [0, 0, 0, 255]);
        for y in 50..150 {
            for x in 50..150 {
                f.set(x, y, [200, 100, 50, 255]);
            }
        }
        let obs = from_frame(f);
        let px = Pixels::new(obs, "test");
        let c = Rgb::new(200, 100, 50);
        let rc = px.uniform_rect(Rect::new(50, 50, 150, 150), c, 20, 32);
        assert!(rc.inside > 0.95, "inside = {}", rc.inside);
        assert!(rc.border > 0.9, "border = {}", rc.border);
        assert!(rc.outside < 0.1, "outside = {}", rc.outside);
    }

    #[test]
    fn refine_rect_finds_exact_edges() {
        let mut f = Frame::filled(200, 200, [0, 0, 0, 255]);
        for y in 50..150 {
            for x in 60..140 {
                f.set(x, y, [255, 255, 255, 255]);
            }
        }
        let obs = from_frame(f);
        let px = Pixels::new(obs, "test");
        let r = px.refine_rect(Rect::new(54, 44, 146, 156), Rgb::new(255, 255, 255), 20, 12);
        assert_eq!(r, Rect::new(60, 50, 140, 150));
        // Too small to refine: returned as given.
        let small = Rect::new(0, 0, 4, 4);
        assert_eq!(px.refine_rect(small, Rgb::new(255, 255, 255), 20, 12), small);
    }

    #[test]
    fn region_estimate_finds_a_solid_block() {
        let mut f = Frame::filled(200, 200, [0, 0, 0, 255]);
        for y in 50..150 {
            for x in 50..150 {
                f.set(x, y, [255, 255, 255, 255]);
            }
        }
        let obs = from_frame(f);
        let px = Pixels::new(obs, "test");
        let re = px.region_estimate(Rect::new(0, 0, 200, 200), 400, Rgb::default(), 30);
        assert_eq!(re.n, 400);
        // A quarter of the area is foreground: ~100 hits out of 400 samples.
        assert!(re.hits > 50, "hits = {}", re.hits);
        let want = re.hits as f64 / 400.0;
        assert!((re.fraction - want).abs() < 1e-9);
        assert!(re.bounds.area() > 0);
        assert!(re.density > 1.0, "density = {}", re.density);
        // A region with no foreground returns no hits and no bounds.
        let re = px.region_estimate(Rect::new(0, 0, 200, 200), 100, Rgb::default(), 30);
        let _ = re;
        let re = px.region_estimate(Rect::new(0, 0, 50, 50), 50, Rgb::default(), 30);
        assert_eq!(re.hits, 0);
        assert_eq!(re.bounds, Rect::default());
    }

    #[test]
    fn confirm_rectangle_scores_inside_border_outside() {
        let mut f = Frame::filled(200, 200, [0, 0, 0, 255]);
        for y in 50..150 {
            for x in 50..150 {
                f.set(x, y, [255, 255, 255, 255]);
            }
        }
        let obs = from_frame(f);
        let px = Pixels::new(obs, "test");
        let rc = px.confirm_rectangle(Rect::new(50, 50, 150, 150), Rgb::default(), 30, 32);
        assert!(rc.inside > 0.95, "inside = {}", rc.inside);
        assert!(rc.border > 0.9, "border = {}", rc.border);
        assert!(rc.outside < 0.1, "outside = {}", rc.outside);
    }

    #[test]
    fn seq_test_decides_confirmed_and_refuted() {
        let mut t = SeqTest::new(0.05, 0.6, 2.5);
        assert_eq!(t.status(), "continue");
        for _ in 0..20 {
            t.add(true);
        }
        assert_eq!(t.status(), "confirmed");
        assert!(t.confidence() > 0.9);
        let v = t.view();
        assert_eq!(v.status, "confirmed");
        assert_eq!(v.n, 20);
        assert_eq!(v.hits, 20);
        assert_eq!(v.llr, round_to(t.llr, 2));

        let mut t = SeqTest::new(0.05, 0.6, 2.5);
        t.add_batch(0, 20);
        assert_eq!(t.status(), "refuted");
        assert!(t.confidence() < 0.1);

        // Clamping of the rates.
        let t = SeqTest::new(0.0, 2.0, 1.0);
        assert_eq!(t.p0, 0.001);
        assert_eq!(t.p1, 0.999);
        assert_eq!(t.lower, -1.0);
    }

    #[test]
    fn text_lines_find_ink_bands() {
        // Three 12px bands of text-like ink with an 18px gap.
        let mut f = Frame::filled(200, 120, [255, 255, 255, 255]);
        for band in [10, 40, 70] {
            for y in band..band + 12 {
                for x in (20..180).step_by(4) {
                    f.set(x, y, [0, 0, 0, 255]);
                }
            }
        }
        let obs = from_frame(f);
        let px = Pixels::new(obs, "test");
        let (bg, lines) = px.text_lines(Rect::new(0, 0, 200, 120), 3);
        assert_eq!(bg, Rgb::new(255, 255, 255));
        assert_eq!(lines.len(), 3, "lines = {lines:?}");
        for l in &lines {
            assert!(l.ink > 0.06);
            assert_eq!(l.rect.x0, 4);
            assert_eq!(l.rect.x1, 196);
        }
        let reg = line_regularity(&lines);
        assert!(reg < 0.05, "regular spacing expected, got {reg}");
        assert_eq!(line_regularity(&lines[..2]), 1.0);
        // Empty region → nothing.
        let (_, none) = px.text_lines(Rect::default(), 3);
        assert!(none.is_empty());
    }

    #[test]
    fn refine_foreground_stops_at_the_block_edge() {
        let mut f = Frame::filled(200, 200, [0, 0, 0, 255]);
        for y in 40..160 {
            for x in 60..140 {
                f.set(x, y, [255, 255, 255, 255]);
            }
        }
        let obs = from_frame(f);
        let px = Pixels::new(obs, "test");
        let r = px.refine_foreground(Rect::new(30, 20, 170, 180), Rgb::default(), 40);
        assert_eq!(r, Rect::new(60, 40, 140, 160));
    }

    #[test]
    fn trimmed_bounds_drops_outliers() {
        let xs: Vec<i32> = (0..100).map(|i| i % 10).collect();
        let ys: Vec<i32> = (0..100).map(|i| i / 10).collect();
        let (b, density) = trimmed_bounds(&xs, &ys, 100);
        assert_eq!(b, Rect::new(0, 0, 10, 10));
        assert!((density - 1.0).abs() < 1e-9);
        let (b, _) = trimmed_bounds(&[], &[], 100);
        assert_eq!(b, Rect::default());

        // A single far outlier is dropped when there are enough samples.
        let mut xs: Vec<i32> = (0..60).map(|i| i % 6).collect();
        let mut ys: Vec<i32> = (0..60).map(|i| i / 6).collect();
        xs.push(500);
        ys.push(500);
        let (b, _) = trimmed_bounds(&xs, &ys, 100);
        assert!(b.x1 <= 6 && b.y1 <= 10, "outlier kept: {b:?}");
    }

    #[test]
    fn dominant_of_picks_the_most_common_cluster() {
        let a = Rgb::new(10, 10, 10);
        let b = Rgb::new(200, 200, 200);
        let samples = vec![a, b, a, a, b, b, b];
        let d = dominant_of(&samples, 10);
        assert_eq!(d.color, b);
        assert_eq!(d.n, 7);
        assert!((d.share - 4.0 / 7.0).abs() < 1e-9);
        assert_eq!(dominant_of(&[], 10), ColorShare::default());
    }
}

/// Go: `layers_x11_integration_test.go` — `TestRealX11StackingIfDisplay`
/// (the layer model's test block in `layers.rs` is owned by another porter).
#[cfg(test)]
mod x11_stacking_integration_tests {
    use super::*;
    use crate::test_support::look_path;

    use std::process::Command;
    use std::time::Duration;

    /// Whether two rectangles share an area or a positive length of edge
    /// (4-connectivity) — the rule of `layers.rs`'s `rects_touch`.
    fn rects_touch(a: &Rect, b: &Rect) -> bool {
        if a.intersection(b).area() > 0 {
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

    /// Groups disjoint visible rectangles into connected fragments (their
    /// count) the way the layer model's `fragments_of_visible` does.
    fn fragment_count(rects: &[Rect]) -> usize {
        if rects.is_empty() {
            return 0;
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
        let mut roots: Vec<usize> = Vec::new();
        for i in 0..rects.len() {
            let r = find(&mut parent, i);
            if !roots.contains(&r) {
                roots.push(r);
            }
        }
        roots.len()
    }

    fn layer_summary(m: &LayerModel) -> String {
        m.layers
            .iter()
            .map(|l| {
                format!(
                    "{} kind={} z={} rank={} rect={:?} title={:?} class={:?}",
                    l.id, l.kind, l.z, l.stack_rank, l.rect, l.title, l.class
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn snapshot_obs(snap: &str) -> Arc<Observation> {
        let mut o = Observation::new(0, None, None);
        o.w = 1920;
        o.h = 1080;
        let obs = Arc::new(o);
        obs.set_windows(snap.to_string());
        obs
    }

    /// Runs against a real X server when `LAYER_X11_DISPLAY` is set (the
    /// container verification harness starts Xvfb, xfwm4 and two galculator
    /// windows). It positions the two windows so one crosses the other from
    /// top to bottom, then checks the real X11 stacking and the split
    /// visibility computed by the layer model. Skipped (returned) without the
    /// display or `wmctrl`.
    #[test]
    fn real_x11_stacking_if_display() {
        let display = std::env::var("LAYER_X11_DISPLAY")
            .unwrap_or_default()
            .trim()
            .to_string();
        if display.is_empty() {
            eprintln!("LAYER_X11_DISPLAY not set; skipping real X11 integration test");
            return;
        }
        if !look_path("wmctrl") {
            eprintln!("wmctrl not installed; skipping real X11 integration test");
            return;
        }
        let snap = x11_snapshot(&display).expect("X11 snapshot");
        let obs = snapshot_obs(&snap);
        let apps: Vec<X11Window> = x11_windows_of(&obs)
            .into_iter()
            .filter(|w| w.app() && !w.minimized && w.class.to_lowercase().contains("galculator"))
            .collect();
        if apps.len() < 2 {
            eprintln!("need two galculator windows, found {}", apps.len());
            return;
        }
        // Position the first window wide and the second narrow, crossing its
        // full height in the middle. wmctrl uses the client's outer geometry.
        let run = |args: &[String]| {
            let Ok(out) = Command::new("wmctrl")
                .args(args)
                .env("DISPLAY", &display)
                .output()
            else {
                return;
            };
            if !out.status.success() {
                let both = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                eprintln!("wmctrl {args:?}: {} ({})", out.status, both.trim());
            }
        };
        let id = |w: &X11Window| format!("0x{:08x}", w.id);
        run(&[
            "-i".to_string(),
            "-r".to_string(),
            id(&apps[0]),
            "-e".to_string(),
            "0,480,300,820,400".to_string(),
        ]);
        run(&[
            "-i".to_string(),
            "-r".to_string(),
            id(&apps[1]),
            "-e".to_string(),
            "0,650,240,200,520".to_string(),
        ]);
        std::thread::sleep(Duration::from_millis(500));

        let snap = x11_snapshot(&display).expect("X11 snapshot");
        let obs = snapshot_obs(&snap);
        let m = obs.layers();
        let wins: Vec<&Layer> = m
            .layers_of_kind(LAYER_WINDOW)
            .into_iter()
            .filter(|l| l.class.to_lowercase().contains("galculator"))
            .collect();
        if wins.len() < 2 {
            panic!("expected 2 galculator layers, got {}", layer_summary(&m));
        }
        // Stack ranks must be distinct and ordered consistently with Z.
        let (mut lower, mut upper) = (wins[0], wins[1]);
        if lower.stack_rank == 0 || upper.stack_rank == 0 {
            panic!("no stack ranks in snapshot: {wins:?}");
        }
        if lower.stack_rank > upper.stack_rank {
            std::mem::swap(&mut lower, &mut upper);
        }
        if lower.z >= upper.z {
            panic!(
                "stack order wrong: lower {} z={} rank={}, upper {} z={} rank={}",
                lower.id, lower.z, lower.stack_rank, upper.id, upper.z, upper.stack_rank
            );
        }
        for l in &m.layers {
            eprintln!(
                "layer {} kind={} z={} rank={} rect={:?} title={:?} class={:?} type={:?} split={} occ={:.2}",
                l.id, l.kind, l.z, l.stack_rank, l.rect, l.title, l.class, l.type_, l.split, l.occlusion
            );
        }
        // The upper window crosses the lower one from top to bottom: the
        // lower window must be split into two visible wings. Other X11 layers
        // (a helper tooltip of the WM) may cover a little more, so compare
        // conservatively.
        let vis = subtract_rects(lower.rect, &[upper.rect]);
        let want_area: i32 = vis.iter().map(|r| r.area()).sum();
        if lower.visible_area > want_area {
            panic!(
                "visible area {} exceeds geometry-only upper bound {}",
                lower.visible_area, want_area
            );
        }
        if lower.occlusion <= 0.05 {
            panic!(
                "windows do not overlap as expected: lower={:?} upper={:?} occlusion={:.3}",
                lower.rect, upper.rect, lower.occlusion
            );
        }
        let upper_cuts_through = upper.rect.y0 <= lower.rect.y0 + 12
            && upper.rect.y1 >= lower.rect.y1 - 12
            && upper.rect.x0 > lower.rect.x0
            && upper.rect.x1 < lower.rect.x1;
        if upper_cuts_through {
            if !lower.split || lower.visible_fragments.len() != 2 {
                panic!(
                    "lower window should be split into two fragments: {:?}",
                    lower.visible_fragments
                );
            }
        } else if fragment_count(&vis) >= 2 && !lower.split {
            panic!(
                "lower window should be split: fragments={:?}",
                lower.visible_fragments
            );
        }
        eprintln!(
            "real X11: lower={:?} (rank {}, occlusion {:.2}, split={} fragments={:?}) upper={:?} (rank {})",
            lower.rect,
            lower.stack_rank,
            lower.occlusion,
            lower.split,
            lower.visible_fragments,
            upper.rect,
            upper.stack_rank
        );
    }
}
