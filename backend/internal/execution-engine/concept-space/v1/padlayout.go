package conceptspace

import (
	"sort"
	"time"
)

// The number pad is a grid: 7 8 9 / 4 5 6 / 1 2 3 / 0 (the seed says so).
// One digit read reliably anchors it: the pitch and origin follow from the
// digits that were read, and the buttons that were not read (a grey label on
// an unfocused window) are where the grid puts them. Inferred buttons are
// evidence like any other, marked as inferred, with a confidence that
// falls with the spread of the fit.

// padCell is a digit's place in the pad: row, column.
var padCell = map[int][2]int{7: {0, 0}, 8: {0, 1}, 9: {0, 2}, 4: {1, 0}, 5: {1, 1}, 6: {1, 2}, 1: {2, 0}, 2: {2, 1}, 3: {2, 2}, 0: {3, 0}}

// inferPadDigits completes the digit buttons of every calculator on screen
// from the ones the letter reader read, through the pad's layout.
func (s *Space) inferPadDigits(obs *Observation) {
	key := "pixel.pad-layout|screen"
	if obs.Ran(key) {
		return
	}
	obs.MarkRan(key, ProberRun{ProberID: "pixel.pad-layout", ConceptID: "desktop.number-pad", Scope: "screen", At: time.Now()})
	wins := x11WindowsOf(obs)
	type read struct {
		d     int
		rect  Rect
		conf  float64
		id    string
		byPad bool
	}
	groups := map[int][]read{} // by window index; -1 = the desktop
	for _, d := range []int{0, 1, 2, 3, 4, 5, 6, 7, 8, 9} {
		for _, e := range obs.evidenceAll("desktop.button-digit-" + itoa(d)) {
			if e.Conf < 0.5 || e.DetailBool("inferred") {
				continue
			}
			k := -1
			for i, w := range wins {
				if w.app() && !w.OverrideRedirect && w.rect().ContainsRect(e.Rect) {
					k = i
					break
				}
			}
			groups[k] = append(groups[k], read{d: d, rect: e.Rect, conf: e.Conf, id: e.ID})
		}
	}
	for k, reads := range groups {
		if len(reads) < 3 {
			continue
		}
		// The grid x = x0 + c·px, y = y0 + r·py is found robustly: the pitch
		// is the median over all pairs of reads that share a row (or a
		// column), the origin the median over reads of (position − pitch·cell),
		// and the reads that fall off that grid (a misread digit, an operator
		// read as a digit) are left out of it.
		var pxs, pys []float64
		for a := 0; a < len(reads); a++ {
			for b := a + 1; b < len(reads); b++ {
				ca, cb := padCell[reads[a].d], padCell[reads[b].d]
				if ca[0] == cb[0] && ca[1] != cb[1] {
					p := float64(centerX(reads[b].rect)-centerX(reads[a].rect)) / float64(cb[1]-ca[1])
					if p >= 12 && p <= 120 {
						pxs = append(pxs, p)
					}
				}
				if ca[1] == cb[1] && ca[0] != cb[0] {
					p := float64(centerY(reads[b].rect)-centerY(reads[a].rect)) / float64(cb[0]-ca[0])
					if p >= 12 && p <= 120 {
						pys = append(pys, p)
					}
				}
			}
		}
		if len(pxs) == 0 || len(pys) == 0 {
			continue
		}
		median := func(v []float64) float64 {
			sort.Float64s(v)
			return v[len(v)/2]
		}
		px, py := median(pxs), median(pys)
		var x0s, y0s []float64
		for _, rd := range reads {
			c, r := float64(padCell[rd.d][1]), float64(padCell[rd.d][0])
			x0s = append(x0s, float64(centerX(rd.rect))-px*c)
			y0s = append(y0s, float64(centerY(rd.rect))-py*r)
		}
		x0, y0 := median(x0s), median(y0s)
		// Inliers: the reads on that grid.
		var inliers []read
		var resid float64
		cols, rows := map[int]bool{}, map[int]bool{}
		for _, rd := range reads {
			c, r := float64(padCell[rd.d][1]), float64(padCell[rd.d][0])
			ex := float64(centerX(rd.rect)) - (x0 + px*c)
			ey := float64(centerY(rd.rect)) - (y0 + py*r)
			if d := ex*ex + ey*ey; d <= 25 {
				inliers = append(inliers, rd)
				resid += d
				cols[padCell[rd.d][1]], rows[padCell[rd.d][0]] = true, true
			}
		}
		if len(inliers) < 4 || len(cols) < 2 || len(rows) < 2 {
			continue
		}
		resid /= float64(len(inliers))
		reads = inliers
		conf := round(clamp(0.9-resid/100, 0.5, 0.9), 2)
		var ws, hs []int
		for _, rd := range reads {
			ws, hs = append(ws, rd.rect.W()), append(hs, rd.rect.H())
		}
		sort.Ints(ws)
		sort.Ints(hs)
		bw, bh := ws[len(ws)/2], hs[len(hs)/2]
		now := time.Now()
		for d, cell := range padCell {
			present := false
			for _, rd := range reads {
				if rd.d == d {
					present = true
					break
				}
			}
			if present {
				continue
			}
			cx, cy := x0+px*float64(cell[1]), y0+py*float64(cell[0])
			rect := Rect{X0: int(cx) - bw/2, Y0: int(cy) - bh/2, X1: int(cx) - bw/2 + bw, Y1: int(cy) - bh/2 + bh}
			if !rect.Empty() && obs.W > 0 && rect.X1 <= obs.W && rect.Y1 <= obs.H {
				obs.Add(&Evidence{ConceptID: "desktop.button-digit-" + itoa(d), ProberID: "pixel.pad-layout", Conf: conf, Rect: rect, At: now,
					Details: map[string]any{"static": true, "inferred": true, "text": itoa(d), "alias": itoa(d), "match": conf, "named": true,
						"note": "from the pad's layout: the digit was not read, the grid read from its neighbours places it", "fitResidual": round(resid, 1)}})
			}
		}
		_ = k
	}
}

func itoa(v int) string {
	if v == 0 {
		return "0"
	}
	var b []byte
	for v > 0 {
		b = append([]byte{byte('0' + v%10)}, b...)
		v /= 10
	}
	return string(b)
}

func centerX(r Rect) int { return (r.X0 + r.X1) / 2 }
func centerY(r Rect) int { return (r.Y0 + r.Y1) / 2 }
