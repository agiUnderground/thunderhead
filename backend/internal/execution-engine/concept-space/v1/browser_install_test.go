package conceptspace

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
)

// freshToolsOnPath puts only sh and the named tools (plus the extra
// name→binary links) on PATH: a computer without any browser installed. The
// machine the tests run on has Firefox and Chromium, so the test must not
// see them.
func freshToolsOnPath(t *testing.T, keep ...string) string {
	t.Helper()
	dir := t.TempDir()
	for _, name := range append([]string{"sh"}, keep...) {
		src := name
		if i := strings.IndexByte(name, '='); i > 0 {
			src = name[i+1:]
			name = name[:i]
		}
		p, err := exec.LookPath(src)
		if err != nil {
			if _, serr := os.Stat(src); serr != nil {
				t.Skipf("no %s on this machine to put on the fresh PATH", src)
			}
			p = src
		}
		if err := os.Symlink(p, filepath.Join(dir, name)); err != nil {
			t.Fatal(err)
		}
	}
	t.Setenv("PATH", dir)
	// The machine's own desktop entries (a browser installed here) are not
	// this fresh computer's: point the XDG scan at an empty directory.
	home := t.TempDir()
	t.Setenv("HOME", home)
	old := xdgAppDirs
	xdgAppDirs = []string{filepath.Join(home, "applications")}
	t.Cleanup(func() { xdgAppDirs = old; forgetCommandWorks() })
	forgetCommandWorks()
	return dir
}

// Opening a site on a computer with no browser installed cannot run the
// browser command: the path is to install a web browser first (the browser's
// own release archive or its package), and then the site opens in it.
func TestSiteOnFreshComputerInstallsBrowserFirst(t *testing.T) {
	freshToolsOnPath(t, "apt-get")
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "go to https://duckduckgo.com/?q=what+is+vlc"})
	res := ResolveLocal(s.Graph(), "go to https://duckduckgo.com/?q=what+is+vlc")
	if res == nil || res.ActOn != "web.site" || res.ActionID != "act.open" {
		t.Fatalf("resolution = %+v, want opening the site", res)
	}
	if r.anyCommandInstalled("desktop.web-browser") {
		t.Fatal("a fresh PATH with no browser must count as no browser installed")
	}
	facts := r.planFacts(nil)
	if ok, miss := r.goalExecutable(res, facts); ok {
		t.Fatalf("goalExecutable = true (%q) on a computer with no browser", miss)
	}
	// The site's command way says what it lacks: a web browser.
	var sitePlan Plan
	for _, p := range s.Plans(res.ActionID, res.ActOn) {
		if p.Primitive == "act.run" && p.Command {
			sitePlan = p
		}
	}
	if sitePlan.Primitive == "" {
		t.Fatal("no command way to open the site")
	}
	if miss := r.planRequirement(res, sitePlan, facts); miss != "desktop.web-browser" {
		t.Fatalf("planRequirement(site command way) = %q, want the web browser missing", miss)
	}
	path := r.planPath(res, facts)
	if len(path) == 0 {
		t.Fatalf("no path to open a site on a computer without a browser")
	}
	req := strings.ToLower(path[0].request)
	if !strings.Contains(req, "install") || !strings.Contains(req, "browser") {
		t.Fatalf("path[0] = %q, want installing a web browser first (path: %v)", path[0].request, path)
	}
	// The browser kind is realized by a browser of its own (the archive or
	// the package), not by a generic launcher.
	if sub := r.realizeKind("desktop.web-browser"); sub == "" || sub == "desktop.web-browser" {
		t.Fatalf("realizeKind(web browser) = %q, want a real browser program", sub)
	}
}

// With a browser installed the site opens directly: no install step is
// planned and the way is executable.
func TestSiteWithBrowserInstalledNeedsNoInstall(t *testing.T) {
	freshToolsOnPath(t, "apt-get", "firefox=/bin/true")
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "go to https://duckduckgo.com/?q=what+is+vlc"})
	res := ResolveLocal(s.Graph(), "go to https://duckduckgo.com/?q=what+is+vlc")
	if res == nil {
		t.Fatal("no resolution for the site")
	}
	if !r.anyCommandInstalled("desktop.web-browser") {
		t.Fatal("a browser on PATH must count as installed")
	}
	facts := r.planFacts(nil)
	if ok, miss := r.goalExecutable(res, facts); !ok {
		t.Fatalf("goalExecutable = false (%q) with a browser installed", miss)
	}
	if path := r.planPath(res, facts); len(path) != 0 {
		t.Fatalf("path = %v, want none with a browser installed", path)
	}
}

