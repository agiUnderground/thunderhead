package conceptspace

import (
	"context"
	"fmt"
	"regexp"
	"strings"
	"time"
)

// desktopVisibleIn reports whether any of the desktop surface shows on the
// screen: the wallpaper between the windows. Nil observation is not visible.
func desktopVisibleIn(obs *Observation) bool {
	if obs == nil || obs.W <= 0 {
		return false
	}
	for _, l := range obs.Layers().Layers {
		if l.Kind == LayerDesktop && l.VisibleArea > 0 {
			return true
		}
	}
	return false
}

// backgroundSettingReadsBack confirms a background color the pixels cannot
// show — a maximized window covers the desktop — by reading the setting the
// host command wrote back from the desktop's own configuration (xfconf,
// gsettings). It is only used when the desktop is not visible at all: where
// the desktop can be seen, its pixels decide. why says what stopped it when
// it could not confirm (for the episode timeline).
func (r *Runner) backgroundSettingReadsBack(ctx context.Context, obs *Observation, res *Resolution, e *ExpectationState) (bool, string) {
	if e == nil || e.WantColor == "" || res == nil {
		return false, ""
	}
	if !isBackgroundThing(r.s.graph, res.ConceptID) && !isBackgroundThing(r.s.graph, res.ActOn) {
		return false, ""
	}
	if r.plan.Primitive != "act.run" {
		return false, "the way is not a command"
	}
	if desktopVisibleIn(obs) {
		return false, "the desktop shows on screen: its pixels decide"
	}
	if host, _ := r.plan.Params["host"].(bool); !host {
		return false, "the command is not a host command"
	}
	tpl, _ := r.plan.Params["cmd"].(string)
	if tpl == "" {
		return false, "no command to read back"
	}
	cmd, err := r.fillCommand(res, tpl)
	if err != nil {
		return false, ""
	}
	read, ok := settingReadbackCommand(cmd, e.WantColor)
	if !ok {
		return false, "no setting readback known for: " + clipText(cmd, 80)
	}
	// The actuator under the stepping guard: reading a setting is not a step
	// on the screen (the guard wraps the actuator with only the action methods).
	type reader interface {
		Read(context.Context, string) (string, error)
	}
	rd, ok := r.raw.(reader)
	if !ok {
		rd, ok = r.deps.Actuator.(reader)
	}
	if !ok {
		return false, "the actuator cannot read a command's output"
	}
	out, err := rd.Read(ctx, read)
	if err != nil {
		return false, "readback failed: " + err.Error()
	}
	if strings.Contains(strings.ToLower(out), strings.ToLower(strings.TrimPrefix(e.WantColor, "#"))) {
		return true, fmt.Sprintf("the desktop is covered by windows; the setting reads back %s (%s)", strings.TrimSpace(out), read)
	}
	return false, fmt.Sprintf("the setting reads %q, not %s", strings.TrimSpace(out), e.WantColor)
}

var (
	xfconfSetRe  = regexp.MustCompile(`xfconf-query\s+-c\s+(\S+)\s+-p\s+(\S+)\s+(?:--create\s+)?-s\s+('[^']*'|"[^"]*"|\S+)`)
	gsettingsSet = regexp.MustCompile(`gsettings\s+set\s+(\S+)\s+(\S+)\s+('[^']*'|"[^"]*"|\S+)`)
)

