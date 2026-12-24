// concept-space-observe captures the screen once and prints what the concept
// space identifies (instances, in order), without acting:
//
//	DISPLAY=:2 go run ./cmd/concept-space-observe desktop.terminal desktop.window
package main

import (
	"fmt"
	"os"
	"image"

	conceptspace "useless-agent/internal/execution-engine/concept-space/v1"
	"useless-agent/internal/screenshot"
)

func main() {
	s, err := conceptspace.Open(":memory:", "xfce4")
	if err != nil {
		fmt.Fprintln(os.Stderr, "open concept space:", err)
		os.Exit(1)
	}
	img, err := screenshot.CaptureX11Screenshot()
	if err != nil {
		fmt.Fprintln(os.Stderr, "capture:", err)
		os.Exit(1)
	}
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	b := img.Bounds()
	fmt.Printf("frame %dx%d\n", b.Dx(), b.Dy())
	for _, id := range os.Args[1:] {
		n := 0
		for i, inst := range s.NewEvaluator(obs).Evaluate(nil, id, 24) {
			if !inst.Identified {
				continue
			}
			fmt.Printf("%s #%d p=%.2f rect=%v chain-failed=%s\n", id, i, inst.Posterior, inst.Rect, firstFailed(inst))
			n++
			if n >= 6 {
				break
			}
		}
		if n == 0 {
			fmt.Printf("%s: nothing identified\n", id)
			for i, inst := range s.NewEvaluator(obs).Evaluate(nil, id, 24) {
				if i >= 3 {
					break
				}
				fmt.Printf("  candidate #%d p=%.2f rect=%v chain-failed=%s\n", i, inst.Posterior, inst.Rect, firstFailed(inst))
			}
		}
	}
}

func firstFailed(inst *conceptspace.Instance) string {
	for _, c := range inst.Chain {
		if c.Status == "failed" {
			return c.ConceptID + " (" + c.Note + ")"
		}
	}
	return "-"
}
