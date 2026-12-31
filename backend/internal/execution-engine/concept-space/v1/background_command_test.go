package conceptspace

import (
	"strings"
	"testing"
)

// The Xfce backdrop command starts with "for d in $(xfconf-query …) /backdrop/…":
// the words after "in" are the loop's values (a path, not a program), so the
// command's binary is the xfconf-query the loop runs. It is installed, so the
// way that also sets the connected monitor's backdrop must stay the first one
// tried (it was dropped as "not installed" and the plain variant, which
// creates no backdrop on a fresh desktop, ran instead).
func TestBackgroundCommandBinarySkipsForList(t *testing.T) {
	g := SeedGraph()
	for _, e := range g.Out("desktop.wallpaper", RelDoneBy) {
		cmd := e.MetaString("cmd")
		bin := commandBinary(cmd)
		if strings.HasPrefix(bin, "/") {
			t.Errorf("commandBinary(%q) = %q: a for-list value is not the binary", clipText(cmd, 80), bin)
		}
		if strings.Contains(cmd, "xfconf-query") && bin != "xfconf-query" {
			t.Errorf("commandBinary(%q) = %q, want xfconf-query", clipText(cmd, 80), bin)
		}
	}
}

// Changing the desktop background's color on Xfce tries the command that
// creates the connected monitor's backdrop first.
func TestBackgroundColorTriesConnectedMonitorCommandFirst(t *testing.T) {
	t.Setenv("XDG_CURRENT_DESKTOP", "XFCE")
	t.Setenv("DESKTOP_SESSION", "")
	t.Setenv("XDG_SESSION_DESKTOP", "")
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "change the desktop background color to pink"})
	res := ResolveLocal(s.graph, "change the desktop background color to pink")
	if res == nil {
		t.Fatal("did not resolve")
	}
	plans := r.usablePlans(r.s.Plans(res.ActionID, res.ConceptID), res, res.ActOn)
	for _, p := range plans {
		if p.Primitive != "act.run" || !p.Command {
			continue
		}
		cmds := r.commandsFor(res, p)
		if len(cmds) == 0 {
			continue
		}
		if !strings.Contains(cmds[0], "mon=$(xrandr") {
			t.Fatalf("first background command = %q, want the connected monitor variant", clipText(cmds[0], 120))
		}
		return
	}
	t.Fatal("no background command way")
}
