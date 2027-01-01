//! Group module: flat re-exports so every file behaves like one Go package.

pub mod prober;
pub mod probe;
pub mod probers;
pub mod pixels;
pub mod prober_synth;
pub mod letters;
pub mod digits;
pub mod glyph_model;
pub mod glyph_entropy;
pub mod reference;
pub mod entropy;
pub mod scoring;
pub mod layers;
pub mod desktopdelta;

pub use prober::*;
pub use probe::*;
pub use probers::*;
pub use pixels::*;
pub use prober_synth::*;
pub use letters::*;
pub use digits::*;
pub use glyph_model::*;
pub use glyph_entropy::*;
pub use reference::*;
pub use entropy::*;
pub use scoring::*;
pub use layers::*;
pub use desktopdelta::*;
