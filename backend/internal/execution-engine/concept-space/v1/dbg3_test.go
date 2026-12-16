package conceptspace

import (
	"fmt"
	"sort"
	"strings"
	"testing"
)

func TestDbgColors(t *testing.T) {
	px := dbgImg(t)
	for _, p := range [][2]int{{8, 62}, {100, 62}, {100, 70}, {150, 68}, {167, 62}, {8, 74}, {60, 68}, {30, 68}, {167, 74}, {8, 89}, {8, 99}} {
		t.Logf("(%d,%d) = %v", p[0], p[1], px.At(p[0], p[1]))
	}
	line := Rect{8, 62, 168, 75}
	r := Rect{X0: line.X0 + line.W()/4, Y0: line.Y0, X1: line.X1, Y1: line.Y1}
	est := px.RectEstimate(r, 48, 24)
	t.Logf("RectEstimate %v share=%.2f linebg=%v", est.Color, est.Share, lineBackground(px, line))
}

func TestDbgRead2(t *testing.T) {
	px := dbgImg(t)
	for _, line := range []Rect{{8, 62, 168, 75}, {8, 89, 168, 99}, {8, 116, 168, 126}, {8, 140, 168, 147}, {8, 167, 168, 174}} {
		bg := lineBackground(px, line)
		m := measureLine(px, line, bg)
		text, conf := readText(px, line, dbgVocab())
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
		t.Logf("line %+v m=%+v -> %q %.2f profile %s", line, m, text, conf, strings.Join(prof, " "))
	}
}

func TestDbgCols(t *testing.T) {
	px := dbgImg(t)
	line := Rect{8, 62, 168, 75}
	bg := lineBackground(px, line)
	m := measureLine(px, line, bg)
	var cols []string
	for i := 0; i < line.W(); i++ {
		n := 0
		for y := m.AscTop; y <= m.DescBot; y++ {
			if inkAt(px, line.X0+i, y, bg, m.segThr) {
				n++
			}
		}
		if n > 0 {
			cols = append(cols, fmt.Sprintf("%d:%d", line.X0+i, n))
		}
	}
	t.Logf("segThr=%d ink cols: %s", m.segThr, strings.Join(cols, " "))
	// find the ink pixels in columns 150..167
	for x := 150; x < 168; x++ {
		for y := m.AscTop; y <= m.DescBot; y++ {
			if inkAt(px, x, y, bg, m.segThr) {
				t.Logf("ink at (%d,%d)=%v", x, y, px.At(x, y))
			}
		}
	}
}

func TestDbgPipe(t *testing.T) {
	px := dbgImg(t)
	line := Rect{8, 62, 168, 75}
	bg := lineBackground(px, line)
	m := measureLine(px, line, bg)
	boxes := segmentGlyphs(px, line, m, bg)
	var bs []string
	for _, b := range boxes {
		bs = append(bs, fmt.Sprintf("%d..%d/%d..%d", b.X0, b.X1, b.Y0, b.Y1))
	}
	t.Logf("boxes: %s", strings.Join(bs, " "))
	lr := &lineReader{px: px, m: m, bg: bg, cache: map[Rect]glyphItem{}}
	for i, it := range lr.items(boxes) {
		t.Logf("item %d raw=%v rect=%v best=%c conf=%.2f tall=%v", i, it.raw, it.g.Rect, it.s.best, it.s.conf, it.g.tall)
		if i > 6 {
			break
		}
	}
	text, score := readWords(lr.items(boxes), m, dbgVocab())
	t.Logf("readWords -> %q %.2f", text, score)
}

