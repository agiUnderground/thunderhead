package conceptspace

import (
	"strings"
	"testing"
)

// A command way is described to the user with the command it really runs,
// never with its template's placeholders: "go to freebsd.org" used to finish
// with "open website by run a command ({browser} {url}), website confirmed
// after …" in the task detail.
func TestFillPlanCommandDescribesTheFilledCommand(t *testing.T) {
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "go to kernel.org"})
	res := ResolveLocal(s.Graph(), "go to kernel.org")
	if res == nil {
		t.Fatal("go to kernel.org did not resolve")
	}
	plan := Plan{Goal: "act.open", Primitive: "act.run", Command: true,
		Params: map[string]any{"cmd": "{browser} {url}", "host": true}}
	cmd, err := r.fillPlanCommand(res, &plan)
	if err != nil {
		t.Fatalf("fillPlanCommand: %v", err)
	}
	if strings.Contains(cmd, "{") {
		t.Fatalf("the filled command still has a placeholder: %q", cmd)
	}
	got := r.describePlan(plan)
	if strings.Contains(got, "{url}") || strings.Contains(got, "{browser}") {
		t.Fatalf("the way is described with its template: %q", got)
	}
	if !strings.Contains(got, "kernel.org") {
		t.Fatalf("describePlan = %q, want the site's address", got)
	}
	if !strings.Contains(got, cmd) {
		t.Fatalf("describePlan = %q, want the filled command %q", got, cmd)
	}
	// A plan with no cmd param at all is left alone.
	other := Plan{Goal: "act.open", Primitive: "act.run", Params: map[string]any{}}
	if _, err := r.fillPlanCommand(res, &other); err != nil {
		t.Fatalf("fillPlanCommand with no template: %v", err)
	}
	if _, ok := other.Params["cmd"]; ok {
		t.Fatalf("a plan with no cmd got one: %v", other.Params)
	}
}
