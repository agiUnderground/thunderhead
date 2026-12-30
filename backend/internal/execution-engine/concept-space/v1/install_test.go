package conceptspace

import (
	"os/exec"
	"strings"
	"testing"
)

// A distribution package that only installs a snap (Ubuntu's firefox) is
// recognized from `apt-cache show`: it depends on snapd, its version carries
// "snap" and its description says it installs the snap. An ordinary package is
// not one.
func TestAptShowIsSnapStub(t *testing.T) {
	snap := `Package: firefox
Priority: optional
Section: web
Version: 1:1snap1-0ubuntu9.1
Pre-Depends: debconf, snapd (>= 2.54)
Description-en: Installs Firefox snap and provides some system integration
 This package is almost a transitional package, insofar as its main
 purpose is to install the Firefox snap, but it also configures
 *www-browser alternatives and provides the corresponding virtual
 packages which other deb packages might depend on.`
	if !aptShowIsSnapStub(snap) {
		t.Fatal("the Ubuntu firefox snap transition package must be recognized as a snap stub")
	}
	normal := `Package: thunar
Priority: optional
Version: 4.18.6-1
Depends: libgtk-3-0 (>= 3.24), libxfce4ui-2 (>= 4.15.1)
Description-en: File manager for Xfce
 Thunar is the file manager designed to be compliant with Xfce.`
	if aptShowIsSnapStub(normal) {
		t.Fatal("an ordinary package must not be a snap stub")
	}
	// A package that merely mentions snap in its description is not a stub
	// unless it says it installs a snap.
	mention := `Package: gnome-snap-helper
Version: 1.0-1
Depends: libgtk-3-0
Description-en: A helper for snapping windows
 A window snapping library.`
	if aptShowIsSnapStub(mention) {
		t.Fatal("a package that mentions snap in passing is not a snap stub")
	}
}

// The distribution package that is only a snap wrapper is left out of the
// install ways: the program's own release archive is the install (one path,
// not apt installing the snap and then the archive on top of it).
func TestInstallWaysSkipSnapStub(t *testing.T) {
	archive := "DEBIAN_FRONTEND=noninteractive {installer} install -y --no-install-recommends aria2 libgtk-3-0t64 && " +
		"(aria2c -q -x 8 -s 8 -d /tmp -o firefox.tar.xz 'https://download.mozilla.org/?product=firefox-latest-ssl&os=linux64&lang=en-US') && " +
		"tar -xJf /tmp/firefox.tar.xz -C /opt && ln -sf /opt/firefox/firefox /usr/local/bin/firefox"
	ways := []string{"{installer} install -y {name}", archive, "firefox"}
	kept, skipped := filterSnapStubInstalls(ways, "firefox", func(p string) bool { return p == "firefox" })
	if len(skipped) != 1 || skipped[0] != "{installer} install -y {name}" {
		t.Fatalf("skipped = %v, want the package-manager install of the wrapper", skipped)
	}
	if len(kept) != 2 || kept[0] != archive {
		t.Fatalf("kept = %v, want the archive install (and the programme itself)", kept)
	}
	// A distribution whose package is the program itself keeps both ways.
	kept2, skipped2 := filterSnapStubInstalls(ways, "firefox", func(string) bool { return false })
	if len(skipped2) != 0 || len(kept2) != len(ways) {
		t.Fatalf("nothing may be skipped: kept=%v skipped=%v", kept2, skipped2)
	}
}

// On a machine whose apt cache carries the snap-stub firefox package, the
// detector says so (skipped elsewhere).
func TestSnapStubPackageOnThisMachine(t *testing.T) {
	if !toolAvailable("apt-cache") {
		t.Skip("apt-cache is not installed")
	}
	out, err := exec.Command("apt-cache", "show", "firefox").Output()
	if err != nil || len(out) == 0 {
		t.Skip("no firefox package in the apt cache")
	}
	if got, want := snapStubPackage("firefox"), strings.Contains(strings.ToLower(string(out)), "snapd"); got != want {
		t.Fatalf("snapStubPackage(firefox) = %v, apt-cache says snapd: %v", got, want)
	}
}

// The program's own release archive is preferred over the distribution's
// package of it: "open a browser" on a machine whose firefox package is only
// a snap wrapper installs from the archive alone. It used to run
// `apt-get install -y firefox` (the wrapper: a minute of apt, no browser),
// then the archive on top of it.
func TestInstallWaysPreferTheArchive(t *testing.T) {
	t.Setenv("PATH", t.TempDir()) // nothing installed: the install ways are listed
	forgetCommandWorks()
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s})
	res := &Resolution{ConceptID: "app.firefox", ActOn: "app.firefox", ActionID: "act.install", ConceptName: "Firefox"}
	var installs []string
	for _, c := range r.commandsFor(res, Plan{Command: true}) {
		if strings.Contains(c, "{installer}") {
			installs = append(installs, c)
		}
	}
	if len(installs) < 2 {
		t.Fatalf("install ways = %v, want the archive and the package install", installs)
	}
	got := preferArchiveInstalls(installs)
	if !strings.Contains(got[0], "firefox-latest-ssl") {
		t.Fatalf("first install way = %q, want the program's own release archive", got[0])
	}
	if !installCommandForPackage(got[len(got)-1]) {
		t.Fatalf("last install way = %q, want the distribution package as the fallback", got[len(got)-1])
	}
	// The order within each kind is kept.
	if len(got) != len(installs) {
		t.Fatalf("preferArchiveInstalls dropped a way: %v -> %v", installs, got)
	}
}