// An install command is written for the package manager that will run it:
// apt installs without the recommended packages (half the packages for GIMP:
// 42 instead of 84; 119 instead of 216 for VLC) and non-interactively; dnf
// and zypper get their own "no weak dependencies" flags. A way that already
// names its choice is left as written.
func TestFasterInstallCommand(t *testing.T) {
	cases := []struct {
		tool, in, want string
	}{
		{"apt-get", "{installer} install -y {name}", "DEBIAN_FRONTEND=noninteractive apt-get install --no-install-recommends -y {name}"},
		{"apt", "{installer} install -y {name}", "DEBIAN_FRONTEND=noninteractive apt install --no-install-recommends -y {name}"},
		{"apt-get", "DEBIAN_FRONTEND=noninteractive {installer} install -y --no-install-recommends chromium", "DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends chromium"},
		{"apt-get", "{installer} update", "apt-get update"},
		{"dnf", "{installer} install -y {name}", "dnf install --setopt=install_weak_deps=False -y {name}"},
		{"zypper", "{installer} install -y {name}", "zypper install --no-recommends -y {name}"},
	}
	for _, c := range cases {
		if got := fasterInstallCommand(c.tool, c.in); got != c.want {
			t.Errorf("fasterInstallCommand(%q, %q) = %q, want %q", c.tool, c.in, got, c.want)
		}
	}
	// The generic program install way, filled in for the package manager on
	// this machine: apt-get without recommends, named package, one terminal.
	if tool := pickTool([]string{"apt-get", "apt", "dnf", "yum", "pacman", "zypper"}); tool != "" {
		s := newTestSpace(t)
		r := NewRunner(RunnerDeps{Space: s})
		res := &Resolution{ConceptID: "app.gimp", ActOn: "app.gimp", ActionID: "act.install", ConceptName: "GIMP"}
		got, err := r.fillCommand(res, "{installer} install -y {name}")
		if err != nil {
			t.Fatalf("fillCommand: %v", err)
		}
		if !strings.Contains(got, tool) || !strings.Contains(got, "gimp") {
			t.Fatalf("fillCommand = %q, want %s installing gimp", got, tool)
		}
		if (tool == "apt-get" || tool == "apt") && (!strings.Contains(got, "--no-install-recommends") || !strings.Contains(got, "DEBIAN_FRONTEND=noninteractive")) {
			t.Fatalf("fillCommand = %q, want an apt install without recommends and non-interactive", got)
		}
		if strings.Count(got, "--no-install-recommends") > 1 {
			t.Fatalf("fillCommand = %q: the flag was added twice", got)
		}
	}
}

// The package named in an install command is the program's package (the
// binary it is started with: galculator), not its display name ("Calculator"):
// the installer template is filled with the package even after the package
// manager has taken the place of {installer} and the flags were added.
func TestInstallCommandNamesThePackage(t *testing.T) {
	if tool := pickTool([]string{"apt-get", "apt", "dnf", "yum", "pacman", "zypper"}); tool == "" {
		t.Skip("no package manager on this machine")
	}
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s})
	n := 0
	for _, id := range []string{"app.calculator", "app.system-monitor", "app.gimp", "app.vlc", "app.text-editor"} {
		c, ok := s.Graph().Get(id)
		if !ok || !s.Graph().IsA(id, "program") {
			continue
		}
		pkg := launchPackage(r, id)
		if pkg == "" {
			continue
		}
		n++
		res := &Resolution{ConceptID: id, ActOn: id, ActionID: "act.install", ConceptName: c.Name}
		got, err := r.fillCommand(res, "{installer} install -y {name}")
		if err != nil {
			t.Fatalf("fillCommand(%s): %v", id, err)
		}
		if !strings.HasSuffix(strings.TrimSpace(got), " "+pkg) && !strings.HasSuffix(strings.TrimSpace(got), " '"+pkg+"'") {
			t.Errorf("fillCommand(%s) = %q, want the package %q at the end (not the display name %q)", id, got, pkg, c.Name)
		}
		if strings.Contains(got, c.Name) && strings.ToLower(c.Name) != pkg {
			t.Errorf("fillCommand(%s) = %q names the display name %q instead of the package", id, got, c.Name)
		}
	}
	if n == 0 {
		t.Fatal("no program with an install way to check")
	}
}

// Opening an address prefers an installed browser's own binary over the
// desktop's generic opener: xdg-open cannot know a browser installed from its
// own release archive (a Chromium snapshot in /usr/local/bin has no .desktop
// entry) and on Xfce falls back to www-browser ("Failed to execute child
// process www-browser").
func TestBrowserCommandPrefersTheBrowserBinary(t *testing.T) {
	freshToolsOnPath(t, "xdg-open=/bin/true", "chromium=/bin/true")
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s})
	res := &Resolution{ConceptID: "web.site", ActOn: "web.site", ActionID: "act.open", ConceptName: "website",
		Params: map[string]any{"url": "https://duckduckgo.com/?q=what+is+vlc", "domain": "duckduckgo.com"}}
	got, err := r.fillCommand(res, "{browser} {url}")
	if err != nil {
		t.Fatalf("fillCommand: %v", err)
	}
	if !strings.HasPrefix(got, "chromium ") || !strings.Contains(got, "https://duckduckgo.com/?q=what+is+vlc") {
		t.Fatalf("fillCommand = %q, want the installed chromium opening the address (not xdg-open)", got)
	}
	if strings.Contains(got, "xdg-open") {
		t.Fatalf("fillCommand = %q, want chromium, not the generic xdg-open opener", got)
	}
	// With no browser installed the generic opener is the last resort.
	freshToolsOnPath(t, "xdg-open=/bin/true")
	if got, err := r.fillCommand(res, "{browser} {url}"); err != nil || !strings.HasPrefix(got, "xdg-open ") {
		t.Fatalf("fillCommand with only xdg-open = %q, %v; want the generic opener", got, err)
	}
	freshToolsOnPath(t)
	if _, err := r.fillCommand(res, "{browser} {url}"); err == nil {
		t.Fatal("fillCommand with no browser and no xdg-open must fail honestly")
	}
}
