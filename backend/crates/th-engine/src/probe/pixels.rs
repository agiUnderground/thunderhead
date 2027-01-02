//! Port of `backend/internal/execution-engine/concept-space/v1/pixels.go`.
//!
//! Colour comparison helpers, RGB buffer conversion and downscaling. The
//! engine works on dense `Rgb` buffers (`Observation::pix`) converted once
//! from the captured RGBA frame.

use crate::*;

use std::sync::Arc;

use th_core::Frame;

/// Convert a captured RGBA frame into a dense RGB buffer (row-major).
///
/// This is the counterpart of Go's `toRGB` fast path for `*image.RGBA`: the
/// red, green and blue bytes are taken as-is. Returns `(pixels, width,
/// height)`.
pub fn to_rgb(img: &Frame) -> (Vec<Rgb>, i32, i32) {
    let w = img.w as i32;
    let h = img.h as i32;
    let n = (w.max(0) as usize) * (h.max(0) as usize);
    // The destination is filled by index (no per-pixel capacity check) and the
    // frame read four bytes at a time, so the conversion vectorises.
    let mut pix = vec![Rgb::default(); n];
    let data = &img.data;
    let m = n.min(data.len() / 4);
    for (dst, c) in pix[..m].iter_mut().zip(data.chunks_exact(4)) {
        *dst = Rgb::new(c[0], c[1], c[2]);
    }
    (pix, w, h)
}

/// Whether two frames are the very same capture handed over again (the same
/// allocation), so its pixels need not be converted a second time.
pub fn same_image(a: &Arc<Frame>, b: &Arc<Frame>) -> bool {
    Arc::ptr_eq(a, b)
}

/// Whether two pixel buffers hold the same colours.
pub fn pix_equal(a: &[Rgb], b: &[Rgb]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if a.is_empty() {
        return true;
    }
    // Rgb is three bytes with no padding (`#[repr(C)]`): compare the raw
    // bytes so the check is a memcmp instead of a per-pixel loop.
    debug_assert_eq!(std::mem::size_of::<Rgb>(), 3);
    // SAFETY: Rgb is three `u8` fields and nothing else; `a.len() * 3` bytes
    // are initialised and live for the borrow.
    let ab = unsafe { std::slice::from_raw_parts(a.as_ptr() as *const u8, a.len() * 3) };
    let bb = unsafe { std::slice::from_raw_parts(b.as_ptr() as *const u8, b.len() * 3) };
    ab == bb
}

/// Whether two colours are within `tol` on every channel.
pub fn similar(a: Rgb, b: Rgb, tol: i32) -> bool {
    (a.r as i32 - b.r as i32).abs() <= tol
        && (a.g as i32 - b.g as i32).abs() <= tol
        && (a.b as i32 - b.b as i32).abs() <= tol
}

/// The maximum per-channel difference between two colours.
pub fn dist(a: Rgb, b: Rgb) -> i32 {
    let d1 = (a.r as i32 - b.r as i32).abs();
    let d2 = (a.g as i32 - b.g as i32).abs();
    let d3 = (a.b as i32 - b.b as i32).abs();
    d1.max(d2).max(d3)
}

/// Average `factor`×`factor` blocks of an RGB buffer.
pub fn downscale(pix: &[Rgb], w: i32, h: i32, factor: i32) -> (Vec<Rgb>, i32, i32) {
    if factor < 1 || w <= 0 || h <= 0 {
        return (pix.to_vec(), w.max(0), h.max(0));
    }
    let ow = (w + factor - 1) / factor;
    let oh = (h + factor - 1) / factor;
    let mut out = vec![Rgb::default(); (ow * oh) as usize];
    for oy in 0..oh {
        for ox in 0..ow {
            let mut r = 0i64;
            let mut g = 0i64;
            let mut b = 0i64;
            let mut n = 0i64;
            let y_end = h.min((oy + 1) * factor);
            let x_end = w.min((ox + 1) * factor);
            for y in oy * factor..y_end {
                for x in ox * factor..x_end {
                    if let Some(c) = pix.get((y * w + x) as usize) {
                        r += c.r as i64;
                        g += c.g as i64;
                        b += c.b as i64;
                        n += 1;
                    }
                }
            }
            if n > 0 {
                out[(oy * ow + ox) as usize] =
                    Rgb::new((r / n) as u8, (g / n) as u8, (b / n) as u8);
            }
        }
    }
    (out, ow, oh)
}

