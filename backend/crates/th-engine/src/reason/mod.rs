//! Group module: flat re-exports so every file behaves like one Go package.

pub mod resolve;
pub mod resolve_fs;
pub mod semantic;
pub mod semantic_engine;
pub mod visual_hints;
pub mod look;
pub mod look_resolve;
pub mod followup;
pub mod compound;
pub mod think;
pub mod plan;
pub mod planner;
pub mod eval;
pub mod qa;
pub mod sentinel;
pub mod mistake;

pub use resolve::*;
pub use resolve_fs::*;
pub use semantic::*;
pub use semantic_engine::*;
pub use visual_hints::*;
pub use look::*;
pub use look_resolve::*;
pub use followup::*;
pub use compound::*;
pub use think::*;
pub use plan::*;
pub use planner::*;
pub use eval::*;
pub use qa::*;
pub use sentinel::*;
pub use mistake::*;
