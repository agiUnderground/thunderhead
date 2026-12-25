// pagerdebug prints the column profile of a panel strip (debugging the pager detector).
//
//	go run ./cmd/pagerdebug -display :2 -x 1600 -x1 1770 -y 4 -y1 23
package main

import (
	"context"
	"flag"
	"fmt"
	"os"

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
