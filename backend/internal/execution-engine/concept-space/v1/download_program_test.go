package conceptspace

import (
	"context"
	"image"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// dlActuator is a fake actuator whose shell commands can be answered by the
// test (the "package manager" writing a .deb into Downloads).
type dlActuator struct {
	fakeActuator
	onRunSync func(cmd string) error
}

func (a *dlActuator) Run(ctx context.Context, command string) error {
	a.commands = append(a.commands, command)
	if a.onRunSync != nil {
		return a.onRunSync(command)
	}
	return nil
}

func (a *dlActuator) RunSync(ctx context.Context, command string) error {
	a.commands = append(a.commands, command)
	if a.onRunSync != nil {
		return a.onRunSync(command)
	}
	return nil
}

// ---- Planning: a program can be downloaded, not only a page link -------------

func TestDownloadProgramResolutionAndPlans(t *testing.T) {
	g := SeedGraph()
	res := ResolveLocal(g, "download gimp installer")
	if res == nil || res.ConceptID != "app.gimp" || res.ActionID != "act.download" {
		t.Fatalf("download gimp installer → %+v", res)
	}
	s := newTestSpace(t)
	plans := s.Plans("act.download", "app.gimp")
	if len(plans) == 0 {
		t.Fatal("no way to download a program (only page links had ways)")
	}
	var runWay, clickWay bool
	for _, p := range plans {
		if p.Scope != "program" {
			continue
		}
		if p.Primitive == "act.run" {
			runWay = true
		}
		if p.Primitive == "act.click" {
			clickWay = true
		}
	}
	if !runWay {
		t.Errorf("no package-manager (act.run) way for a program: %+v", plans)
	}
	if !clickWay {
		t.Errorf("no official-site (act.click) way for a program: %+v", plans)
	}
	// The page-link download way is still there.
	linkPlans := s.Plans("act.download", "web.page.link")
	if len(linkPlans) == 0 || linkPlans[0].Primitive != "act.click" {
		t.Fatalf("page link download way lost: %+v", linkPlans)
	}
}

// ---- Package manager: tool per distribution, commands, index check ----------

func TestPickDownloadTool(t *testing.T) {
	has := func(tools ...string) func(string) bool {
		return func(t string) bool {
			for _, x := range tools {
				if x == t {
					return true
				}
			}
			return false
		}
	}
	cases := []struct {
		id, like string
		tools    []string
		want     string
	}{
		{"ubuntu", "debian", []string{"apt-get", "dnf"}, "apt-get"},
		{"debian", "debian", []string{"apt-get"}, "apt-get"},
		{"fedora", "", []string{"dnf", "apt-get"}, "dnf"},
		{"arch", "", []string{"pacman"}, "pacman"},
		{"manjaro", "arch", []string{"pacman"}, "pacman"},
		{"opensuse-leap", "opensuse suse", []string{"zypper"}, "zypper"},
		{"ubuntu", "debian", []string{"dnf"}, "dnf"},  // apt missing: any installed one
		{"nixos", "", []string{"apt-get"}, "apt-get"}, // unknown family: any installed one
		{"nixos", "", nil, ""},                        // nothing installed
	}
	for _, c := range cases {
		if got := pickDownloadTool(c.id, c.like, has(c.tools...)); got != c.want {
			t.Errorf("pickDownloadTool(%q,%q,%v) = %q, want %q", c.id, c.like, c.tools, got, c.want)
		}
	}
}

func TestPackageDownloadCommands(t *testing.T) {
	dir := "/home/user/Downloads"
	cases := []struct{ tool, pkg, want string }{
		{"apt-get", "gimp", "cd '/home/user/Downloads' && apt-get download 'gimp'"},
		{"dnf", "gimp", "cd '/home/user/Downloads' && dnf download 'gimp'"},
		{"pacman", "gimp", "cd '/home/user/Downloads' && pacman -Sw --noconfirm 'gimp'"},
		{"zypper", "gimp", "cd '/home/user/Downloads' && zypper --non-interactive download 'gimp'"},
		{"unknown", "gimp", ""},
		{"apt-get", "", "cd '/home/user/Downloads' && apt-get download ''"},
	}
	for _, c := range cases {
		got := packageDownloadCommand(c.tool, c.pkg, dir)
		if c.pkg == "" {
			if got != "" {
				t.Errorf("empty package must give no command: %q", got)
			}
			continue
		}
		if got != c.want {
			t.Errorf("packageDownloadCommand(%q,%q) = %q, want %q", c.tool, c.pkg, got, c.want)
		}
	}
	// None of the commands installs the package.
	for _, tool := range []string{"apt-get", "dnf", "pacman", "zypper"} {
		cmd := packageDownloadCommand(tool, "gimp", dir)
		if strings.Contains(cmd, " install") {
			t.Errorf("%s command installs instead of downloading: %q", tool, cmd)
		}
	}
}

func TestAptCacheShowHasPackage(t *testing.T) {
	show := "Package: gimp\nVersion: 3.2.2-1\nArchitecture: amd64\n\nPackage: gimp-data\nVersion: 3.2.2-1\n"
	if !aptCacheShowHasPackage(show, "gimp") {
		t.Error("gimp not found in apt-cache show output")
	}
	if aptCacheShowHasPackage(show, "firefox") {
		t.Error("firefox reported present")
	}
	if aptCacheShowHasPackage("Package: gimp-data\nVersion: 1\n", "gimp") {
		t.Error("gimp-data must not count as gimp")
	}
	if aptCacheShowHasPackage("", "gimp") {
		t.Error("empty output must not match")
	}
}

// ---- Official website validation (Wikipedia + domain matching) ---------------

func TestDomainIsOfficial(t *testing.T) {
	cases := []struct {
		candidate, official string
		want                bool
	}{
		{"www.gimp.org", "gimp.org", true},
		{"gimp.org", "gimp.org", true},
		{"https://www.gimp.org/downloads/", "https://gimp.org", true},
		{"download.mozilla.org", "mozilla.org", true},
		{"gimp-download.com", "gimp.org", false},
		{"gimp.org.evil.com", "gimp.org", false},
		{"notgimp.org", "gimp.org", false},
		{"gimp.org", "example.com", false},
		{"", "gimp.org", false},
	}
	for _, c := range cases {
		if got := domainIsOfficial(c.candidate, c.official); got != c.want {
			t.Errorf("domainIsOfficial(%q,%q) = %v, want %v", c.candidate, c.official, got, c.want)
		}
	}
}

func TestOfficialWebsiteFromWikipediaAnswers(t *testing.T) {
	props := []byte(`{"query":{"pages":{"12628":{"pageid":12628,"title":"GIMP","pageprops":{"wikibase_item":"Q8038"}}}}}`)
	if got := wikibaseItemOf(props); got != "Q8038" {
		t.Fatalf("wikibase item = %q, want Q8038", got)
	}
	entity := []byte(`{"entities":{"Q8038":{"claims":{"P856":[{"rank":"normal","mainsnak":{"datavalue":{"type":"string","value":"https://www.gimp.org/"}}},{"rank":"preferred","mainsnak":{"datavalue":{"type":"string","value":"https://gimp.org"}}}],"P1324":[{"rank":"normal","mainsnak":{"datavalue":{"value":"https://gitlab.gnome.org/GNOME/gimp"}}}]}}}}`)
	if got := wikidataOfficialWebsite(entity, "Q8038"); got != "https://gimp.org" {
		t.Fatalf("wikidata official website = %q, want https://gimp.org", got)
	}
	parse := []byte(`{"parse":{"externallinks":["https://www.gimp.org/news/","https://docs.gimp.org/2.10/","https://gitlab.gnome.org/GNOME/gimp","https://en.wikipedia.org/wiki/GIMP","https://web.archive.org/web/1/https://gimp.org"]}}`)
	links := parseExternallinks(parse)
	if len(links) != 5 {
		t.Fatalf("externallinks = %v", links)
	}
	if got := pickOfficialFromExtlinks("GIMP", links); got != "https://gimp.org" {
		t.Fatalf("official from external links = %q, want https://gimp.org", got)
	}
	// A lookalike domain among the links is not the official one.
	lookalike := []string{"https://gimp-download.com/", "https://www.gimp.org/", "https://www.gimp.org/docs/"}
	if got := pickOfficialFromExtlinks("GIMP", lookalike); got != "https://gimp.org" {
		t.Fatalf("official from links with lookalike = %q, want https://gimp.org", got)
	}
}

// ---- Architecture: the download link for this computer -----------------------

func TestArchDownloadLinkSelection(t *testing.T) {
	ev := func(word, line string, file bool) *Evidence {
		return &Evidence{ConceptID: "web.page.link", ProberID: "pixel.page-text", Conf: 0.85,
			Details: map[string]any{"word": word, "text": word, "line": line, "file": file}}
	}
	evs := []*Evidence{
		ev("Download", "Download GIMP 3.2.8 for Windows (x64)", false),
		ev("Download", "Download GIMP 3.2.8 for macOS (dmg)", false),
		ev("gimp-3.2.8.tar.xz", "Download gimp-3.2.8.tar.xz (linux amd64) gitlab.gnome.org", true),
		ev("gimp-3.2.8-aarch64.tar.xz", "Download gimp-3.2.8-aarch64.tar.xz for Linux arm64", true),
	}
	if got := pickArchDownloadLink(evs, "amd64"); got == nil || got.DetailString("word") != "gimp-3.2.8.tar.xz" {
		t.Fatalf("amd64 pick = %v, want gimp-3.2.8.tar.xz", got)
	}
	if got := pickArchDownloadLink(evs, "arm64"); got == nil || got.DetailString("word") != "gimp-3.2.8-aarch64.tar.xz" {
		t.Fatalf("arm64 pick = %v, want gimp-3.2.8-aarch64.tar.xz", got)
	}
	// Only Windows/macOS links: nothing is picked for a Linux machine.
	winOnly := []*Evidence{
		ev("Download", "Download GIMP for Windows (x64)", false),
		ev("Download", "Download GIMP for macOS (dmg)", false),
	}
	if got := pickArchDownloadLink(winOnly, "amd64"); got != nil {
		t.Fatalf("picked %q on a Windows/macOS-only page", got.DetailString("word"))
	}
	// The arch keywords are the ones download pages use.
	if k := strings.Join(archKeywords("amd64"), ","); !strings.Contains(k, "x86_64") || !strings.Contains(k, "amd64") {
		t.Errorf("amd64 keywords = %s", k)
	}
	if k := strings.Join(archKeywords("arm64"), ","); !strings.Contains(k, "aarch64") || !strings.Contains(k, "arm64") {
		t.Errorf("arm64 keywords = %s", k)
	}
}

// ---- The download command path: a package fetched into Downloads -------------

func TestDownloadProgramViaPackageManager(t *testing.T) {
	if _, err := exec.LookPath("apt-get"); err != nil {
		t.Skip("apt-get not installed")
	}
	if out, err := exec.Command("apt-cache", "show", "gimp").Output(); err != nil || !strings.Contains(string(out), "Package: gimp") {
		t.Skip("apt index does not know gimp")
	}
	home := t.TempDir()
	t.Setenv("HOME", home)
	dl := filepath.Join(home, "Downloads")
	if err := os.MkdirAll(dl, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	var ran []string
	act := &dlActuator{
		onRunSync: func(cmd string) error {
			ran = append(ran, cmd)
			// the package manager puts the .deb in Downloads
			if strings.Contains(cmd, "apt-get download 'gimp'") {
				return os.WriteFile(filepath.Join(dl, "gimp_3.2.2-1_amd64.deb"), []byte("!<arch>\ndeb"), 0o644)
			}
			return nil
		},
	}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "dl-1", Request: "download gimp installer", Reporter: rep,
		Actuator: act, NoSentinel: true, BehindTheScenes: true,
		Capture: func(ctx context.Context) (image.Image, error) { return newSynthScreen(1920, 1080).img, nil },
		MaxTime: 10 * time.Second, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond,
	})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if len(ran) == 0 || !strings.Contains(ran[0], "apt-get download 'gimp'") {
		t.Fatalf("the package was not downloaded with apt-get download: %v (typed %v)", ran, act.commands)
	}
	// With the lists present the download is tried directly: no apt-get update.
	for _, c := range ran {
		if strings.Contains(c, "update") {
			t.Fatalf("the package index was updated although the lists were there: %v", ran)
		}
	}
	if strings.Contains(ran[0], "install") {
		t.Fatalf("the package was installed, not only downloaded: %q", ran[0])
	}
	wantFile := filepath.Join(dl, "gimp_3.2.2-1_amd64.deb")
	if f, ok := s.Memory().GetFact("last.downloaded"); !ok || f.Value != wantFile {
		t.Fatalf("last.downloaded = %+v (ok=%v), want %s", f, ok, wantFile)
	}
	if !strings.Contains(rep.detail, "downloaded") || !strings.Contains(rep.detail, "gimp") || !strings.Contains(rep.detail, wantFile) {
		t.Fatalf("detail = %q, want the downloaded file named", rep.detail)
	}
}

