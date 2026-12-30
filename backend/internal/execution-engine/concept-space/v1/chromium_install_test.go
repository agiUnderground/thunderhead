package conceptspace

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// Chromium's install ways depend on the distribution family and install the
// real Chromium browser (never Google Chrome, never Ubuntu's chromium-browser
// snap wrapper): the official Chromium build (Chrome for Testing, a zip of
// Google's own Chromium) on the Debian family, the real chromium package on
// Fedora, Arch and openSUSE.
func TestChromiumInstallWaysPerDistro(t *testing.T) {
	t.Setenv("PATH", t.TempDir()) // nothing installed on this machine
	forgetCommandWorks()
	old := hostDistroFamily
	defer func() { hostDistroFamily = old }()
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s})
	res := &Resolution{ConceptID: "app.chromium", ActOn: "app.chromium", ActionID: "act.install", ConceptName: "Chromium"}
	waysFor := func(target, fam string) []string {
		hostDistroFamily = func() string { return fam }
		rs := *res
		rs.ConceptID, rs.ActOn = target, target
		ways, _ := r.installWays(target, &rs)
		return ways
	}

	// Ubuntu: the official Chromium build (chromium-browser-snapshots) with
	// its runtime libraries — never Google Chrome and never the
	// chromium-browser snap wrapper.
	ubu := waysFor("app.chromium", "distro.ubuntu")
	if len(ubu) == 0 {
		t.Fatal("no chromium install way on Ubuntu")
	}
	if !strings.Contains(ubu[0], "chromium-browser-snapshots") || !strings.Contains(ubu[0], "chrome-linux.zip") {
		t.Fatalf("ubuntu first install way = %q, want the official Chromium build (chromium-browser-snapshots)", ubu[0])
	}
	if !strings.Contains(ubu[0], "libnss3") || !strings.Contains(ubu[0], "libgbm1") {
		t.Fatalf("ubuntu chromium install = %q, want the Chromium runtime libraries installed", ubu[0])
	}
	for _, w := range ubu {
		if strings.Contains(w, "chromium-browser") && !strings.Contains(w, "chromium-browser-snapshots") {
			t.Fatalf("the snap wrapper way must not be offered: %q", w)
		}
		if strings.Contains(w, "dl.google.com/linux/direct/google-chrome") {
			t.Fatalf("Google Chrome must not be installed for a Chromium request: %q", w)
		}
		if strings.Contains(w, "dnf") || strings.Contains(w, "pacman") || strings.Contains(w, "zypper") {
			t.Fatalf("another family's way is listed on Ubuntu: %q", w)
		}
	}
	// Debian: the real distribution chromium package (not the Chrome build).
	deb := waysFor("app.chromium", "distro.debian")
	if len(deb) == 0 || !strings.Contains(deb[0], "install -y --no-install-recommends chromium") {
		t.Fatalf("debian first install way = %v, want the real chromium package", deb)
	}
	for _, w := range deb {
		if strings.Contains(w, "google-chrome") || strings.Contains(w, "chromium-browser-snapshots") {
			t.Fatalf("Debian installs its own chromium package, got: %q", w)
		}
	}
	// Fedora: dnf's real chromium package.
	fed := waysFor("app.chromium", "distro.fedora")
	if len(fed) == 0 || !strings.Contains(fed[0], "install -y chromium") || strings.Contains(fed[0], "google-chrome") {
		t.Fatalf("fedora install ways = %v, want the chromium package first", fed)
	}
	// Arch: pacman -S --noconfirm chromium.
	arch := waysFor("app.chromium", "distro.arch")
	if len(arch) == 0 || !strings.Contains(arch[0], "-S --noconfirm chromium") {
		t.Fatalf("arch install ways = %v", arch)
	}
	// openSUSE: zypper's real chromium package.
	suse := waysFor("app.chromium", "distro.opensuse")
	if len(suse) == 0 || !strings.Contains(suse[0], "install -y chromium") || !strings.Contains(suse[0], "non-interactive") {
		t.Fatalf("opensuse install ways = %v", suse)
	}
	// An unknown distribution still gets the official Chromium build.
	unk := waysFor("app.chromium", "")
	found := false
	for _, w := range unk {
		if strings.Contains(w, "chromium-browser-snapshots") {
			found = true
		}
	}
	if !found {
		t.Fatalf("unknown distro install ways = %v, want the official Chromium build kept", unk)
	}
	// /etc/os-release names the family (Ubuntu has its own, within Debian).
	for _, c := range []struct{ osRelease, want string }{
		{"ID=ubuntu\nID_LIKE=debian\nPRETTY_NAME=\"Ubuntu 26.04 LTS\"\n", "distro.ubuntu"},
		{"ID=linuxmint\nID_LIKE=ubuntu debian\n", "distro.ubuntu"},
		{"ID=debian\nVERSION_ID=\"12\"\n", "distro.debian"},
		{"ID=fedora\n", "distro.fedora"},
		{"ID=arch\nID_LIKE=arch\n", "distro.arch"},
		{"ID=opensuse-tumbleweed\nID_LIKE=opensuse suse\n", "distro.opensuse"},
		{"ID=alpine\n", ""},
	} {
		if got := distroFamilyFromOSRelease(c.osRelease); got != c.want {
			t.Errorf("distroFamilyFromOSRelease(%q) = %q, want %q", c.osRelease, got, c.want)
		}
	}
}

