//! Shared primitives used across the Thunderhead backend: screen-space
//! rectangles, RGB colours, RGBA pixel frames and cancellation tokens.

pub mod ctx;
pub mod frame;
pub mod geom;

pub use ctx::{Ctx, CtxErr};
pub use frame::Frame;
pub use geom::{Point, Rect, Rgb};
