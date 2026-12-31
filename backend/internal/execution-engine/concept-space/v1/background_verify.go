package conceptspace

import (
	"context"
	"strings"
)

// screenCoveredShare is the share of the screen covered by application
// windows: when nearly all of it is, the desktop's own pixels cannot show a
// background color that was set.
func screenCoveredShare(obs *Observation) float64 {
	if obs == nil || obs.W <= 0 || obs.H <= 0 {
		return 0
	}
	var wins []Rect
	for _, w := range x11WindowsOf(obs) {
		if w.Minimized || !w.app() {
			continue
		}
		r := w.rect().Clamp(obs.W, obs.H)
		if r.W() > 0 && r.H() > 0 {
			wins = append(wins, r)
		}
	}
	if len(wins) == 0 {
		return 0
	}
	const grid = 12
	covered, total := 0, 0
	for gy := 0; gy < grid; gy++ {
		for gx := 0; gx < grid; gx++ {
			x := (gx*2 + 1) * obs.W / (grid * 2)
			y := (gy*2 + 1) * obs.H / (grid * 2)
			total++
			for _, r := range wins {
				if r.ContainsPoint(x, y) {
					covered++
					break
				}
			}
		}
	}
	if total == 0 {
		return 0
	}
	return float64(covered) / float64(total)
}

// backgroundSettingShows reports whether the desktop's own settings hold the
// background color wantHex: Xfce's xfconf backdrop (color1, or the flat
// image of the color whose path names it) or GNOME's primary-color. It is
// how a changed background is confirmed when the desktop is covered by
// windows and its pixels are not on screen.
func (r *Runner) backgroundSettingShows(ctx context.Context, wantHex string) bool {
	want := strings.ToLower(strings.TrimSpace(wantHex))
	if len(want) != 7 || !strings.HasPrefix(want, "#") {
		return false
	}
	rd, ok := r.raw.(interface {
		Read(ctx context.Context, command string) (string, error)
	})
	if !ok {
		return false
	}
	var out string
	for _, command := range []string{
		"xfconf-query -c xfce4-desktop -l -v 2>/dev/null | grep -iE 'color1|last-image'",
		"gsettings get org.gnome.desktop.background primary-color 2>/dev/null",
	} {
		if s, err := rd.Read(ctx, command); err == nil {
			out += strings.ToLower(s)
		}
	}
	return strings.Contains(out, want) || strings.Contains(out, strings.TrimPrefix(want, "#"))
}

// rememberBackgroundColor records the background color confirmed from the
// desktop's settings, so a question about it answers with what was set even
// while the desktop is covered by windows.
func (r *Runner) rememberBackgroundColor(hex string) {
	hex = strings.ToLower(strings.TrimSpace(hex))
	if len(hex) != 7 || !strings.HasPrefix(hex, "#") {
		return
	}
	r.s.Memory().SetFactMeta("background.color", "background", hex, 0.9, "setting", 0, RevisionMeta{
		Cause: "observed", Source: "setting", Confidence: 0.85,
		Reason: "desktop background color set: " + hex,
	})
}
