//! Port of `backend/internal/execution-engine/concept-space/v1/reference.go`.
//!
//! Reference glyphs: to know what a letter costs in entropy, every letter,
//! digit and common symbol of English is rendered with the engine's own font
//! and measured the way a glyph on screen is measured: the entropy inside its
//! bounding box, its ink share, and its ink grid (the raw arguments of the
//! entropy validator). The table is the reference the concept space's glyph
//! concepts are seeded from — and the study of whether entropy alone tells
//! letters apart.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::*;

/// One rendered glyph's measurements.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReferenceGlyph {
    pub rune: char,
    pub w: i32,
    pub h: i32,
    pub ink: f64,
    pub entropy: f64,
    #[serde(rename = "colorEntropy")]
    pub color: f64,
    /// 4×3 ink shares, row by row.
    pub grid: Vec<f64>,
    /// Entropy of the ink distribution over the grid's cells (bits, 0…log2(cells)).
    #[serde(rename = "spatialEntropy")]
    pub spatial: f64,
    #[serde(rename = "fontPx")]
    pub font_px: i32,
}

/// Every reference glyph plus how much entropy alone separates them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ReferenceTable {
    #[serde(rename = "fontPx")]
    pub font_px: i32,
    pub glyphs: Vec<ReferenceGlyph>,
    /// glyphs index by rune (filled when the table is built; not part of the
    /// serialized study).
    #[serde(skip)]
    pub by_rune: std::collections::HashMap<char, usize>,
    #[serde(rename = "bucketStep")]
    pub bucket_step: f64,
    /// Distinct entropy values after rounding.
    pub buckets: i32,
    pub collisions: i32,
    /// Entropy values shared by several glyphs, with the glyphs.
    pub shareables: Vec<String>,
    pub distinguishable: bool,
}

/// The English glyphs of the reference table: every letter (both cases), the
/// digits and the common symbols.
pub const REFERENCE_RUNES: &str =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";

/// Reference sizes the validator's arguments are taken at: the implied font
/// size of a reading picks the nearest one (a grid taken at 24 px does not fit
/// a letter printed at 10 px).
pub const REFERENCE_SIZES: [i32; 13] = [8, 9, 10, 11, 12, 13, 14, 16, 18, 20, 24, 28, 32];

static REFERENCE: OnceLock<Result<Arc<ReferenceTable>, String>> = OnceLock::new();
static REFERENCE_BY_PX: OnceLock<Mutex<std::collections::HashMap<i32, Arc<ReferenceTable>>>> =
    OnceLock::new();

/// Renders and measures the English reference glyphs at the default size
/// (once).
pub fn glyph_reference() -> anyhow::Result<Arc<ReferenceTable>> {
    let r = REFERENCE.get_or_init(|| {
        build_glyph_reference(24).map(Arc::new).map_err(|e| format!("{e}"))
    });
    match r {
        Ok(t) => Ok(t.clone()),
        Err(e) => Err(anyhow::anyhow!("{e}")),
    }
}

/// Renders and measures the reference glyphs at a font size (cached per size).
pub fn glyph_reference_at(font_px: i32) -> anyhow::Result<Arc<ReferenceTable>> {
    if font_px <= 0 {
        return glyph_reference();
    }
    let mut best = REFERENCE_SIZES[0];
    for sz in REFERENCE_SIZES {
        if abs64(sz - font_px) < abs64(best - font_px) {
            best = sz;
        }
    }
    let cache = REFERENCE_BY_PX.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(t) = guard.get(&best) {
            return Ok(t.clone());
        }
    }
    let t = Arc::new(build_glyph_reference(best)?);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(best, t.clone());
    }
    Ok(t)
}

/// Renders and measures the reference glyphs with the embedded font at a
/// pixel size.
fn build_glyph_reference(font_px: i32) -> anyhow::Result<ReferenceTable> {
    let parsed = ParsedFont::parse(EMBEDDED_FONT).map_err(|e| anyhow::anyhow!("parse font: {e}"))?;
    let face = parsed.face(font_px);
    let mut t = ReferenceTable { font_px, bucket_step: 0.05, ..ReferenceTable::default() };
    let mut by_entropy: BTreeMap<String, String> = BTreeMap::new();
    for r in REFERENCE_RUNES.chars() {
        let Some(g) = render_glyph(&face, r, font_px) else {
            continue;
        };
        let k = format!("{:.2}", g.entropy);
        by_entropy.entry(k).or_default().push(r);
        t.glyphs.push(g);
    }
    for (i, g) in t.glyphs.iter().enumerate() {
        t.by_rune.insert(g.rune, i);
    }
    for (k, rs) in &by_entropy {
        if rs.chars().count() > 1 {
            t.collisions += 1;
            t.shareables.push(format!("{k} bits: {rs}"));
        }
    }
    t.buckets = by_entropy.len() as i32;
    // Entropy alone distinguishes the glyphs only when no two share a value.
    t.distinguishable = t.collisions == 0;
    Ok(t)
}

