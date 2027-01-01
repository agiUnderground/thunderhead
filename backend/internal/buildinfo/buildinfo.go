// Package buildinfo carries the backend's version: the release number plus
// the time the binary was built, so a live update is visible in the UI.
package buildinfo

import "strings"

// Version is the release number without the leading "v".
const Version = "0.5.0"

// BuildTime is the UTC build time (YYYYMMDDTHHMMSS), set by the linker:
//
//	-ldflags "-X thunderhead/internal/buildinfo.BuildTime=$(date -u +%Y%m%dT%H%M%S)"
var BuildTime = "unknown"

// String is the full version: "v0.5.0.20270101T010000".
func String() string {
	t := strings.TrimSpace(BuildTime)
	if t == "" {
		t = "unknown"
	}
	return "v" + Version + "." + t
}
