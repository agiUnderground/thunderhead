package conceptspace

import (
	"context"
	"fmt"
	"regexp"
	"strings"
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