// settingReadbackCommand derives the command that reads a setting back from
// the host command that wrote the color: an xfconf-query set becomes the same
// query without its -s value (with the shell set-up before it kept, so a
// per-monitor variable still expands), and a gsettings set becomes its get.
func settingReadbackCommand(cmd, wantHex string) (string, bool) {
	want := strings.ToLower(strings.TrimSpace(wantHex))
	bare := strings.TrimPrefix(want, "#")
	if bare == "" {
		return "", false
	}
	// The value written may be the color itself ("#ff8000") or the flat
	// image of it the desktop sets as its wallpaper (".../colorff8000.png").
	same := func(v string) bool {
		v = strings.ToLower(strings.Trim(strings.TrimSpace(v), "'\""))
		return v == want || strings.Contains(v, bare)
	}
	if loc := xfconfSetRe.FindAllStringSubmatchIndex(cmd, -1); loc != nil {
		for _, m := range loc {
			if !same(cmd[m[6]:m[7]]) {
				continue
			}
			return cmd[:m[0]] + "xfconf-query -c " + cmd[m[2]:m[3]] + " -p " + cmd[m[4]:m[5]], true
		}
	}
	for _, m := range gsettingsSet.FindAllStringSubmatch(cmd, -1) {
		if same(m[3]) {
			return "gsettings get " + m[1] + " " + m[2], true
		}
	}
	return "", false
}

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


// ---- Uncovering the desktop for a background change ------------------------
//
// "change background to red" while windows cover the desktop cannot be
// verified from the pixels — and a setting that reads back the color is not
// proof the desktop shows it (the command may have written a property the
// wallpaper does not use). A person first minimizes the windows lying over
// the desktop (show desktop), then sets the color and sees it. So the
// covering windows are minimized before the background command runs, the
// color is verified on the desktop's own pixels afterwards, and the windows
// are shown again when the task ends.

// coveringWindowIDs lists the application windows on screen now (the current
// workspace's, not minimized, in the way of the desktop).
func coveringWindowIDs(obs *Observation) []uint32 {
	var out []uint32
	if obs == nil {
		return nil
	}
	cur, _ := x11Desktops(obs)
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.Width <= 0 || w.Height <= 0 {
			continue
		}
		if cur >= 0 && w.Desktop >= 0 && w.Desktop != cur {
			continue
		}
		out = append(out, w.ID)
	}
	return out
}

// uncoverDesktopForBackground minimizes the windows covering the desktop
// before a background color command runs, so the change can be seen and
// verified on the screen itself. The window ids are kept to show them again
// when the task ends.
func (r *Runner) uncoverDesktopForBackground(ctx context.Context) {
	if r == nil || r.deps.Actuator == nil || r.deps.Windows == nil || ctx.Err() != nil {
		return
	}
	obs := r.observe(ctx, false)
	if obs == nil {
		return
	}
	ids := coveringWindowIDs(obs)
	if len(ids) == 0 {
		return
	}
	r.event("act", "desktop", "x11.windows", fmt.Sprintf("the desktop is covered by %d window(s): minimize them first so the background change can be seen and verified", len(ids)))
	r.subtask(3, fmt.Sprintf("Uncover the desktop: minimize %d window(s) covering it", len(ids)), true, nil)
	for _, id := range ids {
		_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("xdotool windowminimize %d 2>/dev/null || wmctrl -i -r 0x%x -b add,hidden 2>/dev/null", id, id))
		r.bgHidden = append(r.bgHidden, id)
	}
	// Wait a moment for the windows to be gone and the desktop to show.
	deadline := time.Now().Add(scaledDur(2 * time.Second))
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 150*time.Millisecond)
		if o := r.observe(ctx, false); o == nil || desktopVisibleIn(o) || screenCoveredShare(o) < 0.2 {
			break
		}
	}
}

// restoreBackgroundWindows shows again the windows minimized to change the
// background, as a person brings their windows back after changing it.
func (r *Runner) restoreBackgroundWindows(ctx context.Context) {
	if r == nil || len(r.bgHidden) == 0 {
		return
	}
	act := r.raw
	if act == nil {
		act = r.deps.Actuator
	}
	ids := r.bgHidden
	r.bgHidden = nil
	if act == nil || ctx.Err() != nil {
		return
	}
	for _, id := range ids {
		_ = act.RunSync(ctx, fmt.Sprintf("wmctrl -i -a 0x%x 2>/dev/null || xdotool windowmap %d 2>/dev/null || xdotool windowactivate %d 2>/dev/null", id, id, id))
	}
	r.event("act", "desktop", "x11.windows", fmt.Sprintf("the %d window(s) minimized to change the background are shown again", len(ids)))
}