/// A connected set of similar-colour pixels on a grid.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Component {
    pub id: i32,
    /// Grid coordinates, `x1`/`y1` exclusive.
    pub rect: Rect,
    pub area: i32,
    pub sum_r: i64,
    pub sum_g: i64,
    pub sum_b: i64,
}

impl Component {
    /// The mean colour of the component.
    pub fn mean(&self) -> Rgb {
        if self.area == 0 {
            return Rgb::default();
        }
        let area = self.area as i64;
        Rgb::new(
            (self.sum_r / area) as u8,
            (self.sum_g / area) as u8,
            (self.sum_b / area) as u8,
        )
    }

    /// The fraction of the bounding box covered by the component.
    pub fn fill(&self) -> f64 {
        let a = self.rect.area();
        if a == 0 {
            return 0.0;
        }
        self.area as f64 / a as f64
    }
}

/// Convert a grid rectangle to full-resolution coordinates.
pub fn scaled(r: Rect, factor: i32, full_w: i32, full_h: i32) -> Rect {
    let out = Rect::new(r.x0 * factor, r.y0 * factor, r.x1 * factor, r.y1 * factor);
    out.clamp(full_w, full_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_helpers() {
        let a = Rgb::new(10, 20, 30);
        assert!(similar(a, Rgb::new(12, 18, 30), 2));
        assert!(!similar(a, Rgb::new(13, 20, 30), 2));
        assert_eq!(dist(a, Rgb::new(13, 100, 30)), 80);
        assert_eq!(dist(a, a), 0);
    }

    #[test]
    fn to_rgb_reads_channels() {
        let f = Frame::from_rgba(2, 1, vec![1, 2, 3, 255, 4, 5, 6, 0]);
        let (pix, w, h) = to_rgb(&f);
        assert_eq!((w, h), (2, 1));
        assert_eq!(pix, vec![Rgb::new(1, 2, 3), Rgb::new(4, 5, 6)]);
        assert!(pix_equal(&pix, &pix));
        assert!(!pix_equal(&pix, &pix[..1]));
    }

    #[test]
    fn downscale_averages_blocks() {
        let c1 = Rgb::new(10, 10, 10);
        let c2 = Rgb::new(20, 20, 20);
        let pix = vec![c1, c1, c2, c2, c1, c1, c2, c2];
        let (out, w, h) = downscale(&pix, 4, 2, 2);
        assert_eq!((w, h), (2, 1));
        assert_eq!(out, vec![c1, c2]);
        let (out, w, h) = downscale(&pix, 4, 2, 4);
        assert_eq!((w, h), (1, 1));
        assert_eq!(out, vec![Rgb::new(15, 15, 15)]);
    }

    #[test]
    fn component_mean_and_fill() {
        let mut c = Component { area: 0, ..Default::default() };
        assert_eq!(c.mean(), Rgb::default());
        c.area = 4;
        c.rect = Rect::new(0, 0, 4, 4);
        c.sum_r = 40;
        c.sum_g = 80;
        c.sum_b = 120;
        assert_eq!(c.mean(), Rgb::new(10, 20, 30));
        assert_eq!(c.fill(), 0.25);
        c.area = 0;
        assert_eq!(c.fill(), 0.0);
    }

    #[test]
    fn scaled_converts_and_clamps() {
        let r = Rect::new(1, 2, 4, 6);
        assert_eq!(scaled(r, 2, 100, 100), Rect::new(2, 4, 8, 12));
        assert_eq!(scaled(r, 2, 6, 100), Rect::new(2, 4, 6, 12));
        // Entirely out of bounds clamps to the empty rect.
        assert_eq!(scaled(Rect::new(10, 10, 20, 20), 2, 6, 6), Rect::default());
    }
}
