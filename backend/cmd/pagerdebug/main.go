// pagerdebug prints the column profile of a panel strip (debugging the pager detector).
//
//	go run ./cmd/pagerdebug -display :2 -x 1600 -x1 1770 -y 4 -y1 23
package main

import (
	"context"
	"flag"
	"fmt"
	"os"
	"strings"

	"useless-agent/internal/config"
	conceptspace "useless-agent/internal/execution-engine/concept-space/v1"
)

func main() {
	x0 := flag.Int("x", 1600, "")
	x1 := flag.Int("x1", 1770, "")
	y0 := flag.Int("y", 4, "")
	y1 := flag.Int("y1", 23, "")
	flag.Parse()
	_ = os.Setenv("DISPLAY", *config.Display)
	img, err := conceptspace.HostCapture(context.Background())
	if err != nil {
		fmt.Println("capture:", err)
		return
	}
	obs := conceptspace.NewObsForDebug(img)
	if flag.Arg(0) == "bitmap" {
		img, err := conceptspace.HostCapture(context.Background())
		if err != nil {
			fmt.Println("capture:", err)
			return
		}
		obs := conceptspace.NewObsForDebug(img)
		for _, spec := range strings.Split(flag.Arg(1), ";") {
			var x0, y0, x1, y1 int
			if _, err := fmt.Sscanf(spec, "%d,%d,%d,%d", &x0, &y0, &x1, &y1); err != nil {
				continue
			}
			fmt.Println("==", spec)
			for _, row := range conceptspace.DebugGlyphBitmap(obs, conceptspace.Rect{X0: x0, Y0: y0, X1: x1, Y1: y1}) {
				fmt.Println("|" + row + "|")
			}
		}
		return
	}
	if flag.Arg(0) == "digits" {
		img, err := conceptspace.HostCapture(context.Background())
		if err != nil {
			fmt.Println("capture:", err)
			return
		}
		obs := conceptspace.NewObsForDebug(img)
		for _, spec := range strings.Split(flag.Arg(1), ";") {
			var x0, y0, x1, y1 int
			if _, err := fmt.Sscanf(spec, "%d,%d,%d,%d", &x0, &y0, &x1, &y1); err != nil {
				continue
			}
			for _, g := range conceptspace.DebugReadDigits(obs, conceptspace.Rect{X0: x0, Y0: y0, X1: x1, Y1: y1}) {
				fmt.Printf("box %v %dx%d form %q %.2f | mask %q %.2f (next %q) refs %d font %s\n", g.Rect, g.W, g.H, g.Form, g.FormConf, g.Mask, g.MaskConf, g.MaskNext, g.MaskRefs, g.Font)
			}
		}
		return
	}
	if flag.Arg(0) == "display" {
		s, err := conceptspace.Open("", "1920x1080")
		if err != nil {
			fmt.Println("open:", err)
			return
		}
		rn := conceptspace.NewRunner(conceptspace.RunnerDeps{Space: s, Capture: conceptspace.HostCapture, Cursor: conceptspace.HostCursor, Windows: conceptspace.HostWindows, NoSentinel: true})
		_ = rn.ObserveOnce(context.Background(), "calc.display")
		for _, e := range rn.LabelsForDebug() {
			_ = e
		}
		for _, r := range rn.DisplayRectsForDebug() {
			fmt.Printf("display %v reads %q\n", r, conceptspace.ReadDigitsIn(rn.FrameForDebug(), r))
			for i, row := range conceptspace.DebugGlyphBitmap(rn.FrameForDebug(), r) {
				if i < 3 || i > len(conceptspace.DebugGlyphBitmap(rn.FrameForDebug(), r))-3 {
					fmt.Println("|" + row + "|")
				}
			}
		}
		return
	}
	if flag.Arg(0) == "labels" {
		s, err := conceptspace.Open("", "1920x1080")
		if err != nil {
			fmt.Println("open:", err)
			return
		}
		rn := conceptspace.NewRunner(conceptspace.RunnerDeps{Space: s, Capture: conceptspace.HostCapture, Cursor: conceptspace.HostCursor, Windows: conceptspace.HostWindows, NoSentinel: true})
		_ = rn.ObserveOnce(context.Background(), "desktop.button-digit-4")
		for _, e := range rn.LabelsForDebug() {
			r := e.Rect
			if r.X0 >= 780 && r.X1 <= 1140 && r.Y0 >= 360 && r.Y1 <= 750 {
				fmt.Printf("%v text=%q named=%v conf=%.2f\n", r, e.DetailString("text"), e.DetailBool("named"), e.Conf)
			}
		}
		for _, e := range rn.LabelsForDebug() {
			_ = e
		}
		for _, cid := range []string{"desktop.button-op-plus", "desktop.button-op-multiply", "desktop.button-op-equals", "symbol.char-43"} {
			fmt.Println(cid, "evidence:", len(rn.EvidenceForDebug(cid)), "instances:", len(rn.InstancesForDebug(cid)))
		}
		fmt.Println("matches for '+':", conceptspace.MatchesForDebug(s.Graph(), "+"))
		for _, e := range rn.AllEvidenceForDebug() {
			if e.ProberID == "pixel.letters" && e.Rect.Y0 > 560 {
				fmt.Printf("  letters evidence %s conf %.2f %v text %q\n", e.ConceptID, e.Conf, e.Rect, e.DetailString("text"))
			}
		}
		fmt.Println("matches for '5':", conceptspace.MatchesForDebug(s.Graph(), "5")[:6])
		fmt.Println("digit-4 instances:", len(rn.InstancesForDebug("desktop.button-digit-4")))
		for _, inst := range rn.InstancesForDebug("desktop.button-digit-4") {
			fmt.Println(" ", inst.Rect, inst.Posterior, inst.Identified, inst.Rejected, inst.RejectReason)
			for _, c := range inst.ChainForDebug() {
				if c.Status != "assumed" {
					fmt.Println("     ", c.ConceptID, c.Relation, c.Status, c.P, c.Contribution, c.Note)
				}
			}
		}
		return
	}
	if flag.Arg(0) == "space" {
		s, err := conceptspace.Open("", "1920x1080")
		if err != nil {
			fmt.Println("open:", err)
			return
		}
		rn := conceptspace.NewRunner(conceptspace.RunnerDeps{Space: s, Capture: conceptspace.HostCapture, Cursor: conceptspace.HostCursor, Windows: conceptspace.HostWindows, NoSentinel: true})
		_ = rn.ObserveOnce(context.Background(), "workspace")
		for _, cid := range strings.Split(flag.Arg(1), ",") {
			fmt.Println("==", cid)
			for _, inst := range rn.InstancesForDebug(cid) {
				fmt.Println(inst.Rect, "posterior", inst.Posterior, "identified", inst.Identified, "rejected", inst.Rejected, inst.RejectReason)
				for _, c := range inst.Chain {
					if c.Status != "assumed" {
						fmt.Println("   ", c.ConceptID, c.Relation, c.Status, c.P, c.Contribution, c.Note)
					}
				}
			}
		}
		return
	}
	if flag.Arg(0) == "probe" {
		conceptspace.PagerDebug = func(s string) { fmt.Println(s) }
		obs.AddEvidenceForDebug(&conceptspace.Evidence{ConceptID: "desktop.panel", ProberID: "pixel.panel", Conf: 0.9, Rect: conceptspace.Rect{X0: 0, Y0: 0, X1: img.Bounds().Dx(), Y1: 27}})
		evs, err := (conceptspace.PagerProber{}).Probe(context.Background(), obs, conceptspace.PixelsForDebug(obs), conceptspace.Scope{})
		fmt.Println("err:", err)
		for _, e := range evs {
			fmt.Println(e.ConceptID, e.Conf, e.Rect, e.Details["index"], e.Details["count"], e.Details["current"])
		}
		return
	}
	px := conceptspace.PixelsForDebug(obs)
	for x := *x0; x < *x1; x++ {
		var sr, sg, sb, cnt, same int
		var m [3]int
		for y := *y0; y < *y1; y++ {
			c := px.At(x, y)
			sr += int(c.R)
			sg += int(c.G)
			sb += int(c.B)
			cnt++
		}
		m = [3]int{sr / cnt, sg / cnt, sb / cnt}
		for y := *y0; y < *y1; y++ {
			c := px.At(x, y)
			d := absI(int(c.R)-m[0]) + absI(int(c.G)-m[1]) + absI(int(c.B)-m[2])
			if d <= 18 {
				same++
			}
		}
		if x%2 == 0 {
			fmt.Printf("x=%d mean=%v uniform=%.2f\n", x, m, float64(same)/float64(cnt))
		}
	}
}
func absI(v int) int {
	if v < 0 {
		return -v
	}
	return v
}
