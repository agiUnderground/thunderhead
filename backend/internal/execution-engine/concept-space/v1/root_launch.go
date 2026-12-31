package conceptspace

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"strings"
	"time"
)

// ---- A program that refuses to run as root -------------------------------
//
// Some programs exit at once under root: VLC's launcher prints "VLC is not
// supposed to be run as root. Sorry." and never opens a window. On a
// desktop that is root's (a container's, a kiosk's) every way of opening
// such a program then ends in nothing — the window never comes, and the
// open path tries its ways over its rounds for minutes before it gives up,
// with a message about menus that says nothing about the cause. The concept
// space knows the refusal (the text the program prints), the command that
// probes for it and the documented fix; the fix is applied once, in the
// visible terminal (the way a person would type it), before the program is
// opened — and when it does not take, the request fails at once with the
// reason instead of cycling through ways that cannot work.

// rootRefusalAction names the knowledge edge (a done-by edge of the program)
// that carries a root refusal: Meta "check" (the text it prints), "probe"
// (the command that shows it) and "cmd" (the fix).
const rootRefusalAction = "act.allow-root"

// seedRootRefusals records the programs known to refuse root.
func seedRootRefusals(g *Graph) {
	// VLC 3.x: the check is in the /usr/bin/vlc launcher (an effective-user
	// test); the documented way is to switch that call for the parent's
	// (geteuid -> getppid: the same length of a name in the binary).
	g.AddEdge("app.vlc", "command", RelDoneBy, 0.9, map[string]any{
		"action": rootRefusalAction,
		"check":  "not supposed to be run as root",
		"probe":  "vlc --version",
		"cmd":    "sed -i 's/geteuid/getppid/' /usr/bin/vlc",
		"note":   "VLC's launcher refuses to run as root; the documented fix switches its effective-user check for the parent's",
	})
}

// rootRefusal is a program's known refusal to run as root.
type rootRefusal struct {
	probe, check, fix string
}

// knownRootRefusal finds the refusal recorded for a program (its own, or the
// one of the kind it is).
func (r *Runner) knownRootRefusal(actOn string) (rootRefusal, bool) {
	if r.s == nil || r.s.graph == nil {
		return rootRefusal{}, false
	}
	for _, cid := range append([]string{actOn}, r.s.graph.Lineage(actOn)...) {
		for _, e := range r.s.graph.Out(cid, RelDoneBy) {
			if e.MetaString("action") != rootRefusalAction {
				continue
			}
			rr := rootRefusal{probe: e.MetaString("probe"), check: e.MetaString("check"), fix: e.MetaString("cmd")}
			if rr.fix == "" || rr.check == "" {
				continue
			}
			if rr.probe == "" {
				rr.probe = launchPackage(r, cid) + " --version"
			}
			return rr, true
		}
	}
	return rootRefusal{}, false
}

// programRefusesRoot runs a program's probe command and reports whether it
// printed its refusal; the second result is what it said (first line).
func programRefusesRoot(probe, check string) (bool, string) {
	if probe == "" || check == "" {
		return false, ""
	}
	ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
	defer cancel()
	out, _ := exec.CommandContext(ctx, "sh", "-c", probe+" 2>&1").Output()
	said := strings.TrimSpace(string(out))
	return strings.Contains(strings.ToLower(said), strings.ToLower(check)), firstLine(said)
}

// allowRootLaunch makes a program that refuses to run as root runnable
// before it is opened: the known fix, typed in the visible terminal once,
// confirmed by the probe. It reports "" when nothing stands in the way (not
// root, no refusal known, no refusal shown, or fixed), else the reason the
// program cannot be opened here.
func (r *Runner) allowRootLaunch(ctx context.Context, res *Resolution, actOn string) string {
	if os.Geteuid() != 0 || ctx.Err() != nil {
		return ""
	}
	rr, ok := r.knownRootRefusal(actOn)
	if !ok {
		return ""
	}
	name := res.ConceptName
	if c, ok := r.s.graph.Get(actOn); ok && c.Name != "" {
		name = c.Name
	}
	refused, said := programRefusesRoot(rr.probe, rr.check)
	if !refused {
		return ""
	}
	r.event("judge", actOn, "", fmt.Sprintf("%s refuses to run as root (\"%s\"): the known fix is applied first, in the terminal", name, said))
	r.s.Memory().RecordEvent("judge", actOn, name, fmt.Sprintf("%s refuses to run as root: %s — applying the fix", name, said), 0)
	r.subtask(3, fmt.Sprintf("Let %s run as root: %s", name, rr.fix), true, nil)
	if err := r.runInstall(ctx, rr.fix, "letting "+name+" run as root", nil); err != nil {
		why := fmt.Sprintf("%s is installed but refuses to start as root (%s); the known fix (%s) could not be applied: %v", name, said, rr.fix, err)
		r.event("missed", actOn, "", why)
		return why
	}
	if again, said2 := programRefusesRoot(rr.probe, rr.check); again {
		why := fmt.Sprintf("%s is installed but still refuses to start as root after the fix (%s): %s", name, rr.fix, said2)
		r.event("missed", actOn, "", why)
		return why
	}
	r.event("met", actOn, "", fmt.Sprintf("%s runs as root now (the fix took)", name))
	r.subtask(3, fmt.Sprintf("%s runs as root now", name), false, nil)
	return ""
}