/// Draws one rune in black on white and measures its box.
fn render_glyph(face: &GlyphFace, r: char, font_px: i32) -> Option<ReferenceGlyph> {
    let size = 64.max(font_px * 3);
    let mut img = Frame::filled(size as u32, size as u32, [0xff, 0xff, 0xff, 0xff]);
    let adv = face.ascent_ceil();
    // Go's `font.Drawer` draws black through the glyph's 8-bit coverage mask
    // onto white paper: `image/draw`'s drawGlyphOver makes the pixel exactly
    // `255 - alpha`. The mask comes from the Go-faithful fixed-point
    // rasteriser (`GlyphFace::go_glyph_mask`, a port of x/image/font/opentype
    // + x/image/vector), so this table is Go's table bit for bit.
    let mask = face.go_glyph_mask(r, font_px, font_px, adv + font_px / 2)?;
    for my in 0..mask.h {
        for mx in 0..mask.w {
            let x = mask.x0 + mx;
            let y = mask.y0 + my;
            if x < 0 || y < 0 || x >= size || y >= size {
                continue;
            }
            let a = mask.alpha[(my * mask.w + mx) as usize];
            let v = 255 - a;
            img.set(x, y, [v, v, v, 255]);
        }
    }
    let pix = frame_to_rgb(&img);
    // The glyph's box is the extent of the ink.
    let mut box_ = Rect::new(size, size, 0, 0);
    for y in 0..size {
        for x in 0..size {
            let c = pix[(y * size + x) as usize];
            if (c.r as i32 + c.g as i32 + c.b as i32) < 600 {
                box_.x0 = box_.x0.min(x);
                box_.y0 = box_.y0.min(y);
                box_.x1 = box_.x1.max(x + 1);
                box_.y1 = box_.y1.max(y + 1);
            }
        }
    }
    if box_.is_empty() {
        return None;
    }
    let (h, ink) = dual_entropy_pix(&pix, size, size, box_, 1, 0);
    let grid = ink_grid_pix(&pix, size, size, box_, 4, 3, 0);
    let spatial = grid_entropy(&grid);
    Some(ReferenceGlyph {
        rune: r,
        w: box_.w(),
        h: box_.h(),
        ink: round(ink, 3.0),
        entropy: h,
        color: region_entropy_pix(&pix, size, size, box_, 1),
        grid,
        spatial,
        font_px: 24,
    })
}

/// The RGB buffer of a frame (Go's `toRGB` for the RGBA screenshots and
/// renders).
pub(crate) fn frame_to_rgb(img: &Frame) -> Vec<Rgb> {
    let w = img.w as usize;
    let h = img.h as usize;
    let mut pix = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            pix.push(Rgb::new(img.data[i], img.data[i + 1], img.data[i + 2]));
        }
    }
    pix
}

fn abs64(v: i32) -> i32 {
    if v < 0 {
        -v
    } else {
        v
    }
}

fn round(v: f64, digits: f64) -> f64 {
    let mut p = 1.0;
    let n = digits as i32;
    for _ in 0..n {
        p *= 10.0;
    }
    ((v * p + 0.5) as i64) as f64 / p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_table_has_every_english_glyph() {
        let t = glyph_reference().expect("reference glyphs");
        assert_eq!(t.font_px, 24);
        assert_eq!(t.bucket_step, 0.05);
        // Every rune of the reference alphabet rendered.
        assert_eq!(t.glyphs.len(), REFERENCE_RUNES.chars().count());
        let a = t.glyphs.iter().find(|g| g.rune == 'A').expect("A");
        assert_eq!(a.grid.len(), 12, "4×3 ink grid");
        assert!(a.w > 8 && a.h > 12, "A is {}x{}", a.w, a.h);
        assert!(a.ink > 0.2 && a.ink < 0.8);
        assert!(a.entropy > 0.0 && a.entropy <= 1.0);
        assert!(a.spatial > 0.0);
        // Entropy alone does not tell the glyphs apart (the point of the study).
        assert_eq!(t.distinguishable, t.collisions == 0);
        assert!(!t.shareables.is_empty());
    }

    /// The reference table is rendered the way Go renders it (the ported
    /// x/image/font/opentype + x/image/vector fixed-point rasteriser): these
    /// grid cells differ from ab_glyph's float rasteriser by one coverage
    /// level, which flipped them through dominantColor's 8-level colour
    /// buckets, and are pinned here against Go's own table so a rasteriser
    /// change cannot silently move the seeded `symbol.*` concepts again.
    #[test]
    fn reference_table_matches_go_rendering() {
        let t = glyph_reference().expect("reference table");
        let get = |r: char| t.glyphs.iter().find(|g| g.rune == r).expect("glyph");
        assert_eq!(get('0').grid[1], 0.5, "0 grid[1]");
        assert_eq!(get('1').grid[1], 0.722, "1 grid[1]");
        assert_eq!(get('d').grid[3], 0.444, "d grid[3]");
        assert_eq!(get(',').grid[8], 0.333, ", grid[8]");
        assert_eq!(get('_').grid[0], 0.333, "_ grid[0]");
        assert_eq!(get('_').ink, 0.361, "_ ink");
        assert_eq!(get('Y').grid[3], 0.708, "Y grid[3]");
        // The study's summary numbers go with the table.
        assert_eq!(t.buckets, 15);
        assert_eq!(t.collisions, 11);
        assert_eq!(t.shareables.len(), 11);
        assert!(t.shareables.iter().any(|s| s == "0.93 bits: 1{}"));
    }

    #[test]
    fn reference_table_is_cached_per_size() {
        let a = glyph_reference().expect("reference");
        let b = glyph_reference().expect("reference");
        assert!(Arc::ptr_eq(&a, &b), "the default table is built once");
        assert!(Arc::ptr_eq(&a, &glyph_reference_at(0).expect("size 0 falls back")));
        assert!(Arc::ptr_eq(&a, &glyph_reference_at(-3).expect("size <= 0 falls back")));
        let t12 = glyph_reference_at(12).expect("12 px");
        assert_eq!(t12.font_px, 12);
        assert_eq!(t12.glyphs.len(), a.glyphs.len());
        assert!(Arc::ptr_eq(&t12, &glyph_reference_at(12).expect("cached")));
        // A size between two steps picks the nearer one.
        assert_eq!(glyph_reference_at(23).expect("23 → 24").font_px, 24);
        assert_eq!(glyph_reference_at(11).expect("11").font_px, 11);
    }
}
