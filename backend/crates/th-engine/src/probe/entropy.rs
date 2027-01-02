//! Port of `backend/internal/execution-engine/concept-space/v1/entropy.go`.
//!
//! The entropy of an area is the Shannon entropy (bits) of the distribution
//! of what its pixels are. Two spellings of it are kept, because they tell
//! different things apart:
//!
//!   - color entropy: over color classes (3 bits per channel). One solid color
//!     → 0; text (ink over a solid ground) → about 1 bit; a photo → 3–6 bits.
//!   - dual entropy: over ink versus ground, the ground being the dominant
//!     color family. This is the one that characterizes a glyph or a line of
//!     text: 0 (nothing but ground) … 1 (half ink).
//!
//! Every visual concept carries the entropy an instance of it approximates
//! (`Concept::entropy`) and the size it approximates (`Concept::geometry`).
//! The entropy is a key into the concept space: an area of a given entropy,
//! in a given context, is closest to the concepts whose entropy is nearest.

use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use th_core::Ctx;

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

/// How far from the remembered desktop a pixel may be (Go's `bgTolerance`).
const BG_TOLERANCE: i32 = 28;

// ---- Entropy of an area --------------------------------------------------------

/// The color entropy (bits) of an area, sampled every `step` pixels (1 = every
/// pixel).
pub fn region_entropy(img: &Observation, r: Rect, step: i32) -> f64 {
    region_entropy_pix(&img.pix, img.w, img.h, r, step)
}

/// First sample >= lo on the stride grid that starts at `start` (the sampled
/// points stay on `start + k*step`, only the out-of-frame ones are skipped).
#[inline]
fn first_on_grid(start: i32, step: i32, lo: i32) -> i32 {
    if start >= lo {
        return start;
    }
    start + ((lo - start + step - 1) / step) * step
}

/// A reusable 512-bucket histogram (a 9-bit colour class: 3 bits per
/// channel) for the entropy scan: no per-tile clearing, no map hashing.
struct EntHist {
    counts: [i32; 512],
    stamp: [u32; 512],
    epoch: u32,
    touched: Vec<u16>,
}

impl EntHist {
    fn new() -> EntHist {
        EntHist { counts: [0; 512], stamp: [0; 512], epoch: 0, touched: Vec::with_capacity(64) }
    }
    #[inline]
    fn next_epoch(&mut self) -> u32 {
        let e = self.epoch.wrapping_add(1);
        if e == 0 {
            self.stamp = [0; 512];
            self.epoch = 1;
            1
        } else {
            self.epoch = e;
            e
        }
    }
}

thread_local! {
    static ENT_HIST: std::cell::RefCell<EntHist> = std::cell::RefCell::new(EntHist::new());
    static DOM_HIST: std::cell::RefCell<DomHist> = std::cell::RefCell::new(DomHist::new());
}

/// `region_entropy` over a raw RGB buffer.
pub(crate) fn region_entropy_pix(pix: &[Rgb], w: i32, h: i32, r: Rect, step: i32) -> f64 {
    if r.is_empty() {
        return 0.0;
    }
    let step = if step < 1 { 1 } else { step };
    let x0 = first_on_grid(r.x0, step, 0);
    let x1 = r.x1.min(w);
    let y0 = first_on_grid(r.y0, step, 0);
    let y1 = r.y1.min(h);
    if x0 >= x1 || y0 >= y1 {
        return 0.0;
    }
    ENT_HIST.with(|cell| {
        let mut hist = cell.borrow_mut();
        let epoch = hist.next_epoch();
        let mut n = 0i32;
        let mut y = y0;
        while y < y1 {
            let row = (y * w) as usize;
            let mut x = x0;
            while x < x1 {
                let c = pix[row + x as usize];
                let k = ((c.r >> 5) as usize) << 6
                    | ((c.g >> 5) as usize) << 3
                    | ((c.b >> 5) as usize);
                if hist.stamp[k] == epoch {
                    hist.counts[k] += 1;
                } else {
                    hist.stamp[k] = epoch;
                    hist.counts[k] = 1;
                    hist.touched.push(k as u16);
                }
                n += 1;
                x += step;
            }
            y += step;
        }
        if n == 0 {
            hist.touched.clear();
            return 0.0;
        }
        // Summed in ascending bucket order, as `shannon` over the dense
        // histogram does, so the floating-point result is bit-identical.
        hist.touched.sort_unstable();
        let nf = n as f64;
        let mut out = 0.0;
        for &k in &hist.touched {
            let p = hist.counts[k as usize] as f64 / nf;
            out -= p * p.log2();
        }
        hist.touched.clear();
        round(out, 3.0)
    })
}

/// The entropy (bits) of ink against ground in an area: the ground is the
/// dominant color family (within `tol`), everything else is ink. It also
/// returns the ink share.
pub fn dual_entropy(img: &Observation, r: Rect, step: i32, tol: i32) -> (f64, f64) {
    dual_entropy_pix(&img.pix, img.w, img.h, r, step, tol)
}

/// `dual_entropy` over a raw RGB buffer.
pub(crate) fn dual_entropy_pix(
    pix: &[Rgb],
    w: i32,
    h: i32,
    r: Rect,
    step: i32,
    tol: i32,
) -> (f64, f64) {
    if r.is_empty() {
        return (0.0, 0.0);
    }
    let step = if step < 1 { 1 } else { step };
    let tol = if tol <= 0 { 48 } else { tol };
    let ground = dominant_color_pix(pix, w, h, r, step);
    let x0 = first_on_grid(r.x0, step, 0);
    let x1 = r.x1.min(w);
    let y0 = first_on_grid(r.y0, step, 0);
    let y1 = r.y1.min(h);
    let mut ink_n = 0i32;
    let mut n = 0i32;
    let mut y = y0;
    while y < y1 {
        let row = (y * w) as usize;
        let mut x = x0;
        while x < x1 {
            n += 1;
            if dist(pix[row + x as usize], ground) > tol {
                ink_n += 1;
            }
            x += step;
        }
        y += step;
    }
    if n == 0 {
        return (0.0, 0.0);
    }
    let p = ink_n as f64 / n as f64;
    (binary_entropy(p), p)
}

