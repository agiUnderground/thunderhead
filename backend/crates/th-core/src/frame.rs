//! An owned RGBA pixel frame (the Rust counterpart of Go's `image.Image`
//! plus the engine's pre-decoded pixel access).

use crate::geom::{Rect, Rgb};

/// An RGBA frame: 8 bits per channel, row-major, `w * h * 4` bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl Frame {
    /// A black, fully transparent frame of the given size.
    pub fn new(w: u32, h: u32) -> Frame {
        Frame { w, h, data: vec![0; (w as usize) * (h as usize) * 4] }
    }

    /// A frame from raw RGBA bytes. Panics if the length does not match.
    pub fn from_rgba(w: u32, h: u32, data: Vec<u8>) -> Frame {
        assert_eq!(data.len(), (w as usize) * (h as usize) * 4, "frame data length mismatch");
        Frame { w, h, data }
    }

    /// A frame filled with one colour.
    pub fn filled(w: u32, h: u32, c: [u8; 4]) -> Frame {
        let mut f = Frame { w, h, data: vec![0; (w as usize) * (h as usize) * 4] };
        for px in f.data.chunks_exact_mut(4) {
            px.copy_from_slice(&c);
        }
        f
    }

    #[inline]
    pub fn width(&self) -> i32 {
        self.w as i32
    }

    #[inline]
    pub fn height(&self) -> i32 {
        self.h as i32
    }

    /// The frame bounds as a rect.
    #[inline]
    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.w as i32, self.h as i32)
    }

    /// True when (x, y) is inside the frame.
    #[inline]
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && (x as u32) < self.w && (y as u32) < self.h
    }

    /// The RGBA pixel at (x, y); transparent black outside the frame (Go's
    /// `image.Image.At` zero value).
    #[inline]
    pub fn at(&self, x: i32, y: i32) -> [u8; 4] {
        if !self.contains(x, y) {
            return [0, 0, 0, 0];
        }
        let i = ((y as usize) * (self.w as usize) + x as usize) * 4;
        [self.data[i], self.data[i + 1], self.data[i + 2], self.data[i + 3]]
    }

    /// The RGB of the pixel at (x, y); black outside the frame.
    #[inline]
    pub fn rgb(&self, x: i32, y: i32) -> Rgb {
        let p = self.at(x, y);
        Rgb::new(p[0], p[1], p[2])
    }

    /// Write one RGBA pixel (no-op outside the frame).
    #[inline]
    pub fn set(&mut self, x: i32, y: i32, p: [u8; 4]) {
        if !self.contains(x, y) {
            return;
        }
        let i = ((y as usize) * (self.w as usize) + x as usize) * 4;
        self.data[i..i + 4].copy_from_slice(&p);
    }

    /// Copy of the sub-rectangle (empty areas are clamped).
    pub fn sub(&self, r: Rect) -> Frame {
        let r = r.clamp(self.w as i32, self.h as i32);
        if r.is_empty() {
            return Frame::default();
        }
        let (w, h) = (r.w() as u32, r.h() as u32);
        let mut out = Frame::new(w, h);
        // Row by row with one copy per row: the old per-pixel `at`/`set`
        // loop cost ~8 us for a 64x64 tile (a bound check and a slice copy
        // per pixel).
        let src_stride = self.w as usize * 4;
        let dst_stride = w as usize * 4;
        let x0 = r.x0 as usize * 4;
        let y0 = r.y0 as usize;
        let rows = h as usize;
        for y in 0..rows {
            let so = (y0 + y) * src_stride + x0;
            let doff = y * dst_stride;
            out.data[doff..doff + dst_stride]
                .copy_from_slice(&self.data[so..so + dst_stride]);
        }
        out
    }

    /// True when both frames have the same size and identical bytes.
    #[inline]
    pub fn same_pixels(&self, o: &Frame) -> bool {
        self.w == o.w && self.h == o.h && self.data == o.data
    }
}