func TestDbgTrue(t *testing.T) {
	px := dbgImg(t)
	lines := []struct {
		rect  Rect
		words []string
	}{
		{Rect{8, 38, 168, 51}, []string{"Run", "Program"}},
		{Rect{8, 62, 168, 75}, []string{"Terminal", "Emulator"}},
		{Rect{8, 89, 168, 99}, []string{"File", "Manager"}},
		{Rect{8, 116, 168, 126}, []string{"Web", "Browser"}},
		{Rect{8, 140, 168, 147}, []string{"Mail", "Reader"}},
		{Rect{8, 167, 168, 174}, []string{"Settings"}},
		{Rect{8, 194, 168, 201}, []string{"Accessories"}},
		{Rect{8, 218, 168, 225}, []string{"System"}},
		{Rect{8, 242, 168, 252}, []string{"About", "Xfce"}},
		{Rect{8, 269, 168, 276}, []string{"Log", "Out"}},
	}
	for _, l := range lines {
		bg := lineBackground(px, l.rect)
		m := measureLine(px, l.rect, bg)
		lr := &lineReader{px: px, m: m, bg: bg, cache: map[Rect]glyphItem{}}
		alts := lr.alternatives(segmentGlyphs(px, l.rect, m, bg))
		bestScore := -1.0
		var bestItems []glyphItem
		for _, boxes := range alts {
			items := lr.items(boxes)
			score := 0.0
			for _, w := range l.words {
				for _, word := range groupWords(items, m) {
					score = max(score, 0) + alignScore(word, []rune(strings.ToLower(w)))*0 // sum below
				}
			}
			// sum of best alias scores per expected word
			total := 0.0
			for _, w := range l.words {
				bestW := 0.0
				for _, word := range groupWords(items, m) {
					bestW = max(bestW, alignScore(word, []rune(strings.ToLower(w))))
				}
				total += bestW
			}
			if total > bestScore {
				bestScore, bestItems = total, items
			}
		}
		var parts []string
		for _, it := range bestItems {
			parts = append(parts, fmt.Sprintf("%c%.2f", it.s.best, it.s.conf))
		}
		// true-letter scores: align each expected word's letters to the best word items
		var trueScores []string
		for wi, w := range l.words {
			words := groupWords(bestItems, m)
			if wi >= len(words) {
				break
			}
			items := words[wi]
			runes := []rune(strings.ToLower(w))
			// simple positional pairing when lengths match, else greedy alignment
			if len(items) == len(runes) {
				for i := range runes {
					trueScores = append(trueScores, fmt.Sprintf("%c=%.2f", runes[i], items[i].s.s[runes[i]]))
				}
			} else {
				trueScores = append(trueScores, fmt.Sprintf("[%d items for %s]", len(items), w))
			}
		}
		text, conf := readWords(bestItems, m, dbgVocab())
		t.Logf("%-22s -> %q %.2f | %s | true: %s", strings.Join(l.words, " "), text, conf, strings.Join(parts, " "), strings.Join(trueScores, " "))
	}
}

func TestDbgCaps(t *testing.T) {
	px := dbgImg(t)
	for _, l := range []struct {
		rect  Rect
		words []string
	}{{Rect{8, 89, 168, 99}, []string{"File", "Manager"}}, {Rect{8, 116, 168, 126}, []string{"Web", "Browser"}}, {Rect{8, 167, 168, 174}, []string{"Settings"}}, {Rect{8, 242, 168, 252}, []string{"About", "Xfce"}}} {
		bg := lineBackground(px, l.rect)
		line := expandLine(px, l.rect, bg)
		m := measureLine(px, line, bg)
		lr := &lineReader{px: px, m: m, bg: bg, cache: map[Rect]glyphItem{}}
		items := lr.items(segmentGlyphs(px, line, m, bg))
		t.Logf("%s line=%v m=%+v", strings.Join(l.words, " "), line, m)
		for _, it := range items {
			g := it.g
			if !g.tall && !g.desc {
				continue
			}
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
			var miss []string
			for ch, probes := range it.s.s {
				if probes >= it.s.conf-0.25 {
					var ms []string
					for _, pr := range lowerAsc[ch] {
						if !g.probe(pr) {
							ms = append(ms, probeString(pr))
						}
					}
					miss = append(miss, fmt.Sprintf("%c=%.2f miss %v", ch, probes, ms))
				}
			}
			t.Logf("  %d..%d tall=%v desc=%v stems=%d -> %c %.2f | %s | %s", g.Rect.X0, g.Rect.X1, g.tall, g.desc, g.stems, it.s.best, it.s.conf, strings.Join(art, " "), strings.Join(miss, " ; "))
		}
	}
}

