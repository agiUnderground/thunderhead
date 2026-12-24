// concept-space-entropy shows what a glyph costs in entropy: every English
// letter, digit and symbol rendered with the engine's font and measured inside
// its bounding box — and whether entropy alone tells them apart. With -screen
// it measures the letters of the text labels on the current screen instead.
//
//	go run ./cmd/concept-space-entropy            # reference table
//	DISPLAY=:2 go run ./cmd/concept-space-entropy -screen   # the screen's letters
package main

import (
	"context"
	"flag"
	"fmt"
	"image"
	"os"
	"strings"
	"time"

	_ "useless-agent/internal/execution-engine/concept-space/v1"
	conceptspace "useless-agent/internal/execution-engine/concept-space/v1"
	"useless-agent/internal/screenshot"
)

func main() {
	screen := flag.Bool("screen", false, "measure the letters of the current screen")
	flag.Parse()
	if *screen {
		onScreen()
		return
	}
	t, err := conceptspace.GlyphReference()
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	fmt.Printf("Reference glyphs — JetBrains Mono at %d px; entropy measured inside each glyph's bounding box\n", t.FontPx)
	fmt.Println("rune   w   h   ink   dual(bits)  color(bits)  spatial(bits)  ink grid 4x3 (row by row)")
	for _, g := range t.Glyphs {
		fmt.Printf(" %-3s %3d %3d  %.3f   %.3f        %.3f         %.3f           %v\n", string(g.Rune), g.W, g.H, g.Ink, g.Entropy, g.Color, g.Spatial, g.Grid)
	}
	// The same question for the spatial entropy (where the ink is over the grid).
	sp := map[string]string{}
	for _, g := range t.Glyphs {
		sp[fmt.Sprintf("%.2f", g.Spatial)] += string(g.Rune)
	}
	spColl := 0
	for _, rs := range sp {
		if len([]rune(rs)) > 1 {
			spColl++
		}
	}
	fmt.Printf("\nSpatial entropy (ink over a 4x3 grid): %d distinct values, %d collision(s) among %d glyphs\n", len(sp), spColl, len(t.Glyphs))
	fmt.Printf("\n%d glyphs, %d distinct entropy values (rounded to %.2f), %d collision(s)\n", len(t.Glyphs), t.Buckets, t.BucketStep, t.Collisions)
	for _, s := range t.Shareables {
		fmt.Println("  ", s)
	}
	if t.Distinguishable {
		fmt.Println("\nEntropy alone distinguishes every glyph.")
	} else {
		fmt.Println("\nEntropy alone does NOT distinguish the glyphs: it is a coarse key (a hash bucket) that narrows the candidates; the form decides within a bucket.")
	}
}

func onScreen() {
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
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	obs.ReadText = true
	_ = s.ObserveLabels(ctx, obs)
	vocab := s.Words()
	n := 0
	for _, e := range obs.Evidence("desktop.label") {
		r := e.Rect.Clamp(obs.W, obs.H)
		if r.W() < 6 || r.H() < 5 {
			continue
		}
		text, _ := e.Details["text"].(string)
		gs := conceptspace.GlyphEntropies(obs, r, vocab, strings.Fields(text))
		if len(gs) == 0 {
			continue
		}
		n += len(gs)
		fmt.Printf("label at %v: %q  font ≈ %d px\n", r, text, gs[0].FontPx)
		for _, g := range gs {
			fmt.Printf("   %q  box %dx%d at (%d,%d)  ink %.3f  dual %.3f bits  color %.3f bits\n", g.Rune, g.W, g.H, g.X0, g.Y0, g.Ink, g.Entropy, g.Color)
		}
	}
	if n == 0 {
		fmt.Println("no text labels found on the screen")
	}
}
