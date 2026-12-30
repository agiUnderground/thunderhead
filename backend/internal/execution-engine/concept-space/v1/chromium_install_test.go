package conceptspace

import (
	"encoding/json"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// Chromium's install ways depend on the distribution family: Ubuntu's
// chromium-browser package is only a snap wrapper (no browser at all in a
// container), so the Debian family installs the official Google Chrome .deb;
// Fedora, Arch and openSUSE install their own real chromium package.
func TestChromiumInstallWaysPerDistro(t *testing.T) {
	t.Setenv("PATH", t.TempDir()) // nothing installed on this machine
	forgetCommandWorks()
	old := hostDistroFamily
	defer func() { hostDistroFamily = old }()
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s})
	res := &Resolution{ConceptID: "app.chromium", ActOn: "app.chromium", ActionID: "act.install", ConceptName: "Chromium"}
	waysFor := func(fam string) []string {
		hostDistroFamily = func() string { return fam }
		ways, _ := r.installWays("app.chromium", res)
		return ways
	}

	// Debian / Ubuntu: the official Google Chrome build (.deb), never the
	// chromium-browser snap wrapper.
	deb := waysFor("distro.debian")
	if len(deb) == 0 {
		t.Fatal("no install way on the Debian family")
	}
	if !strings.Contains(deb[0], "dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb") {
		t.Fatalf("debian/ubuntu first install way = %q, want the official Google Chrome .deb", deb[0])
	}
	for _, w := range deb {
		if strings.Contains(w, "chromium-browser") {
			t.Fatalf("the snap wrapper way must not be offered: %q", w)
		}
		if strings.Contains(w, "dnf") || strings.Contains(w, "pacman") || strings.Contains(w, "zypper") {
			t.Fatalf("another family's way is listed on Debian: %q", w)
		}
	}
	// Fedora: dnf's real chromium package.
	fed := waysFor("distro.fedora")
	if len(fed) == 0 || !strings.Contains(fed[0], "install -y chromium") || strings.Contains(fed[0], "google-chrome") {
		t.Fatalf("fedora install ways = %v, want the chromium package first", fed)
	}
	// Arch: pacman -S --noconfirm chromium.
	arch := waysFor("distro.arch")
	if len(arch) == 0 || !strings.Contains(arch[0], "-S --noconfirm chromium") {
		t.Fatalf("arch install ways = %v", arch)
	}
	// openSUSE: zypper's real chromium package.
	suse := waysFor("distro.opensuse")
	if len(suse) == 0 || !strings.Contains(suse[0], "install -y chromium") || !strings.Contains(suse[0], "non-interactive") {
		t.Fatalf("opensuse install ways = %v", suse)
	}
	// An unknown distribution still gets the official build (nothing is
	// skipped when the family cannot be told).
	unk := waysFor("")
	found := false
	for _, w := range unk {
		if strings.Contains(w, "google-chrome-stable_current_amd64.deb") {
			found = true
		}
	}
	if !found {
		t.Fatalf("unknown distro install ways = %v, want the official .deb kept", unk)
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
	// The graph carries the policy way for app.chromium, run by protectPrivacy.
	g := SeedGraph()
	found := false
	for _, e := range g.Out("app.chromium", RelDoneBy) {
		if e.MetaString("action") == "act.protect-privacy" && e.MetaString("content") == chromiumPrivacyPolicies && e.MetaString("cmd") == chromiumPrivacyCmd {
			found = true
		}
	}
	if !found {
		t.Fatal("app.chromium has no act.protect-privacy way carrying the hardened policy")
	}
}