/// The raw argument list of the entropy validator: the ink share of each cell
/// of a `cols` × `rows` grid over the area (0 … 1), row by row.
pub fn ink_grid(img: &Observation, r: Rect, cols: i32, rows: i32, tol: i32) -> Vec<f64> {
    ink_grid_pix(&img.pix, img.w, img.h, r, cols, rows, tol)
}

/// `ink_grid` over a raw RGB buffer.
pub(crate) fn ink_grid_pix(
    pix: &[Rgb],
    w: i32,
    h: i32,
    r: Rect,
    cols: i32,
    rows: i32,
    tol: i32,
) -> Vec<f64> {
    if r.is_empty() || cols <= 0 || rows <= 0 {
        return Vec::new();
    }
    let tol = if tol <= 0 { 48 } else { tol };
    let _ground = dominant_color_pix(pix, w, h, r, 2);
    let mut out = Vec::with_capacity((cols * rows) as usize);
    for cy in 0..rows {
        for cx in 0..cols {
            let cell = Rect::new(
                r.x0 + cx * r.w() / cols,
                r.y0 + cy * r.h() / rows,
                r.x0 + (cx + 1) * r.w() / cols,
                r.y0 + (cy + 1) * r.h() / rows,
            );
            let (_, ink) = dual_entropy_pix(pix, w, h, cell, 1, tol);
            out.push(round(ink, 3.0));
        }
    }
    out
}

/// How far two ink grids are apart (mean absolute difference per cell, 0 =
/// identical, 1 = opposite).
pub fn grid_distance(a: &[f64], b: &[f64]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 1.0;
    }
    let mut sum = 0.0;
    for i in 0..a.len() {
        sum += (a[i] - b[i]).abs();
    }
    sum / a.len() as f64
}

/// The entropy (bits) of where the ink is: the grid's cell shares read as a
/// distribution over the cells (0 = all ink in one cell, log2(cells) = spread
/// evenly). Unlike the dual entropy, which is about 1 bit for nearly every
/// glyph, this one tells forms apart by their ink layout.
pub fn grid_entropy(grid: &[f64]) -> f64 {
    let mut sum = 0.0;
    for v in grid {
        sum += *v;
    }
    if sum <= 0.0 {
        return 0.0;
    }
    let mut h = 0.0;
    for v in grid {
        let p = *v / sum;
        if p > 0.0 {
            h -= p * p.log2();
        }
    }
    round(h, 3.0)
}

/// The most common color (quantized) of an area.
pub fn dominant_color(img: &Observation, r: Rect, step: i32) -> Rgb {
    dominant_color_pix(&img.pix, img.w, img.h, r, step)
}

/// A reusable histogram of the 15-bit colour classes (5 bits per channel)
/// `dominant_color_pix` counts: a fixed table instead of a SipHash map.
struct DomHist {
    counts: Vec<i32>,
    stamp: Vec<u32>,
    epoch: u32,
}

impl DomHist {
    fn new() -> DomHist {
        DomHist { counts: vec![0; 1 << 15], stamp: vec![0; 1 << 15], epoch: 0 }
    }
    #[inline]
    fn next_epoch(&mut self) -> u32 {
        let e = self.epoch.wrapping_add(1);
        if e == 0 {
            self.stamp.fill(0);
            self.epoch = 1;
            1
        } else {
            self.epoch = e;
            e
        }
    }
}

/// `dominant_color` over a raw RGB buffer.
fn dominant_color_pix(pix: &[Rgb], w: i32, h: i32, r: Rect, step: i32) -> Rgb {
    let step = if step < 1 { 1 } else { step };
    // Key: 5 bits per channel (Go's `key{c.R>>3<<3, c.G>>3<<3, c.B>>3<<3}`).
    let x0 = first_on_grid(r.x0, step, 0);
    let x1 = r.x1.min(w);
    let y0 = first_on_grid(r.y0, step, 0);
    let y1 = r.y1.min(h);
    let mut best = 0u32;
    if x0 < x1 && y0 < y1 {
        DOM_HIST.with(|cell| {
            let mut hist = cell.borrow_mut();
            let epoch = hist.next_epoch();
            let mut n = 0i32;
            let mut y = y0;
            while y < y1 {
                let row = (y * w) as usize;
                let mut x = x0;
                while x < x1 {
                    let c = pix[row + x as usize];
                    let k = ((c.r >> 3) as usize) << 10
                        | ((c.g >> 3) as usize) << 5
                        | (c.b >> 3) as usize;
                    let cnt = if hist.stamp[k] == epoch {
                        hist.counts[k] += 1;
                        hist.counts[k]
                    } else {
                        hist.stamp[k] = epoch;
                        hist.counts[k] = 1;
                        1
                    };
                    if cnt > n {
                        n = cnt;
                        best = k as u32;
                    }
                    x += step;
                }
                y += step;
            }
        });
    }
    Rgb::new(
        (((best >> 10) & 0x1f) as u8) << 3,
        (((best >> 5) & 0x1f) as u8) << 3,
        ((best & 0x1f) as u8) << 3,
    )
}

