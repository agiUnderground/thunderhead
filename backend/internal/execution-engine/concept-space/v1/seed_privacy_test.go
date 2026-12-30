package conceptspace

import (
	"encoding/json"
	"strings"
	"testing"
)

// The Firefox policy is one JSON document: it must parse cleanly, its prefs
// must be ones Firefox's Preferences policy accepts, and crash-report
// submission must be off on every path (pending/unsubmitted reports, tab
// crashes, hang reports, on-demand reports, Reporting API crashes and TLS
// error reports).
func TestFirefoxPrivacyPolicyCrashReports(t *testing.T) {
	var doc struct {
		Policies struct {
			Preferences map[string]struct {
				Value  any    `json:"Value"`
				Status string `json:"Status"`
			} `json:"Preferences"`
		} `json:"policies"`
	}
	if err := json.Unmarshal([]byte(firefoxPrivacyPolicies), &doc); err != nil {
		t.Fatalf("firefoxPrivacyPolicies is not valid JSON: %v", err)
	}

	want := map[string]any{
		"browser.crashReports.unsubmittedCheck.enabled":     false,
		"browser.crashReports.unsubmittedCheck.autoSubmit2": false,
		"browser.crashReports.requestedNeverShowAgain":      true,
		"browser.crashReports.onDemand":                     false,
		"browser.tabs.crashReporting.sendReport":            false,
		"browser.tabs.crashReporting.includeURL":            false,
		"dom.ipc.reportProcessHangs":                        false,
		"dom.reporting.crash.enabled":                       false,
		"security.ssl.errorReporting.enabled":               false,
	}
	for name, value := range want {
		pref, ok := doc.Policies.Preferences[name]
		if !ok {
			t.Errorf("%s missing from the Firefox policy", name)
			continue
		}
		if pref.Value != value {
			t.Errorf("%s = %v, want %v", name, pref.Value, value)
		}
		if pref.Status != "locked" {
			t.Errorf("%s status = %q, want locked", name, pref.Status)
		}
	}

	// Firefox's Preferences policy refuses prefs outside these prefixes (and
	// refuses security prefs outside its own allowlist); a refused pref is a
	// policy error in about:policies and never takes effect.
	allowed := []string{"browser.", "datareporting.policy.", "dom.", "extensions.", "network."}
	allowedSecurity := map[string]bool{"security.ssl.errorReporting.enabled": true}
	for name := range doc.Policies.Preferences {
		if strings.HasPrefix(name, "security.") {
			if !allowedSecurity[name] {
				t.Errorf("%s is not in Firefox's Preferences policy allowlist", name)
			}
			continue
		}
		ok := false
		for _, prefix := range allowed {
			if strings.HasPrefix(name, prefix) {
				ok = true
				break
			}
		}
		if !ok {
			t.Errorf("%s is outside Firefox's Preferences policy prefixes", name)
		}
	}
}
