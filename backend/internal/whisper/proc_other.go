//go:build !linux

package whisper

import "os/exec"

func setProcAttrs(cmd *exec.Cmd) {}
