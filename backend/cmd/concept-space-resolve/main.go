// concept-space-resolve prints how the concept space maps request(s) to a
// target concept, an action and parameters, without touching the screen:
//
//	go run ./cmd/concept-space-resolve "close the window" "close all windows"
package main

import (
	"fmt"
	"os"

	conceptspace "useless-agent/internal/execution-engine/concept-space/v1"
)

var plans = os.Getenv("PLANS") != ""

func main() {
	s, err := conceptspace.Open(":memory:", "xfce4")
	if err != nil {
		fmt.Fprintln(os.Stderr, "open concept space:", err)
		os.Exit(1)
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
		res := conceptspace.ResolveLocal(s.Graph(), text)
		if res == nil {
			fmt.Printf("%q -> nil\n", text)
			continue
		}
		fmt.Printf("%q -> %s (%s) / %s (%s) actOn=%s p=%.2f params=%v question=%v\n  %s\n", text, res.ConceptID, res.ConceptName, res.ActionID, res.ActionName, res.ActOn, res.Confidence, res.Params, res.Question, res.Reason)
		if plans {
			for i, p := range s.Plans(res.ActionID, res.ActOn) {
				fmt.Printf("  way %d: goal=%s via=%s prim=%s target=%s scope=%s part=%v p=%.2f params=%v\n", i+1, p.Goal, p.Via, p.Primitive, p.Target, p.Scope, p.Part, p.P, p.Params)
			}
		}
		for _, cid := range res.Tokens {
			_ = cid
		}
	}
}
