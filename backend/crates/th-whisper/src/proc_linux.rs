//! Linux process attributes: make `whisper-server` die with the backend (so
//! no orphaned engine process is left behind after a restart).

use std::os::unix::process::CommandExt;
use std::process::Command;

/// Arrange for the child to receive `SIGTERM` when the spawning thread /
/// process dies (Go's `SysProcAttr{Pdeathsig: SIGTERM}`).
pub(crate) fn set_proc_attrs(cmd: &mut Command) {
    // SAFETY: the closure runs in the forked child before exec and only calls
    // async-signal-safe `prctl(2)`.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
}