/// The entropy (bits) of an event with probability `p`.
fn binary_entropy(p: f64) -> f64 {
    if p <= 0.0 || p >= 1.0 {
        return 0.0;
    }
    round(-(p * p.log2() + (1.0 - p) * (1.0 - p).log2()), 3.0)
}

// ---- Glyph entropy ---------------------------------------------------------------

/// The entropy inside one letter's bounding box.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GlyphEntropy {
    pub rune: char,
    pub word: String,
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
    pub w: i32,
    pub h: i32,
    /// Share of the box that is ink.
    pub ink: f64,
    /// Bits, ink against ground.
    pub entropy: f64,
    #[serde(rename = "colorEntropy")]
    pub color: f64,
    /// The entropy validator's raw arguments (ink per cell, 4×3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grid: Vec<f64>,
    /// Distance from the read form's reference grid.
    #[serde(rename = "gridDistance", default, skip_serializing_if = "is_zero_f64")]
    pub dist: f64,
    /// The entropy validator confirmed the reading.
    #[serde(default, skip_serializing_if = "is_false")]
    pub validated: bool,
    /// …or changed it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub corrected: bool,
    /// Font size the box height implies (0 = unknown).
    #[serde(rename = "fontPx")]
    pub font_px: i32,
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Measures every letter of a text line: its box, ink share, dual and color
/// entropy, and the font size the boxes imply. The reading's runes are
/// attached where the words were read.
pub fn glyph_entropies(
    img: &Arc<Observation>,
    line: Rect,
    vocab: Option<&Vocab>,
    known: Option<&[String]>,
) -> Vec<GlyphEntropy> {
    if line.is_empty() {
        return Vec::new();
    }
    let px = pixels_reader(img, "pixel.entropy", false, false);
    let rd = read_line(&px, line, vocab);
    let mut out: Vec<GlyphEntropy> = Vec::new();
    let mut max_h = 0;
    let fields: Vec<String> = rd.text.split_whitespace().map(|s| s.to_string()).collect();
    for (wi, word) in rd.words.iter().enumerate() {
        let mut text = String::new();
        if let Some(k) = known {
            if wi < k.len() {
                text = k[wi].clone();
            }
        }
        if text.is_empty() {
            if let Some(f) = fields.get(wi) {
                text = f.clone();
            }
        }
        let runes: Vec<char> = text.chars().collect();
        for (ii, it) in word.iter().enumerate() {
            let r = it.raw.clamp(img.w, img.h);
            if r.is_empty() {
                continue;
            }
            let (h, ink) = dual_entropy(img, r, 1, 0);
            let mut g = GlyphEntropy {
                x0: r.x0,
                y0: r.y0,
                x1: r.x1,
                y1: r.y1,
                w: r.w(),
                h: r.h(),
                ink: round(ink, 3.0),
                entropy: h,
                color: region_entropy(img, r, 1),
                word: text.clone(),
                grid: it.s.grid.clone(),
                dist: round(it.s.dist, 3.0),
                validated: it.s.validated,
                corrected: it.s.corrected,
                rune: it.s.best,
                font_px: 0,
            };
            if ii < runes.len() {
                g.word = text.clone();
            }
            if g.h > max_h {
                max_h = g.h;
            }
            out.push(g);
        }
    }
    // A font's tallest letters (capitals, digits, ascenders) are about 0.72
    // of its em: the tallest box tells the font size.
    if max_h > 3 {
        let em = (max_h as f64 / 0.72).round() as i32;
        for g in out.iter_mut() {
            g.font_px = em;
        }
    }
    out
}

// ---- The entropy index: entropy as a key to concepts ------------------------------

/// A concept an entropy value points to.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EntropyMatch {
    #[serde(rename = "conceptId")]
    pub concept_id: String,
    #[serde(rename = "conceptName")]
    pub concept_name: String,
    pub entropy: f64,
    pub distance: f64,
    #[serde(rename = "inTolerance")]
    pub in_tolerance: bool,
    /// 1 when the concept is salient (on screen by default).
    pub context: f64,
}

impl Space {
    /// Lists the visual concepts whose approximate entropy is nearest to `e`,
    /// within their tolerance (all, sorted, when none is within).
    fn concepts_by_entropy(
        &self,
        e: f64,
        context: Option<&dyn Fn(&str) -> f64>,
    ) -> Vec<EntropyMatch> {
        let mut all: Vec<EntropyMatch> = Vec::new();
        let mut near: Vec<EntropyMatch> = Vec::new();
        for c in self.graph().concepts() {
            let Some(ent) = c.entropy.as_ref() else {
                continue;
            };
            if c.hidden {
                continue;
            }
            let d = (ent.typical - e).abs();
            let mut m = EntropyMatch {
                concept_id: c.id.clone(),
                concept_name: c.name.clone(),
                entropy: ent.typical,
                distance: round(d, 3.0),
                in_tolerance: false,
                context: 0.0,
            };
            if d <= ent.tolerance {
                m.in_tolerance = true;
                if let Some(ctx) = context {
                    m.context = ctx(&c.id);
                }
                near.push(m.clone());
            }
            all.push(m);
        }
        near.sort_by(|a, b| {
            if a.context != b.context {
                b.context.partial_cmp(&a.context).unwrap_or(std::cmp::Ordering::Equal)
            } else {
                a.distance.partial_cmp(&b.distance).unwrap_or(std::cmp::Ordering::Equal)
            }
        });
        if !near.is_empty() {
            return near;
        }
        all.sort_by(|a, b| {
            a.distance.partial_cmp(&b.distance).unwrap_or(std::cmp::Ordering::Equal)
        });
        if all.len() > 8 {
            all.truncate(8);
        }
        all
    }
}

