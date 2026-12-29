//go:build linux

package whisper

import (
	"os/exec"
	"syscall"
)

// setProcAttrs makes whisper-server die with the backend (so no orphaned
// engine process is left behind after a restart).
func setProcAttrs(cmd *exec.Cmd) {
	cmd.SysProcAttr = &syscall.SysProcAttr{Pdeathsig: syscall.SIGTERM}
}