// Google Chrome is its own browser: its install ways install Chrome (the
// official .deb on the Debian family, the official .rpm on Fedora/openSUSE)
// and only a request that names Chrome gets them.
func TestChromeInstallWaysPerDistro(t *testing.T) {
	t.Setenv("PATH", t.TempDir())
	forgetCommandWorks()
	old := hostDistroFamily
	defer func() { hostDistroFamily = old }()
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s})
	waysFor := func(fam string) []string {
		hostDistroFamily = func() string { return fam }
		rs := &Resolution{ConceptID: "app.google-chrome", ActOn: "app.google-chrome", ActionID: "act.install", ConceptName: "Google Chrome"}
		ways, _ := r.installWays("app.google-chrome", rs)
		return ways
	}
	deb := waysFor("distro.debian")
	if len(deb) == 0 || !strings.Contains(deb[0], "dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb") {
		t.Fatalf("debian chrome install ways = %v, want the official Google Chrome .deb", deb)
	}
	// Ubuntu is Debian-family: the official Chrome .deb applies there too.
	ubu := waysFor("distro.ubuntu")
	if len(ubu) == 0 || !strings.Contains(ubu[0], "dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb") {
		t.Fatalf("ubuntu chrome install ways = %v, want the official Google Chrome .deb", ubu)
	}
	fed := waysFor("distro.fedora")
	if len(fed) == 0 || !strings.Contains(fed[0], "google-chrome-stable_current_x86_64.rpm") {
		t.Fatalf("fedora chrome install ways = %v, want the official Google Chrome .rpm", fed)
	}
	// The requests name the browser that is meant.
	g := SeedGraph()
	for _, c := range []struct{ req, want string }{
		{"install chromium", "app.chromium"}, {"open chromium", "app.chromium"},
		{"install chrome", "app.google-chrome"}, {"open chrome", "app.google-chrome"},
		{"install google chrome", "app.google-chrome"}, {"open google chrome", "app.google-chrome"},
	} {
		res := ResolveLocal(g, c.req)
		if res == nil || res.ConceptID != c.want {
			t.Fatalf("%q = %+v, want %s", c.req, res, c.want)
		}
	}
}