/// An area of the screen whose entropy stands out: it is isolated in a
/// bounding box, its entropy measured, and the concepts that entropy points
/// to named.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HighEntropyRegion {
    pub rect: Rect,
    #[serde(rename = "colorEntropy")]
    pub color: f64,
    #[serde(rename = "dualEntropy")]
    pub dual: f64,
    pub ink: f64,
    /// Busiest row's ink over the average row: text lies in lines (≥ 2), a
    /// starfield does not.
    #[serde(rename = "rowPeak")]
    pub row_peak: f64,
    pub granularity: i32,
    pub matches: Vec<EntropyMatch>,
    #[serde(rename = "textLike")]
    pub text_like: bool,
}

/// Finds the areas of the frame whose color entropy is high (text, glyphs,
/// detailed icons): the frame is tiled, each tile's entropy measured at the
/// given sampling step, and neighboring high tiles joined into one bounding
/// box. Min entropy (bits) decides what counts as high.
pub(crate) fn entropy_regions(
    img: &Observation,
    tile: i32,
    step: i32,
    min_entropy: f64,
) -> Vec<HighEntropyRegion> {
    let tile = if tile <= 0 { 64 } else { tile };
    let cols = (img.w + tile - 1) / tile;
    let rows = (img.h + tile - 1) / tile;
    let mut high = vec![false; (cols * rows) as usize];
    let mut any = false;
    for ty in 0..rows {
        for tx in 0..cols {
            let r = Rect::new(
                tx * tile,
                ty * tile,
                img.w.min((tx + 1) * tile),
                img.h.min((ty + 1) * tile),
            );
            if region_entropy(img, r, step) >= min_entropy {
                high[(ty * cols + tx) as usize] = true;
                any = true;
            }
        }
    }
    if !any {
        return Vec::new();
    }
    // Join neighboring high tiles (4-neighborhood) into bounding boxes.
    let mut seen = vec![false; (cols * rows) as usize];
    let mut out: Vec<HighEntropyRegion> = Vec::new();
    for start in 0..high.len() {
        if !high[start] || seen[start] {
            continue;
        }
        let mut stack: Vec<usize> = vec![start];
        seen[start] = true;
        let mut box_ = Rect::new(img.w, img.h, 0, 0);
        while let Some(j) = stack.pop() {
            let tx = (j as i32) % cols;
            let ty = (j as i32) / cols;
            box_.x0 = box_.x0.min(tx * tile);
            box_.y0 = box_.y0.min(ty * tile);
            box_.x1 = box_.x1.max(img.w.min((tx + 1) * tile));
            box_.y1 = box_.y1.max(img.h.min((ty + 1) * tile));
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let nx = tx + dx;
                let ny = ty + dy;
                if nx < 0 || ny < 0 || nx >= cols || ny >= rows {
                    continue;
                }
                let k = (ny * cols + nx) as usize;
                if high[k] && !seen[k] {
                    seen[k] = true;
                    stack.push(k);
                }
            }
        }
        let (h, ink) = dual_entropy(img, box_, step, 0);
        out.push(HighEntropyRegion {
            rect: box_,
            color: region_entropy(img, box_, step),
            dual: h,
            ink: round(ink, 3.0),
            granularity: step,
            row_peak: 0.0,
            matches: Vec::new(),
            text_like: false,
        });
    }
    out.sort_by(|a, b| {
        b.rect.area().cmp(&a.rect.area())
    });
    out
}

/// The entropy map of a frame: its high-entropy areas, each with the concepts
/// its entropy points to (closest first, salient concepts of this desktop
/// first among equals).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EntropySurvey {
    pub at: chrono::DateTime<chrono::Utc>,
    pub tile: i32,
    pub step: i32,
    pub threshold: f64,
    #[serde(rename = "screenEntropy")]
    pub screen: f64,
    pub regions: Vec<HighEntropyRegion>,
}

impl Space {
    /// Measures the latest frame (or a given one): the areas where entropy is
    /// high, isolated in bounding boxes, and what each one's entropy points to
    /// in the concept space.
    pub fn survey_entropy(
        &self,
        ctx: &Ctx,
        obs: Option<&Arc<Observation>>,
        tile: i32,
        step: i32,
        threshold: f64,
    ) -> Option<EntropySurvey> {
        self.survey_entropy_inner(ctx, obs, tile, step, threshold, false)
    }

    /// Also lists the areas that are not text-like (debugging).
    pub fn survey_entropy_all(
        &self,
        ctx: &Ctx,
        obs: Option<&Arc<Observation>>,
        tile: i32,
        step: i32,
        threshold: f64,
    ) -> Option<EntropySurvey> {
        self.survey_entropy_inner(ctx, obs, tile, step, threshold, true)
    }

    #[allow(clippy::too_many_arguments)]
    fn survey_entropy_inner(
        &self,
        ctx: &Ctx,
        obs: Option<&Arc<Observation>>,
        tile: i32,
        step: i32,
        threshold: f64,
        all: bool,
    ) -> Option<EntropySurvey> {
        let latest;
        let obs = match obs {
            Some(o) => o,
            None => {
                latest = self.latest_frame()?;
                &latest
            }
        };
        let threshold = if threshold <= 0.0 { 2.5 } else { threshold };
        let salient = |id: &str| -> f64 { salient_on(self, ctx, obs, id) };
        let mut sv = EntropySurvey {
            at: chrono::Utc::now(),
            tile,
            step,
            threshold,
            screen: region_entropy(
                obs,
                Rect::new(0, 0, obs.w, obs.h),
                step.max(4),
            ),
            regions: Vec::new(),
        };
        let mut regions = entropy_regions(obs, tile, step, threshold);
        text_like_regions(obs, &mut regions);
        for mut r in regions {
            if !all && !r.text_like {
                continue;
            }
            r.matches = self.concepts_by_entropy(r.color, Some(&salient));
            sv.regions.push(r);
        }
        Some(sv)
    }

