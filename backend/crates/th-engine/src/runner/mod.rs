//! Group module: flat re-exports so every file behaves like one Go package.

pub mod engine;
pub mod x11;
pub mod x11mouse;
pub mod x11say;
pub mod x11win;
pub mod interrupt;
pub mod crash;
pub mod crashdialog;
pub mod crashwatch;
pub mod background_verify;
pub mod bidir;
pub mod health;
pub mod root_launch;

pub use engine::*;
pub use x11::*;
pub use x11mouse::*;
pub use x11say::*;
pub use x11win::*;
pub use interrupt::*;
pub use crash::*;
pub use crashdialog::*;
pub use crashwatch::*;
pub use background_verify::*;
pub use bidir::*;
pub use health::*;
pub use root_launch::*;
