package conceptspace

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

// stagePolicyFile writes a program's policy document to a temporary file
// (the engine's part of the job: the text of the settings); the terminal
// command the person sees only copies it into place.
func stagePolicyFile(content string) (string, error) {
	f, err := os.CreateTemp("", "thunderhead-policy-*.json")
	if err != nil {
		return "", err
	}
	name := f.Name()
	if _, err := f.WriteString(content); err != nil {
		f.Close()
		os.Remove(name)
		return "", err
	}
	if err := f.Close(); err != nil {
		os.Remove(name)
		return "", err
	}
	_ = os.Chmod(name, 0644)
	return name, nil
}

// protectPrivacy turns off what a program sends home before it is used: the
// concept space knows what a program collects (telemetry, AI features) and
// the program's own way to stop it (its policies). The engine values privacy
// by default, so this runs after an install and before a program that
// collects data is opened; only a request that asks to work in the
// background skips the visible terminal (see behindTheScenes).
func (r *Runner) protectPrivacy(ctx context.Context, actOn string) {
	g := r.s.graph
	if g == nil || actOn == "" {
		return
	}
	var collects []string
	for _, e := range g.Out(actOn, RelCollects) {
		if c, ok := g.Get(e.To); ok && c.Name != "" {
			collects = append(collects, strings.ToLower(c.Name))
		} else {
			collects = append(collects, shortName(e.To))
		}
	}
	if len(collects) == 0 {
		return // the program is known to send nothing home
	}
	key := "privacy:" + actOn
	if f, ok := r.s.Memory().GetFact(key); ok {
		if done, _ := f.Value.(bool); done && privacyPolicyPresent(actOn) {
			return // already hardened (the policy file is in place)
		}
	}
	name := actOn
	if c, ok := g.Get(actOn); ok && c.Name != "" {
		name = c.Name
	}
	for _, e := range g.Out(actOn, RelDoneBy) {
		if e.MetaString("action") != "act.protect-privacy" {
			continue
		}
		cmd := e.MetaString("cmd")
		if cmd == "" {
			continue
		}
		// A policy the way carries as content is staged as a file (what a
		// person would write in an editor); the visible terminal command
		// only installs it where the program reads it.
		if content := e.MetaString("content"); content != "" && strings.Contains(cmd, "{policy}") {
			path, err := stagePolicyFile(content)
			if err != nil {
				r.event("judge", actOn, "privacy", fmt.Sprintf("could not prepare the privacy policy of the %s: %v", name, err))
				return
			}
			defer os.Remove(path)
			cmd = strings.ReplaceAll(cmd, "{policy}", path)
		}
		r.event("judge", actOn, "privacy", fmt.Sprintf("privacy: the %s collects %s — turning it off before it is used", name, strings.Join(collects, ", ")))
		r.subtask(3, fmt.Sprintf("Protect privacy: turn off telemetry and AI features of %s", name), true, nil)
		if err := r.runInstall(ctx, cmd, "protecting the privacy of "+name, nil); err != nil {
			r.event("judge", actOn, "privacy", fmt.Sprintf("could not turn off what the %s collects: %v", name, err))
			r.subtask(3, fmt.Sprintf("Privacy of %s could not be set: %v", name, err), false, nil)
			return
		}
		// The policy file written must read back from where the program looks
		// for it: a command that ran is not proof the AI/telemetry settings
		// are in place.
		if file, ok := policyWritten(cmd); ok {
			r.s.Memory().SetFact(key, actOn, true, 0.95, "action", 0)
			r.event("met", actOn, "privacy", fmt.Sprintf("privacy: %s holds the policy turning off %s of the %s", file, strings.Join(collects, ", "), name))
			r.subtask(3, fmt.Sprintf("Privacy protected: telemetry and AI features of %s are off (policy %s verified)", name, file), false, nil)
		} else {
			r.event("judge", actOn, "privacy", fmt.Sprintf("the policy command ran but no policy file could be read back for the %s: privacy is not confirmed", name))
			r.subtask(3, fmt.Sprintf("Privacy of %s could not be verified", name), false, nil)
		}
		return
	}
}


// privacyPolicyPresent reports whether one of the policy files the privacy
// ways write is on disk.
func privacyPolicyPresent(actOn string) bool {
	for _, p := range []string{
		"/etc/chromium/policies/managed/thunderhead-privacy.json",
		"/etc/opt/chrome/policies/managed/thunderhead-privacy.json",
		"/opt/firefox/distribution/policies.json",
		"/etc/firefox/policies/policies.json",
	} {
		if st, err := os.Stat(p); err == nil && st.Size() > 0 {
			return true
		}
	}
	return false
}

// policyWritten reads back the policy file the command installed (the files
// under /etc or /opt it names, never the staged temporary file) and reports
// the one that holds the AI/telemetry settings.
func policyWritten(cmd string) (string, bool) {
	for _, f := range strings.Fields(cmd) {
		f = strings.Trim(f, `"'`)
		if !strings.HasSuffix(f, ".json") || strings.HasPrefix(filepath.Base(f), "thunderhead-policy-") {
			continue
		}
		b, err := os.ReadFile(f)
		if err != nil || len(b) == 0 {
			continue
		}
		s := string(b)
		if strings.Contains(s, `"GenAiDefaultSettings":2`) || strings.Contains(s, `"AIControls"`) {
			return f, true
		}
	}
	return "", false
}
