//! Image helpers for the vision pipeline.
//!
//! Port of `backend/internal/image/processor.go` ([`processor`]) and
//! `backend/internal/vision/vision.go` ([`vision`]). The Go code operates on
//! `image.Image` / `*image.RGBA`; here the pixel data is [`th_core::Frame`]
//! (non-premultiplied RGBA8, origin at 0,0), with Go's colour conversions
//! reproduced exactly.

pub mod processor;
pub mod vision;

pub use processor::*;
pub use vision::*;