func TestNewDownloadFile(t *testing.T) {
	dir := t.TempDir()
	_ = os.WriteFile(filepath.Join(dir, "old.deb"), []byte("old"), 0o644)
	_ = os.WriteFile(filepath.Join(dir, "gimp_3.deb.part"), []byte("part"), 0o644)
	_ = os.WriteFile(filepath.Join(dir, "empty"), nil, 0o644)
	before := downloadFiles(dir)
	if got := newDownloadFile(dir, before, "gimp"); got != "" {
		t.Fatalf("nothing finished yet, got %q", got)
	}
	_ = os.WriteFile(filepath.Join(dir, "gimp_3.2_amd64.deb"), []byte("deb"), 0o644)
	if got := newDownloadFile(dir, before, "gimp"); got != filepath.Join(dir, "gimp_3.2_amd64.deb") {
		t.Fatalf("newDownloadFile = %q", got)
	}
}

// ---- The package index: direct download first, a bounded update only when
// the lists are empty -----------------------------------------------------------

func TestDownloadProgramPackageEmptyIndexBoundedUpdate(t *testing.T) {
	if _, err := exec.LookPath("apt-get"); err != nil {
		t.Skip("apt-get not installed")
	}
	home := t.TempDir()
	t.Setenv("HOME", home)
	dl := filepath.Join(home, "Downloads")
	if err := os.MkdirAll(dl, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	probe := &fakeReporter{}
	probeR := NewRunner(RunnerDeps{Space: s, TaskID: "probe", Reporter: probe, Actuator: &fakeActuator{}, NoSentinel: true})
	pkg := probeR.packageNameFor("app.vscode")
	if pkg == "" {
		t.Fatal("no package name for app.vscode")
	}
	if out, err := exec.Command("apt-cache", "show", pkg).Output(); err == nil && strings.Contains(string(out), "Package: "+pkg) {
		t.Skipf("%s is in the host's package index; cannot simulate an empty index", pkg)
	}
	// The package lists are empty (a fresh container).
	oldPresent := packageIndexPresentFn
	packageIndexPresentFn = func(string) bool { return false }
	defer func() { packageIndexPresentFn = oldPresent }()

	var commands []string
	var updateHadDeadline bool
	d := newFakeFSDesktop(t, home)
	d.onRunSync = func(cmd string, ctx context.Context) error {
		commands = append(commands, cmd)
		switch {
		case strings.Contains(cmd, "apt-get update"):
			_, updateHadDeadline = ctx.Deadline()
			return nil
		case strings.Contains(cmd, "apt-get download"):
			return os.WriteFile(filepath.Join(dl, pkg+"_1.0_amd64.deb"), []byte("!<arch>\ndeb"), 0o644)
		}
		return nil
	}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "dl-empty", Request: "download vscode", Reporter: rep,
		Actuator: d.actuator(), NoSentinel: true, BehindTheScenes: true,
		Capture: func(ctx context.Context) (image.Image, error) { return newSynthScreen(1920, 1080).img, nil },
		MaxTime: 10 * time.Second, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond,
	})
	var notes []string
	did, err := r.downloadProgramPackage(context.Background(), "app.vscode", "VS Code", &notes)
	if err != nil || !did {
		t.Fatalf("downloadProgramPackage = %v, %v (notes %v)", did, err, notes)
	}
	// The order: the index was refreshed (bounded), then the package fetched.
	idxUpdate, pkgDl := -1, -1
	for i, c := range commands {
		if strings.Contains(c, "apt-get update") && idxUpdate < 0 {
			idxUpdate = i
		}
		if strings.Contains(c, "apt-get download") && pkgDl < 0 {
			pkgDl = i
		}
	}
	if idxUpdate < 0 || pkgDl < 0 || idxUpdate > pkgDl {
		t.Fatalf("commands = %v, want a bounded index refresh before the download", commands)
	}
	if !updateHadDeadline {
		t.Fatalf("apt-get update ran without a time budget: %v", commands)
	}
	if f, ok := s.Memory().GetFact("last.downloaded"); !ok || !strings.HasSuffix(f.Value.(string), pkg+"_1.0_amd64.deb") {
		t.Fatalf("last.downloaded = %+v (ok=%v)", f, ok)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
}

