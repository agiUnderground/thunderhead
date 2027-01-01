//! Group module: flat re-exports so every file behaves like one Go package.

pub mod concept;
pub mod concept_revisions;
pub mod revisions;
pub mod memory;
pub mod memory_recall;
pub mod semantic_memory;
pub mod episode;
pub mod goals;
pub mod undo;
pub mod teach;
pub mod prototype;
pub mod seed;

pub use concept::*;
pub use concept_revisions::*;
pub use revisions::*;
pub use memory::*;
pub use memory_recall::*;
pub use semantic_memory::*;
pub use episode::*;
pub use goals::*;
pub use undo::*;
pub use teach::*;
pub use prototype::*;
pub use seed::*;