func TestDbgMatch(t *testing.T) {
	px := dbgImg(t)
	s, _ := Open(":memory:", "")
	for _, line := range []Rect{{8, 62, 168, 75}, {8, 89, 168, 99}} {
		rd := readLine(px, line, s.words())
		t.Logf("line %v -> %q %.2f words=%d", line, rd.Text, rd.Score, len(rd.Words))
		for i, w := range rd.Words {
			t.Logf("  word %d: %d items %c", i, len(w), w[0].s.best)
			for _, alias := range []string{"terminal", "file", "files", "manager", "file manager", "emulator"} {
				best := 0.0
				for _, ww := range rd.Words {
					best = max(best, alignScore(ww, []rune(alias)))
				}
				_ = w
				t.Logf("    alias %q best=%.2f", alias, best)
			}
			break
		}
		ms := matchNames(rd.Words, s.graph)
		for _, m := range ms {
			t.Logf("  match %s via %q %.2f", m.ConceptID, m.Alias, m.Score)
		}
	}
}

func TestDbgMatch2(t *testing.T) {
	px := dbgImg(t)
	s, _ := Open(":memory:", "")
	line := Rect{8, 62, 168, 75}
	line = line.Clamp(px.obs.W, px.obs.H)
	bg := lineBackground(px, line)
	t.Logf("bg=%v", bg)
	line2 := expandLine(px, line, bg)
	t.Logf("expanded %v -> %v", line, line2)
	m := measureLine(px, line2, bg)
	t.Logf("m=%+v", m)
	boxes := segmentGlyphs(px, line2, m, bg)
	t.Logf("boxes=%d", len(boxes))
	lr := &lineReader{px: px, m: m, bg: bg, cache: map[Rect]glyphItem{}}
	alts := lr.alternatives(boxes)
	t.Logf("alts=%d", len(alts))
	for i, alt := range alts {
		items := lr.items(alt)
		text, score := readWords(items, m, s.words())
		if i < 5 || score > 0.9 {
			t.Logf("alt %d (%d boxes) -> %q %.3f", i, len(alt), text, score)
		}
	}
}

func TestDbgBrowser(t *testing.T) {
	px := dbgImg(t)
	s, _ := Open(":memory:", "")
	line := Rect{8, 140, 168, 147}
	rd := readLine(px, line, s.words())
	t.Logf("line -> %q %.2f words=%d", rd.Text, rd.Score, len(rd.Words))
	for wi, w := range rd.Words {
		var parts []string
		for _, it := range w {
			var tops []string
			type ent struct {
				ch rune
				v  float64
			}
			var all []ent
			for ch, v := range it.s.s {
				all = append(all, ent{ch, v})
			}
			sort.Slice(all, func(i, j int) bool { return all[i].v > all[j].v })
			for i := 0; i < 3 && i < len(all); i++ {
				tops = append(tops, fmt.Sprintf("%c=%.2f", all[i].ch, all[i].v))
			}
			parts = append(parts, fmt.Sprintf("[%d..%d %s]", it.g.Rect.X0, it.g.Rect.X1, strings.Join(tops, " ")))
		}
		t.Logf("word %d (gap %d): %s", wi, w[0].gapBefore, strings.Join(parts, " "))
		t.Logf("  browser=%.2f reader=%.2f mail=%.2f", alignScore(w, []rune("browser")), alignScore(w, []rune("reader")), alignScore(w, []rune("mail")))
	}
}

func TestDbgArt(t *testing.T) {
	px := dbgImg(t)
	for _, r := range []Rect{{60, 138, 68, 152}, {55, 87, 65, 101}, {28, 87, 38, 101}, {28, 114, 38, 126}, {28, 242, 38, 254}} {
		var art []string
		for y := r.Y0; y < r.Y1; y++ {
			row := ""
			for x := r.X0; x < r.X1; x++ {
				if inkAt(px, x, y, rgb{255, 255, 255}, 30) {
					row += "#"
				} else {
					row += "."
				}
			}
			art = append(art, row)
		}
		t.Logf("%v: %s", r, strings.Join(art, " "))
	}
}