func TestUpdatePackageIndexBoundedTimesOut(t *testing.T) {
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, t.TempDir())
	var hadDeadline bool
	d.onRunSync = func(cmd string, ctx context.Context) error {
		_, hadDeadline = ctx.Deadline()
		<-ctx.Done() // a slow mirror: never finishes in time
		return ctx.Err()
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "upd", Request: "update", Reporter: &fakeReporter{}, Actuator: d.actuator(), NoSentinel: true})
	start := time.Now()
	if r.updatePackageIndexBounded(context.Background(), 200*time.Millisecond) {
		t.Fatal("a blocked index update reported success")
	}
	if took := time.Since(start); took > 3*time.Second {
		t.Fatalf("the bounded index update took %s (budget 200ms)", took)
	}
	if !hadDeadline {
		t.Fatal("the update command ran without a context deadline")
	}
	// It ran on the host (not typed into a terminal).
	if len(d.typed) != 0 || len(d.commands) == 0 {
		t.Fatalf("update commands = %v typed = %v", d.commands, d.typed)
	}
}

// Downloading with a terminal that runs python3 (not a shell) and no fresh
// terminal to be had: the command runs on the host instead, and nothing is
// typed into the python REPL or onto the desktop.
func TestDownloadProgramFallsBackToHostWithReplTerminal(t *testing.T) {
	if _, err := exec.LookPath("apt-get"); err != nil {
		t.Skip("apt-get not installed")
	}
	if out, err := exec.Command("apt-cache", "show", "gimp").Output(); err != nil || !strings.Contains(string(out), "Package: gimp") {
		t.Skip("apt index does not know gimp")
	}
	home := t.TempDir()
	t.Setenv("HOME", home)
	dl := filepath.Join(home, "Downloads")
	if err := os.MkdirAll(dl, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	pythonReplTerminal(d)
	oldTerm := d.term
	d.failTerminalRun = true // no fresh shell terminal can be opened
	d.onRunSync = func(cmd string, ctx context.Context) error {
		if strings.Contains(cmd, "apt-get download 'gimp'") {
			return os.WriteFile(filepath.Join(dl, "gimp_3.2.2-1_amd64.deb"), []byte("!<arch>\ndeb"), 0o644)
		}
		return nil
	}
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "dl-repl", Request: "download gimp installer", Reporter: rep,
		Actuator: d.actuator(), NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows: func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		Cursor:  func() (image.Point, bool) { return image.Point{960, 540}, true },
		MaxTime: 120 * time.Second, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond,
	})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if len(oldTerm.typed) != 0 {
		t.Fatalf("the command was typed into the python3 terminal: %q", oldTerm.typed)
	}
	ranDownload := false
	for _, c := range d.commands {
		if strings.Contains(c, "apt-get download 'gimp'") {
			ranDownload = true
		}
	}
	if !ranDownload {
		t.Fatalf("the download was not run on the host: %v", d.commands)
	}
	if f, ok := s.Memory().GetFact("last.downloaded"); !ok {
		t.Fatalf("last.downloaded not set (%s)", rep.detail)
	} else if !strings.HasSuffix(f.Value.(string), "gimp_3.2.2-1_amd64.deb") {
		t.Fatalf("last.downloaded = %v", f.Value)
	}
}

