//! Process attributes on non-Linux platforms (no parent-death signal).

use std::process::Command;

/// No-op off Linux.
pub(crate) fn set_proc_attrs(_cmd: &mut Command) {}
