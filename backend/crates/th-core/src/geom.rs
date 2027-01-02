//! Geometry and colour primitives shared by the engine, the X11 layer and
//! the video pipeline.

use serde::{Deserialize, Serialize};

/// A point in screen space (full-resolution pixels).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Point {
        Point { x, y }
    }
}

/// A screen-space rectangle in full-resolution pixels; `x1`/`y1` are
/// exclusive (the Go `Rect` semantics).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Rect {
        Rect { x0, y0, x1, y1 }
    }

    /// Width (may be <= 0 when inverted).
    #[inline]
    pub fn w(&self) -> i32 {
        self.x1 - self.x0
    }

    /// Height (may be <= 0 when inverted).
    #[inline]
    pub fn h(&self) -> i32 {
        self.y1 - self.y0
    }

    /// Pixel area (0 when empty or inverted).
    #[inline]
    pub fn area(&self) -> i32 {
        let (w, h) = (self.w(), self.h());
        if w <= 0 || h <= 0 {
            0
        } else {
            w * h
        }
    }

    /// True when the rectangle has no area.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.area() == 0
    }

    /// Centre point (rounded down).
    pub fn center(&self) -> (i32, i32) {
        (self.x0 + self.w() / 2, self.y0 + self.h() / 2)
    }

    /// Overlapping region (empty `Rect` when they do not overlap).
    #[inline]
    pub fn intersection(&self, o: &Rect) -> Rect {
        let x0 = self.x0.max(o.x0);
        let y0 = self.y0.max(o.y0);
        let x1 = self.x1.min(o.x1);
        let y1 = self.y1.min(o.y1);
        if x1 <= x0 || y1 <= y0 {
            Rect::default()
        } else {
            Rect { x0, y0, x1, y1 }
        }
    }

    /// Intersection over union.
    pub fn iou(&self, o: &Rect) -> f64 {
        let inter = self.intersection(o).area();
        if inter == 0 {
            return 0.0;
        }
        let union = self.area() + o.area() - inter;
        if union <= 0 {
            0.0
        } else {
            inter as f64 / union as f64
        }
    }

    /// True when `o` lies entirely inside `self`.
    #[inline]
    pub fn contains_rect(&self, o: &Rect) -> bool {
        o.x0 >= self.x0 && o.y0 >= self.y0 && o.x1 <= self.x1 && o.y1 <= self.y1
    }

    /// True when the point lies inside the rectangle.
    #[inline]
    pub fn contains_point(&self, x: i32, y: i32) -> bool {
        x >= self.x0 && y >= self.y0 && x < self.x1 && y < self.y1
    }

    /// True when the rectangles share at least one pixel.
    pub fn overlaps(&self, o: &Rect) -> bool {
        !self.intersection(o).is_empty()
    }

    /// Fraction of `o`'s area covered by `self`.
    pub fn containment_of(&self, o: &Rect) -> f64 {
        if o.area() == 0 {
            0.0
        } else {
            self.intersection(o).area() as f64 / o.area() as f64
        }
    }

    /// Grow (or shrink, for negative `p`) by `p` pixels on every side.
    #[inline]
    pub fn pad(&self, p: i32) -> Rect {
        Rect { x0: self.x0 - p, y0: self.y0 - p, x1: self.x1 + p, y1: self.y1 + p }
    }

    /// Confine the rectangle to `w` x `h` bounds.
    #[inline]
    pub fn clamp(&self, w: i32, h: i32) -> Rect {
        let out = Rect { x0: self.x0.max(0), y0: self.y0.max(0), x1: self.x1.min(w), y1: self.y1.min(h) };
        if out.x1 <= out.x0 || out.y1 <= out.y0 { Rect::default() } else { out }
    }

    /// Width / height (0 when empty).
    pub fn aspect(&self) -> f64 {
        if self.w() <= 0 || self.h() <= 0 {
            0.0
        } else {
            self.w() as f64 / self.h() as f64
        }
    }
}

/// An 8-bit RGB colour (three bytes, no padding: `#[repr(C)]` pins the
/// layout so raw byte comparisons are valid).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(C)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }
}
