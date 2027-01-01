//! Group module: flat re-exports so every file behaves like one Go package.

pub mod windowgeom;
pub mod titlebar;
pub mod taskbar;
pub mod menuentry;
pub mod pager;
pub mod padlayout;
pub mod closedialog;
pub mod savedialog;
pub mod obstruction;
pub mod reach;

pub use windowgeom::*;
pub use titlebar::*;
pub use taskbar::*;
pub use menuentry::*;
pub use pager::*;
pub use padlayout::*;
pub use closedialog::*;
pub use savedialog::*;
pub use obstruction::*;
pub use reach::*;