    /// Names the concepts the entropy of a rectangle of the latest frame
    /// points to (salient concepts of the frame first among equals).
    pub fn matches_for_entropy(&self, r: Rect) -> Vec<EntropyMatch> {
        let Some(obs) = self.latest_frame() else {
            return Vec::new();
        };
        let ctx = Ctx::background().with_timeout(Duration::from_secs(2));
        let salient = |id: &str| -> f64 { salient_on(self, &ctx, &obs, id) };
        self.concepts_by_entropy(region_entropy(&obs, r, 2), Some(&salient))
    }
}

/// One text label of the frame with every letter's entropy.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GlyphLabel {
    pub rect: Rect,
    pub text: String,
    #[serde(rename = "fontPx")]
    pub font_px: i32,
    pub glyphs: Vec<GlyphEntropy>,
}

impl Space {
    /// Reads every text label of the latest frame and measures the entropy
    /// inside each letter's bounding box.
    pub fn glyph_entropy_survey(&self, ctx: &Ctx) -> Vec<GlyphLabel> {
        let Some(obs) = self.latest_frame() else {
            return Vec::new();
        };
        obs.set_read_text(true);
        if let Err(_e) = self.ensure_evidence(ctx, &obs, "desktop.label", 0) {
            if ctx.is_done() {
                return Vec::new();
            }
        }
        let vocab = self.words();
        let mut out: Vec<GlyphLabel> = Vec::new();
        for e in obs.evidence("desktop.label") {
            let r = e.rect.clamp(obs.w, obs.h);
            if r.w() < 6 || r.h() < 5 {
                continue;
            }
            let gs = glyph_entropies(&obs, r, Some(vocab.as_ref()), None);
            if gs.is_empty() {
                continue;
            }
            let mut l = GlyphLabel {
                rect: r,
                text: e.detail_string("text"),
                font_px: 0,
                glyphs: gs,
            };
            for g in &l.glyphs {
                if g.font_px > 0 {
                    l.font_px = g.font_px;
                }
            }
            if l.text.is_empty() {
                if let Some(g0) = l.glyphs.first() {
                    l.text = g0.word.clone();
                }
            }
            out.push(l);
        }
        out
    }

    /// Runs the label probers of a full observation on `obs` (tools).
    pub fn observe_labels(&self, ctx: &Ctx, obs: &Arc<Observation>) -> anyhow::Result<()> {
        self.ensure_evidence(ctx, obs, "desktop.label", 0)
    }
}

/// Builds an evidence value stamped with the current time (Go's
/// `&Evidence{...}` literal).
#[allow(dead_code)]
fn evidence_new(
    concept_id: &str,
    prober_id: &str,
    conf: f64,
    rect: Rect,
    details: HashMap<String, serde_json::Value>,
) -> Evidence {
    let mut e = Evidence::new(concept_id, prober_id, conf, rect);
    e.at = chrono::Utc::now();
    e.details = details;
    e
}

/// Whether a concept is salient on `obs`: some identified instance in the
/// observation's default context (Go's `for _, inst := range
/// s.NewEvaluator(obs).Evaluate(ctx, id, 1) { if inst.Identified { ... } }`).
fn salient_on(space: &Space, ctx: &Ctx, obs: &Arc<Observation>, id: &str) -> f64 {
    for inst in space.new_evaluator(obs).evaluate(ctx, id, 1) {
        if inst.identified {
            return 1.0;
        }
    }
    0.0
}

// ---- The entropy prober -----------------------------------------------------------

/// The concepts a high-entropy area is evidence for.
fn text_by_entropy(concept_id: &str) -> bool {
    matches!(
        concept_id,
        "desktop.label"
            | "desktop.text-area"
            | "desktop.output"
            | "desktop.prompt"
            | "desktop.display-area"
    )
}

/// Isolates areas of high entropy in bounding boxes, measures their entropy,
/// and names the concepts that entropy points to (closest first, in context).
pub(crate) struct EntropyProber;

impl Prober for EntropyProber {
    fn id(&self) -> &str {
        "pixel.entropy"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Isolates areas of high entropy in bounding boxes, measures their entropy, and names the concepts that entropy points to (closest first, in context)."
    }

