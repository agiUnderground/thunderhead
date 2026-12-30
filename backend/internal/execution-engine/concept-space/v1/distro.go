package conceptspace

import (
	"os"
	"strings"
)

// hostDistroFamily is the distribution family of the computer the engine runs
// on, read from /etc/os-release: "distro.debian" (Debian, Ubuntu, Mint,
// Pop…), "distro.fedora" (Fedora, RHEL, CentOS, Rocky…), "distro.arch" (Arch,
// Manjaro…), "distro.opensuse"; "" when it cannot be told. Commands whose
// "requires" names a distro family run only there. Tests replace it.
var hostDistroFamily = detectDistroFamily

// detectDistroFamily reads /etc/os-release and names the distribution family.
func detectDistroFamily() string {
	raw, err := os.ReadFile("/etc/os-release")
	if err != nil {
		return ""
	}
	return distroFamilyFromOSRelease(string(raw))
}

// distroFamilyFromOSRelease names the distribution family from the contents of
// /etc/os-release: Ubuntu (and its derivatives) is its own family within the
// Debian family, since its chromium-browser is only a snap wrapper.
func distroFamilyFromOSRelease(raw string) string {
	id, like := "", ""
	for _, line := range strings.Split(raw, "\n") {
		line = strings.TrimSpace(line)
		switch {
		case strings.HasPrefix(line, "ID="):
			id = strings.ToLower(strings.Trim(strings.TrimPrefix(line, "ID="), `"'`))
		case strings.HasPrefix(line, "ID_LIKE="):
			like = strings.ToLower(strings.Trim(strings.TrimPrefix(line, "ID_LIKE="), `"'`))
		}
	}
	hay := id + " " + like
	switch {
	case strings.Contains(hay, "ubuntu"), strings.Contains(hay, "mint"), strings.Contains(hay, "pop"), strings.Contains(hay, "elementary"):
		return "distro.ubuntu"
	case strings.Contains(hay, "debian"), strings.Contains(hay, "kali"):
		return "distro.debian"
	case strings.Contains(hay, "fedora"), strings.Contains(hay, "rhel"), strings.Contains(hay, "centos"), strings.Contains(hay, "rocky"), strings.Contains(hay, "almalinux"):
		return "distro.fedora"
	case strings.Contains(hay, "arch"), strings.Contains(hay, "manjaro"), strings.Contains(hay, "endeavouros"):
		return "distro.arch"
	case strings.Contains(hay, "opensuse"), strings.Contains(hay, "suse"), strings.Contains(hay, "sles"):
		return "distro.opensuse"
	}
	return ""
}
