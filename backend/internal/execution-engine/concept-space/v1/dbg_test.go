package conceptspace

import (
	"fmt"
	"image/png"
	"os"
	"sort"
	"strings"
	"testing"
	"time"
)

func dbgImg(t *testing.T) *Pixels {
	f, err := os.Open("/tmp/cs/menu.png")
	if err != nil {
		t.Skip(err)
	}
	defer f.Close()
	img, err := png.Decode(f)
	if err != nil {
		t.Skip(err)
	}
	obs := NewObservation(1, img, nil)
	return &Pixels{obs: obs, prober: "dbg"}
}

func dbgVocab() map[string]bool {
	v := map[string]bool{}
	for _, w := range []string{"Terminal", "Emulator", "File", "Manager", "Web", "Browser", "Mail", "Reader", "Settings", "Accessories", "System", "About", "Xfce", "Log", "Out", "Run", "Program"} {
		v[strings.ToLower(w)] = true
	}
	return v
}

func TestDbgRead(t *testing.T) {
	px := dbgImg(t)
	start := time.Now()
	for _, line := range []Rect{{4, 35, 170, 51}, {4, 62, 170, 75}, {4, 86, 170, 102}, {4, 113, 170, 126}, {4, 137, 170, 150}, {4, 194, 170, 201}, {4, 215, 170, 228}, {4, 242, 170, 255}, {4, 266, 170, 279}} {
		text, conf := readText(px, line, dbgVocab())
		raw, rc := readText(px, line, nil)
		t.Logf("%+v -> %q conf=%.2f (raw %q %.2f)", line, text, conf, raw, rc)
	}
	t.Logf("time %s px=%d", time.Since(start), px.Reads())
}

func TestDbgGlyphs(t *testing.T) {
	px := dbgImg(t)
	line := Rect{4, 62, 170, 75}
	bg := rgb{255, 255, 255}
	m := measureLine(px, line, bg)
	t.Logf("metrics %+v", m)
	lr := &lineReader{px: px, m: m, bg: bg, cache: map[Rect]glyphItem{}}
	for _, it := range lr.items(segmentGlyphs(px, line, m, bg)) {
		g := it.g
		sc := it.s
		var art []string
		for y := g.Rect.Y0; y < g.Rect.Y1; y++ {
			row := ""
			for x := g.Rect.X0; x < g.Rect.X1; x++ {
				if inkAt(px, x, y, bg, 30) {
					row += "#"
				} else {
					row += "."
				}
			}
			art = append(art, row)
		}
		// second best
		second, secondCh := 0.0, '?'
		for ch, v := range sc.s {
			if ch != sc.best && v > second {
				second, secondCh = v, ch
			}
		}
		type ent struct {
			ch rune
			v  float64
		}
		var all []ent
		for ch, v := range sc.s {
			all = append(all, ent{ch, v})
		}
		sort.Slice(all, func(i, j int) bool { return all[i].v > all[j].v })
		var tops []string
		for i := 0; i < 5 && i < len(all); i++ {
			tops = append(tops, fmt.Sprintf("%c=%.2f", all[i].ch, all[i].v))
		}
		t.Logf("glyph x=%d..%d y=%d..%d (%dx%d) tall=%v desc=%v dot=%v stems=%d joins=%v holes=%v -> %c %.2f (2nd %c %.2f) top %s | %s", g.Rect.X0, g.Rect.X1, g.Rect.Y0, g.Rect.Y1, g.Rect.W(), g.Rect.H(), g.tall, g.desc, g.dotAbove, g.stems, g.joins, g.holes, sc.best, sc.conf, secondCh, second, strings.Join(tops, " "), strings.Join(art, " "))
		for _, table := range []map[rune][]formProbe{lowerBody, lowerAsc, lowerDesc} {
			if probes, ok := table[sc.best]; ok {
				var miss []string
				for _, pr := range probes {
					if !g.probe(pr) {
						miss = append(miss, probeString(pr))
					}
				}
				t.Logf("   %c misses: %s", sc.best, strings.Join(miss, " "))
			}
		}
	}
}

func TestDbgAlts(t *testing.T) {
	px := dbgImg(t)
	line := Rect{4, 62, 170, 75}
	bg := dominantOf([]rgb{px.At(line.X0, line.Y0), px.At(line.X1-1, line.Y0), px.At(line.X0, line.Y1-1), px.At(line.X1-1, line.Y1-1)}, 30).Color
	m := measureLine(px, line, bg)
	lr := &lineReader{px: px, m: m, bg: bg, cache: map[Rect]glyphItem{}}
	for i, boxes := range lr.alternatives(segmentGlyphs(px, line, m, bg)) {
		items := lr.items(boxes)
		var parts []string
		for _, it := range items {
			parts = append(parts, fmt.Sprintf("%c(%.2f)%d..%d", it.s.best, it.s.conf, it.g.Rect.X0, it.g.Rect.X1))
		}
		text, score := readWords(items, m, dbgVocab())
		t.Logf("alt %d: %q %.2f | %s", i, text, score, strings.Join(parts, " "))
	}
}