    fn needs(&self) -> Vec<String> {
        Vec::new()
    }

    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let Some(space) = scope.space.clone() else {
            return Ok(Vec::new());
        };
        // (The host marks the run before calling: one run per observation.)
        // What counts as high: above the entropy of a flat surface by a margin,
        // and at most the entropy of a photo (which is not a thing on a desktop).
        const TILE: i32 = 16;
        const STEP: i32 = 1;
        const MIN_ENTROPY: f64 = 1.5;
        let mut regions = entropy_regions(obs, TILE, STEP, MIN_ENTROPY);
        // Text is small, dual-color (ink over a ground) and not the desktop: a
        // wallpaper full of stars is high-entropy everywhere and is not a label.
        text_like_regions(obs, &mut regions);
        let mut regions: Vec<HighEntropyRegion> =
            regions.into_iter().filter(|r| r.text_like).collect();
        // The context: a concept that is on screen anyway (salient) ranks first
        // among the candidates its entropy fits equally well.
        // Salience is asked once per concept per observation (a chain evaluation
        // is not cheap, and the same concepts recur across areas).
        let salient_cache: RefCell<HashMap<String, f64>> = RefCell::new(HashMap::new());
        let salient = |id: &str| -> f64 {
            if let Some(v) = salient_cache.borrow().get(id) {
                return *v;
            }
            let v = salient_on(&space, ctx, px.obs(), id);
            salient_cache.borrow_mut().insert(id.to_string(), v);
            v
        };
        let mut out: Vec<Evidence> = Vec::new();
        for r in regions.iter_mut() {
            r.matches = space.concepts_by_entropy(r.color, Some(&salient));
            if r.rect.w() < 8 || r.rect.h() < 6 {
                continue;
            }
            for (i, m) in r.matches.iter().enumerate() {
                if !m.in_tolerance || i >= 6 {
                    break;
                }
                // Entropy alone poses as text and text-like things only: a
                // high-entropy area is a label before anything reads it. It does
                // not make an icon, a panel or a launcher (their entropy ranges
                // overlap with everything detailed); those it merely names.
                if !text_by_entropy(&m.concept_id) {
                    continue;
                }
                let tol = m_distance(&m.concept_id, &space).max(0.05);
                let conf = round(clamp(0.4 + 0.5 * (1.0 - m.distance / tol), 0.0, 0.9), 2.0);
                let mut details: HashMap<String, serde_json::Value> = HashMap::new();
                details.insert("static".into(), serde_json::Value::Bool(true));
                details.insert("entropy".into(), serde_json::json!(r.color));
                details.insert("dualEntropy".into(), serde_json::json!(r.dual));
                details.insert("ink".into(), serde_json::json!(r.ink));
                details.insert("granularity".into(), serde_json::json!(r.granularity));
                details.insert("shape".into(), serde_json::json!("rectangle"));
                details.insert("shapeConf".into(), serde_json::json!(0.8));
                details.insert("isolated".into(), serde_json::Value::Bool(true));
                details.insert(
                    "note".into(),
                    serde_json::json!(format!("high-entropy area: {} bits", r.color)),
                );
                out.push(evidence_new(
                    &m.concept_id,
                    "pixel.entropy",
                    conf,
                    r.rect,
                    details,
                ));
            }
        }
        space.set_entropy_areas(regions);
        Ok(out)
    }
}

/// Marks the high-entropy areas that can be text: a bounded size, a real ink
/// share against a ground, not mostly on the remembered desktop, and ink
/// gathered in lines rather than spread like a starfield.
fn text_like_regions(obs: &Observation, regions: &mut [HighEntropyRegion]) {
    for r in regions.iter_mut() {
        r.row_peak = round(row_peak(obs, r.rect), 2.0);
        r.text_like = r.rect.w() <= 900
            && r.rect.h() <= 130
            && r.rect.w() >= 24
            && r.rect.h() >= 10
            && r.rect.area() >= 300
            && r.dual >= 0.25
            && r.ink >= 0.05
            && r.ink <= 0.8
            && r.row_peak >= 2.0
            && !on_remembered_desktop(obs, r.rect);
    }
}

/// The ink of the busiest sampled row of an area over its average row (1 = the
/// same ink in every row; text: 3 and more).
fn row_peak(obs: &Observation, r: Rect) -> f64 {
    let ground = dominant_color_pix(&obs.pix, obs.w, obs.h, r, 2);
    let x0 = first_on_grid(r.x0, 2, 0);
    let x1 = r.x1.min(obs.w);
    let y0 = first_on_grid(r.y0, 2, 0);
    let y1 = r.y1.min(obs.h);
    if x0 >= x1 || y0 >= y1 {
        return 1.0;
    }
    let w = obs.w as usize;
    let pix = &obs.pix;
    let mut sum: f64 = 0.0;
    let mut max_row: f64 = 0.0;
    let mut rows = 0usize;
    let mut y = y0;
    while y < y1 {
        let row = y as usize * w;
        let mut ink = 0;
        let mut n = 0;
        let mut x = x0;
        while x < x1 {
            n += 1;
            if dist(pix[row + x as usize], ground) > 48 {
                ink += 1;
            }
            x += 2;
        }
        if n > 0 {
            let v = ink as f64 / n as f64;
            sum += v;
            if v > max_row {
                max_row = v;
            }
            rows += 1;
        }
        y += 2;
    }
    if rows == 0 {
        return 1.0;
    }
    let mean = sum / rows as f64;
    if mean <= 0.0 {
        return 1.0;
    }
    max_row / mean
}

/// Reports whether most of an area's sample points are the remembered desktop
/// (the wallpaper), where no label appeared.
fn on_remembered_desktop(obs: &Observation, r: Rect) -> bool {
    let Some(space) = obs.space() else {
        return false;
    };
    if !space.any_background_known() {
        return false;
    }
    let mut known = 0;
    let mut hits = 0;
    for gy in 0..3 {
        for gx in 0..4 {
            let x = (obs.w - 1).min(0.max(r.x0 + (2 * gx + 1) * r.w().max(1) / 8));
            let y = (obs.h - 1).min(0.max(r.y0 + (2 * gy + 1) * r.h().max(1) / 6));
            if let Some(f) = space.background_at(x, y) {
                known += 1;
                if dist(obs.pix[(y * obs.w + x) as usize], f) <= BG_TOLERANCE {
                    hits += 1;
                }
            }
        }
    }
    known >= 4 && hits * 10 >= known * 7
}

