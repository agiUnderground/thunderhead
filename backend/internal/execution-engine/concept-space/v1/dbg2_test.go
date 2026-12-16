package conceptspace

import (
	"context"
	"fmt"
	"image"
	"image/png"
	"os"
	"strings"
	"testing"
	"time"
)

func TestDbgNames2(t *testing.T) {
	px := dbgImg(t)
	for _, line := range []Rect{{8, 62, 168, 75}, {8, 89, 168, 99}, {8, 140, 168, 147}, {8, 38, 168, 51}} {
		bg := dominantOf([]rgb{px.At(line.X0, line.Y0), px.At(line.X1-1, line.Y0), px.At(line.X0, line.Y1-1), px.At(line.X1-1, line.Y1-1)}, 30).Color
		m := measureLine(px, line, bg)
		text, conf := readText(px, line, dbgVocab())
		var boxes []string
		for _, b := range segmentGlyphs(px, line, m, bg) {
			boxes = append(boxes, fmt.Sprintf("%d..%d", b.X0, b.X1))
		}
		t.Logf("line %+v m=%+v -> %q %.2f boxes=%s", line, m, text, conf, strings.Join(boxes, " "))
		// row profile
		var prof []string
		for y := line.Y0; y < line.Y1; y++ {
			n := 0
			for x := line.X0 + line.W()/4; x < line.X1; x++ {
				if inkAt(px, x, y, bg, 30) {
					n++
				}
			}
			prof = append(prof, fmt.Sprintf("%d:%d", y, n))
		}
		t.Logf("  profile %s", strings.Join(prof, " "))
	}
}

func TestDbgNames(t *testing.T) {
	f, err := os.Open("/tmp/cs/menu.png")
	if err != nil {
		t.Skip(err)
	}
	defer f.Close()
	img, err := png.Decode(f)
	if err != nil {
		t.Skip(err)
	}
	s, err := Open(":memory:", "")
	if err != nil {
		t.Fatal(err)
	}
	obs := s.NewObservation(img, "", image.Point{}, true, 0)
	start := time.Now()
	for _, cid := range []string{"desktop.menu", "desktop.terminal", "desktop.file-manager", "desktop.web-browser", "desktop.applications-button"} {
		_ = s.ensureEvidence(context.Background(), obs, cid, 0)
	}
	t.Logf("ensure: %s reads=%d (%.2f%%)", time.Since(start), obs.PixelsProbed(), 100*float64(obs.PixelsProbed())/float64(obs.W*obs.H))
	for _, cid := range []string{"desktop.label", "desktop.terminal", "desktop.file-manager", "desktop.web-browser", "desktop.applications-button", "desktop.menu"} {
		for _, e := range obs.Evidence(cid) {
			if e.ProberID == "pixel.letters" || cid == "desktop.label" {
				txt := e.DetailString("text")
				if txt == "" {
					continue
				}
				t.Logf("%s %s conf=%.2f rect=%v text=%q alias=%q", cid, e.ProberID, e.Conf, e.Rect, txt, e.DetailString("alias"))
			}
		}
		for _, inst := range s.NewEvaluator(obs).Evaluate(context.Background(), cid, 8) {
			if inst.Identified {
				t.Logf("  instance %s rect=%v p=%.2f via %s", cid, inst.Rect, inst.Posterior, inst.Anchor.ProberID)
			}
		}
	}
}

func px2reads(obs *Observation) int {
	n := 0
	for _, v := range obs.reads {
		n += v
	}
	return n
}
