//! The concept-space execution engine: a port of the Go package
//! `backend/internal/execution-engine/concept-space/v1`.
//!
//! Layout: every Go file has one module here; modules are grouped by domain
//! (`graph`, `space`, `probe`, `reason`, `apps`, `ui`, `runner`). Every
//! module does `use crate::*;` and everything is re-exported at the crate
//! root, so the code reads like the original flat package while the file
//! tree stays organised.

pub mod graph;
pub mod space;
pub mod probe;
pub mod reason;
pub mod apps;
pub mod ui;
pub mod runner;

pub use apps::*;
pub use graph::*;
pub use probe::*;
pub use reason::*;
pub use runner::*;
pub use space::*;
pub use ui::*;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