fn m_distance(concept_id: &str, s: &Space) -> f64 {
    if let Some(c) = s.graph().get(concept_id) {
        if let Some(ent) = c.entropy.as_ref() {
            return ent.tolerance;
        }
    }
    0.3
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_render::render_text;

    fn solid(w: u32, h: u32, c: [u8; 4]) -> Arc<Observation> {
        let f = Frame::filled(w, h, c);
        Observation::new_shared(1, Some(Arc::new(f)), None)
    }

    #[test]
    fn region_entropy_of_a_solid_area_is_zero() {
        let obs = solid(16, 16, [10, 20, 30, 255]);
        assert_eq!(region_entropy(&obs, Rect::new(0, 0, 16, 16), 1), 0.0);
        // Empty and out-of-frame areas measure nothing.
        assert_eq!(region_entropy(&obs, Rect::default(), 1), 0.0);
        assert_eq!(region_entropy(&obs, Rect::new(100, 100, 120, 120), 1), 0.0);
    }

    #[test]
    fn region_entropy_of_half_ink_half_paper_is_one_bit() {
        let mut f = Frame::filled(10, 10, [0, 0, 0, 255]);
        for y in 0..10 {
            for x in 5..10 {
                f.set(x, y, [255, 255, 255, 255]);
            }
        }
        let obs = Observation::new_shared(1, Some(Arc::new(f)), None);
        assert_eq!(region_entropy(&obs, Rect::new(0, 0, 10, 10), 1), 1.0);
        let (h, ink) = dual_entropy(&obs, Rect::new(0, 0, 10, 10), 1, 0);
        assert_eq!(h, 1.0);
        assert!((ink - 0.5).abs() < 1e-9);
    }

    #[test]
    fn dual_entropy_is_zero_on_one_colour() {
        let obs = solid(10, 10, [200, 200, 200, 255]);
        let (h, ink) = dual_entropy(&obs, Rect::new(0, 0, 10, 10), 1, 0);
        assert_eq!(h, 0.0);
        assert_eq!(ink, 0.0);
    }

    #[test]
    fn ink_grid_cells_cover_the_area_row_by_row() {
        // A 8×6 area in 4×3 cells (2×2 px each): one ink pixel in the first
        // cell of each row makes that cell a quarter ink.
        let mut f = Frame::filled(8, 6, [255, 255, 255, 255]);
        for cy in 0..3 {
            f.set(0, cy * 2, [0, 0, 0, 255]);
        }
        let obs = Observation::new_shared(1, Some(Arc::new(f)), None);
        let grid = ink_grid(&obs, Rect::new(0, 0, 8, 6), 4, 3, 48);
        assert_eq!(grid.len(), 12);
        assert_eq!(grid, vec![0.25, 0.0, 0.0, 0.0, 0.25, 0.0, 0.0, 0.0, 0.25, 0.0, 0.0, 0.0]);
        assert!(ink_grid(&obs, Rect::default(), 4, 3, 48).is_empty());
    }

    #[test]
    fn grid_distance_and_grid_entropy() {
        assert_eq!(grid_distance(&[0.0, 1.0, 0.5], &[0.0, 1.0, 0.5]), 0.0);
        assert_eq!(grid_distance(&[0.0, 1.0], &[1.0, 0.0]), 1.0);
        assert_eq!(grid_distance(&[], &[]), 1.0);
        assert_eq!(grid_distance(&[0.0], &[0.0, 0.0]), 1.0);
        // All the ink in one cell: no spatial entropy.
        assert_eq!(grid_entropy(&[0.0, 0.0, 4.0, 0.0]), 0.0);
        // Spread evenly over four cells: two bits.
        assert_eq!(grid_entropy(&[1.0, 1.0, 1.0, 1.0]), 2.0);
        assert_eq!(grid_entropy(&[]), 0.0);
    }

    #[test]
    fn glyph_entropies_measure_each_letter_of_a_line() {
        let Some((obs, box_)) = render_text(
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            24,
            "Hello",
        ) else {
            return;
        };
        let gs = glyph_entropies(&obs, box_, None, None);
        assert_eq!(gs.len(), 5, "one entry per letter");
        let text: String = gs.iter().map(|g| g.rune).collect();
        assert_eq!(text, "Hello");
        for g in &gs {
            assert!(g.w > 2 && g.h > 3, "box {}x{}", g.w, g.h);
            assert!(g.ink > 0.0 && g.ink <= 1.0);
            assert!(g.entropy >= 0.0 && g.entropy <= 1.0);
            assert!(g.color >= 0.0);
            assert_eq!(g.word, "Hello");
            assert!(g.font_px > 10, "fontPx {}", g.font_px);
            assert!(g.validated);
            assert!(!g.grid.is_empty());
        }
    }

    #[test]
    fn glyph_entropies_of_an_empty_line_is_empty() {
        let obs = solid(40, 20, [0, 0, 0, 255]);
        assert!(glyph_entropies(&obs, Rect::default(), None, None).is_empty());
    }

    #[test]
    fn entropy_regions_find_text_in_a_blank_screen() {
        // A paragraph of two lines: the high-entropy tiles join into a box
        // with blank rows between the lines, which is what makes it text-like.
        let raw = std::fs::read("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
            .expect("dejavu sans is installed");
        let parsed = ParsedFont::parse(&raw).expect("font parses");
        let face = parsed.face(24);
        let mut f = Frame::filled(600, 120, [255, 255, 255, 255]);
        let asc = face.ascent_ceil();
        face.draw_string(&mut f, "The quick brown fox jumps", 20.0, (30 + asc) as f32);
        face.draw_string(&mut f, "over the lazy dog again", 20.0, (30 + asc + 44) as f32);
        let obs = Observation::new_shared(1, Some(Arc::new(f)), None);
        let mut regions = entropy_regions(&obs, 16, 1, 1.5);
        assert!(!regions.is_empty(), "text has high-entropy tiles");
        text_like_regions(&obs, &mut regions);
        let text_like: Vec<&HighEntropyRegion> = regions.iter().filter(|r| r.text_like).collect();
        assert!(!text_like.is_empty(), "some region is text-like");
        for r in &text_like {
            assert!(r.row_peak >= 2.0, "rowPeak {}", r.row_peak);
            assert!(r.dual >= 0.25 && r.ink >= 0.05 && r.ink <= 0.8);
        }
        // A blank screen has no high-entropy area at all.
        let blank = solid(200, 100, [255, 255, 255, 255]);
        assert!(entropy_regions(&blank, 16, 1, 1.5).is_empty());
    }
}

#[cfg(test)]
mod v1_equiv_tests {
    use super::*;

    fn old_region_entropy(pix: &[Rgb], w: i32, h: i32, r: Rect, step: i32) -> f64 {
        if r.is_empty() {
            return 0.0;
        }
        let step = if step < 1 { 1 } else { step };
        let mut hist = [0i32; 512];
        let mut n = 0i32;
        let mut y = r.y0;
        while y < r.y1 {
            let mut x = r.x0;
            while x < r.x1 {
                if x >= 0 && y >= 0 && x < w && y < h {
                    let c = pix[(y * w + x) as usize];
                    let k = ((c.r >> 5) as usize) << 6 | ((c.g >> 5) as usize) << 3 | ((c.b >> 5) as usize);
                    hist[k] += 1;
                    n += 1;
                }
                x += step;
            }
            y += step;
        }
        if n == 0 {
            return 0.0;
        }
        let mut hh = 0.0;
        for c in hist.iter() {
            if *c == 0 { continue; }
            let p = *c as f64 / n as f64;
            hh -= p * p.log2();
        }
        round(hh, 3.0)
    }

    fn old_dominant(pix: &[Rgb], w: i32, h: i32, r: Rect, step: i32) -> Rgb {
        let step = if step < 1 { 1 } else { step };
        let mut hist: HashMap<u32, i32> = HashMap::new();
        let mut best = 0u32;
        let mut n = 0i32;
        let mut y = r.y0;
        while y < r.y1 {
            let mut x = r.x0;
            while x < r.x1 {
                if x >= 0 && y >= 0 && x < w && y < h {
                    let c = pix[(y * w + x) as usize];
                    let k = ((c.r >> 3) as u32) << 16 | ((c.g >> 3) as u32) << 8 | (c.b >> 3) as u32;
                    let e = hist.entry(k).or_insert(0);
                    *e += 1;
                    if *e > n { n = *e; best = k; }
                }
                x += step;
            }
            y += step;
        }
        Rgb::new((((best >> 16) & 0xff) as u8) << 3, (((best >> 8) & 0xff) as u8) << 3, ((best & 0xff) as u8) << 3)
    }

    fn old_dual(pix: &[Rgb], w: i32, h: i32, r: Rect, step: i32, tol: i32) -> (f64, f64) {
        if r.is_empty() { return (0.0, 0.0); }
        let step = if step < 1 { 1 } else { step };
        let tol = if tol <= 0 { 48 } else { tol };
        let ground = old_dominant(pix, w, h, r, step);
        let mut ink_n = 0i32;
        let mut n = 0i32;
        let mut y = r.y0;
        while y < r.y1 {
            let mut x = r.x0;
            while x < r.x1 {
                if x >= 0 && y >= 0 && x < w && y < h {
                    n += 1;
                    if dist(pix[(y * w + x) as usize], ground) > tol { ink_n += 1; }
                }
                x += step;
            }
            y += step;
        }
        if n == 0 { return (0.0, 0.0); }
        let p = ink_n as f64 / n as f64;
        (binary_entropy(p), p)
    }

    #[test]
    fn optimized_entropy_matches_reference() {
        let (w, h) = (97i32, 63i32);
        let mut pix = Vec::with_capacity((w * h) as usize);
        let mut seed = 0x12345678u32;
        for y in 0..h {
            for x in 0..w {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if (x / 7 + y / 5) % 3 == 0 {
                    pix.push(Rgb::new(20, 20, 20));
                } else if (x + y) % 11 == 0 {
                    pix.push(Rgb::new((seed >> 16) as u8, (seed >> 8) as u8, seed as u8));
                } else {
                    pix.push(Rgb::new(240, 240, 240));
                }
            }
        }
        let rects = [
            Rect::new(0, 0, w, h),
            Rect::new(-5, -3, 40, 30),
            Rect::new(10, 10, 60, 50),
            Rect::new(30, 40, 200, 100),
            Rect::new(-20, 5, 15, 60),
            Rect::new(90, 60, 120, 70),
        ];
        for r in rects {
            for step in [1, 2, 3, 4, 8] {
                assert_eq!(region_entropy_pix(&pix, w, h, r, step), old_region_entropy(&pix, w, h, r, step), "region {r:?} step {step}");
                assert_eq!(dominant_color_pix(&pix, w, h, r, step), old_dominant(&pix, w, h, r, step), "dom {r:?} step {step}");
                assert_eq!(dual_entropy_pix(&pix, w, h, r, step, 0), old_dual(&pix, w, h, r, step, 0), "dual {r:?} step {step}");
                assert_eq!(dual_entropy_pix(&pix, w, h, r, step, 20), old_dual(&pix, w, h, r, step, 20), "dual20 {r:?} step {step}");
            }
        }
    }
}