// "open chromium" when it is not installed plans the install first, then the
// open: the install step produces the program's command.
func TestOpenChromiumPlansInstallWhenMissing(t *testing.T) {
	// A package manager is on the machine, but no browser is installed.
	dir := t.TempDir()
	if err := os.WriteFile(filepath.Join(dir, "apt-get"), []byte("#!/bin/sh\nexit 0\n"), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink("/bin/sh", filepath.Join(dir, "sh")); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", dir)
	forgetCommandWorks()
	s := newTestSpace(t)
	g := s.Graph()
	res := ResolveLocal(g, "open chromium")
	if res == nil || res.ConceptID != "app.chromium" || res.ActionID != "act.open" {
		t.Fatalf("open chromium = %+v", res)
	}
	old := hostDistroFamily
	defer func() { hostDistroFamily = old }()
	hostDistroFamily = func() string { return "distro.debian" }
	r := NewRunner(RunnerDeps{Space: s})
	facts := r.planFacts(nil)
	path := r.planPath(res, facts)
	if len(path) == 0 {
		t.Fatal("no path planned from the current state to opening chromium")
	}
	if !strings.HasPrefix(path[0].request, "install") || !strings.Contains(path[0].produces, "command:app.chromium") {
		t.Fatalf("first step = %+v, want installing chromium (producing its command)", path[0])
	}
	// After the install step the goal itself is executable: the program's
	// command now exists.
	nf := r.apply(path[0].request, facts)
	if ok, missing := r.goalExecutable(res, nf); !ok {
		t.Fatalf("open chromium is still not executable after the install step: %s", missing)
	}
}

// The Chromium policy file is valid JSON and hardens the browser like
// Firefox's: DuckDuckGo default with suggestions off, no AI, no telemetry,
// no sponsored content, no new-tab widgets, no tracking, restore last
// session; and the command writes it where both Chromium and Chrome read it.
func TestChromiumPrivacyPolicies(t *testing.T) {
	var pol map[string]any
	if err := json.Unmarshal([]byte(chromiumPrivacyPolicies), &pol); err != nil {
		t.Fatalf("chromium privacy policies are not valid JSON: %v", err)
	}
	want := map[string]any{
		"DefaultSearchProviderName":               "DuckDuckGo",
		"SearchSuggestEnabled":                    false,
		"MetricsReportingEnabled":                 false,
		"URLKeyedAnonymizedDataCollectionEnabled": false,
		"FeedbackSurveysEnabled":                  false,
		"SpellCheckServiceEnabled":                false,
		"BrowserSignin":                           float64(0),
		"SigninAllowed":                           false,
		"SyncDisabled":                            true,
		"PromotionalTabsEnabled":                  false,
		"PrivacySandboxPromptEnabled":             false,
		"PrivacySandboxAdTopicsEnabled":           false,
		"PrivacySandboxSiteEnabledAdsEnabled":     false,
		"PrivacySandboxAdMeasurementEnabled":      false,
		"GenAiDefaultSettings":                    float64(2),
		"HelpMeWriteSettings":                     float64(2),
		"NetworkPredictionOptions":                float64(2),
		"RestoreOnStartup":                        float64(1),
		"NTPContentSuggestionsEnabled":            false,
		"NTPCardsVisible":                         false,
		"NTPCustomBackgroundEnabled":              false,
		"ShowAppsShortcutInBookmarkBar":           false,
		"BookmarkBarEnabled":                      false,
		"DefaultBrowserSettingEnabled":            false,
		"BlockThirdPartyCookies":                  true,
		"ChromeVariations":                        float64(2),
		"EnableMediaRouter":                       false,
		"PasswordLeakDetectionEnabled":            false,
		"SafeBrowsingExtendedReportingEnabled":    false,
		"DefaultGeolocationSetting":               float64(2),
		"DefaultNotificationsSetting":             float64(2),
	}
	for k, v := range want {
		got, ok := pol[k]
		if !ok {
			t.Errorf("policy %s is missing", k)
			continue
		}
		if got != v {
			t.Errorf("policy %s = %v, want %v", k, got, v)
		}
	}
	if !strings.Contains(chromiumPrivacyCmd, "/etc/chromium/policies/managed") || !strings.Contains(chromiumPrivacyCmd, "/etc/opt/chrome/policies/managed") {
		t.Fatalf("chromium privacy command = %q, want both policy directories", chromiumPrivacyCmd)
	}
	// The graph carries the policy way for both Chromium and Google Chrome,
	// run by protectPrivacy (the command writes /etc/chromium and
	// /etc/opt/chrome, which Chrome reads).
	g := SeedGraph()
	for _, target := range []string{"app.chromium", "app.google-chrome"} {
		found := false
		for _, e := range g.Out(target, RelDoneBy) {
			if e.MetaString("action") == "act.protect-privacy" && e.MetaString("content") == chromiumPrivacyPolicies && e.MetaString("cmd") == chromiumPrivacyCmd {
				found = true
			}
		}
		if !found {
			t.Fatalf("%s has no act.protect-privacy way carrying the hardened policy", target)
		}
	}
}

// Running as root (a container) a Chromium/Chrome browser needs --no-sandbox
// to start at all; the launch command adds it only then, and only for the
// Chromium-family browsers.
func TestRootBrowserLaunchAddsNoSandbox(t *testing.T) {
	old := runningAsRoot
	defer func() { runningAsRoot = old }()
	runningAsRoot = func() bool { return false }
	if got := rootBrowserFlags("chromium"); got != "chromium" {
		t.Fatalf("not root: %q, want the plain command", got)
	}
	runningAsRoot = func() bool { return true }
	for _, c := range []struct{ in, want string }{
		{"chromium", "chromium --no-sandbox --test-type"},
		{"google-chrome", "google-chrome --no-sandbox --test-type"},
		{"chromium --incognito", "chromium --incognito --no-sandbox --test-type"},
		{"chromium --no-sandbox", "chromium --no-sandbox"},
		{"chromium --test-type", "chromium --test-type --no-sandbox"},
		{"firefox", "firefox"},
		{"nautilus", "nautilus"},
	} {
		if got := rootBrowserFlags(c.in); got != c.want {
			t.Errorf("rootBrowserFlags(%q) = %q, want %q", c.in, got, c.want)
		}
	}
}
