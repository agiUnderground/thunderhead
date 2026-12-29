// concept-space-resolve prints how the concept space maps request(s) to a
// target concept, an action and parameters, without touching the screen:
//
//	go run ./cmd/concept-space-resolve "close the window" "close all windows"
//	WHOLE="open a calc and press 4 + 4" go run ./cmd/concept-space-resolve "open calc"   # alias routed by the whole task
package main

import (
	"flag"
	"fmt"
	"os"
	"strings"

	conceptspace "thunderhead/internal/execution-engine/concept-space/v1"
)

var (
	plans     = os.Getenv("PLANS") != ""
	semantics = os.Getenv("SEMANTICS") != ""
)

func main() {
	s, err := conceptspace.Open(":memory:", "xfce4")
	if err != nil {
		fmt.Fprintln(os.Stderr, "open concept space:", err)
		os.Exit(1)
	}
	// CHAIN=<concept id>: print what the concept is made of, down the tree
	// (has-part, then is-a and the prober/validator relations at each level).
	if root := os.Getenv("CHAIN"); root != "" {
		printChain(s.Graph(), root, 0, map[string]bool{})
	}
	// PLAN=<request>: plan from the current state to the desired state and
	// print the path (needs the display).
	flag.Parse()
	if req := os.Getenv("PLAN"); req != "" && len(flag.Args()) == 0 {
		sp, _ := conceptspace.Open(":memory:", "xfce4")
		res := conceptspace.ResolveLocal(sp.Graph(), req)
		if res == nil {
			fmt.Printf("%q -> nil\n", req)
			return
		}
		fmt.Printf("path: %v\n", conceptspace.PlanPathFor(sp, req, conceptspace.HostCapture, conceptspace.HostWindows))
		return
	}
	prev := os.Getenv("PREV")
	for _, text := range os.Args[1:] {
		if prev != "" {
			if eff, ok := conceptspace.CompleteFollowup(s.Graph(), text, prev); ok {
				fmt.Printf("%q --follow-up--> %q\n", text, eff)
				text = eff
			} else {
				fmt.Printf("%q --not a follow-up-->\n", text)
			}
		}
		res := conceptspace.ResolveLocalCtx(s.Graph(), text, conceptspace.ResolveContext{Whole: os.Getenv("WHOLE")})
		if res == nil {
			fmt.Printf("%q -> nil\n", text)
			if semantics {
				printSemantics(conceptspace.ParseSemantics(s.Graph(), text))
			}
			continue
		}
		fmt.Printf("%q -> %s (%s) / %s (%s) actOn=%s p=%.2f params=%v question=%v\n  %s\n", text, res.ConceptID, res.ConceptName, res.ActionID, res.ActionName, res.ActOn, res.Confidence, res.Params, res.Question, res.Reason)
		if plans {
			for i, p := range s.Plans(res.ActionID, res.ActOn) {
				fmt.Printf("  way %d: goal=%s via=%s prim=%s target=%s scope=%s part=%v p=%.2f params=%v\n", i+1, p.Goal, p.Via, p.Primitive, p.Target, p.Scope, p.Part, p.P, p.Params)
			}
		}
		if semantics {
			printSemantics(conceptspace.ParseSemantics(s.Graph(), text))
		}
		for _, cid := range res.Tokens {
			_ = cid
		}
	}
}

func printChain(g *conceptspace.Graph, id string, depth int, seen map[string]bool) {
	c, ok := g.Get(id)
	if !ok {
		fmt.Printf("%s%s: unknown\n", strings.Repeat("  ", depth), id)
		return
	}
	kind := ""
	if g.IsA(id, "desktop.press-button") {
		kind = " (a button)"
	}
	fmt.Printf("%s%s [%s]%s", strings.Repeat("  ", depth), c.Name, c.Kind, kind)
	if c.Entropy != nil {
		fmt.Printf("  ≈%.2f bits ±%.2f", c.Entropy.Typical, c.Entropy.Tolerance)
	}
	if len(c.Probers) > 0 {
		fmt.Printf("  probers: %s", strings.Join(c.Probers, ", "))
	}
	fmt.Println()
	if depth > 7 || seen[id] {
		return
	}
	seen[id] = true
	for _, rel := range []string{"has-part", "is-a", "shows", "probed-by", "validated-by", "measures"} {
		for _, e := range g.Out(id, rel) {
			if rel == "is-a" && depth > 0 {
				continue
			}
			fmt.Printf("%s  → %s", strings.Repeat("  ", depth), rel)
			if note := e.MetaString("note"); note != "" {
				fmt.Printf(" (%s)", note)
			}
			fmt.Println()
			printChain(g, e.To, depth+2, seen)
		}
	}
}

// printSemantics prints the semantic reading of a request: its kind, roles,
// references, stated goals/preferences/constraints, approximate appearance
// and the elements worth remembering.
func printSemantics(f *conceptspace.SemanticFrame) {
	if f == nil {
		return
	}
	fmt.Printf("  semantics: kind=%s importance=%.2f confidence=%.2f\n", f.Kind, f.Importance, f.Confidence)
	fmt.Printf("    roles: action=%q target=%q qty=%d name=%q path=%q query=%q text=%q key=%q where=%q dest=%q attr=%q value=%q source=%q with=%q time=%q condition=%q\n",
		f.Roles.Action, f.Roles.Target, f.Roles.Quantity, f.Roles.Name, f.Roles.Path, f.Roles.Query, f.Roles.Text, f.Roles.Key,
		f.Roles.Location, f.Roles.Destination, f.Roles.Attribute, f.Roles.Value, f.Roles.Source, f.Roles.Instrument, f.Roles.Time, f.Roles.Condition)
	for _, r := range f.Refs {
		fmt.Printf("    ref: %q kind=%s concept=%q hint=%q ordinal=%d target=%q\n", r.Text, r.Kind, r.ConceptID, r.Hint, r.Ordinal, r.Target)
	}
	for _, g := range f.Goals {
		fmt.Printf("    goal: %q kind=%s horizon=%s recurring=%v stated=%v priority=%.2f\n", g.Text, g.Kind, g.Horizon, g.Recurring, g.Stated, g.Priority)
	}
	for _, p := range f.Preferences {
		fmt.Printf("    preference: %q kind=%s value=%q over=%q\n", p.Text, p.Kind, p.Value, p.Alternative)
	}
	for _, c := range f.Constraints {
		fmt.Printf("    constraint: %q kind=%s action=%s concept=%s strict=%v\n", c.Text, c.Kind, c.ActionID, c.ConceptID, c.Strict)
	}
	if f.Remember != nil {
		fmt.Printf("    remember: %q permanent=%v goal=%v forgetting=%v\n", f.Remember.Value, f.Remember.Permanent, f.Remember.Goal, f.Remember.Forgetting)
	}
	if f.Feedback != nil {
		fmt.Printf("    feedback: %s strong=%v correction=%q\n", f.Feedback.Verdict, f.Feedback.Strong, f.Feedback.Correction)
	}
	if f.Visual != nil && !f.Visual.Empty() {
		fmt.Printf("    visual: %s\n", f.Visual.Summary())
	}
	for _, e := range f.Elements {
		fmt.Printf("    element: %-12s %.2f durable=%v %q\n", e.Role, e.Importance, e.Durable, e.Text)
	}
}