// Re-downloading the same package: apt-get download keeps the archive's own
// timestamp, so the file looks unchanged — the package file in Downloads is
// still the thing asked for and the task completes.
func TestDownloadProgramPackageAcceptsAlreadyDownloadedFile(t *testing.T) {
	if _, err := exec.LookPath("apt-get"); err != nil {
		t.Skip("apt-get not installed")
	}
	if out, err := exec.Command("apt-cache", "show", "gimp").Output(); err != nil || !strings.Contains(string(out), "Package: gimp") {
		t.Skip("apt index does not know gimp")
	}
	home := t.TempDir()
	t.Setenv("HOME", home)
	dl := filepath.Join(home, "Downloads")
	if err := os.MkdirAll(dl, 0o755); err != nil {
		t.Fatal(err)
	}
	existing := filepath.Join(dl, "gimp_3.2.2-1_amd64.deb")
	if err := os.WriteFile(existing, []byte("!<arch>\ndeb"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.onRunSync = func(cmd string, ctx context.Context) error { return nil } // the download "rewrites" nothing
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "dl-again", Request: "download gimp installer", Reporter: rep,
		Actuator: d.actuator(), NoSentinel: true, BehindTheScenes: true,
		Capture: func(ctx context.Context) (image.Image, error) { return newSynthScreen(1920, 1080).img, nil },
		MaxTime: 10 * time.Second, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond,
	})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if f, ok := s.Memory().GetFact("last.downloaded"); !ok || f.Value != existing {
		t.Fatalf("last.downloaded = %+v (ok=%v), want %s", f, ok, existing)
	}
}
