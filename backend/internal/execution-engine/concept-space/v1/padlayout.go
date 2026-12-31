package conceptspace

import (
	"fmt"
	"math"
	"sort"
	"strings"
	"time"
)

// The number pad is a grid: 7 8 9 / 4 5 6 / 1 2 3 / 0 (the seed says so).
// One digit read reliably anchors it: the pitch and origin follow from the
// digits that were read, and the buttons that were not read (a grey label on
// an unfocused window) are where the grid puts them. Inferred buttons are
// evidence like any other, marked as inferred, with a confidence that
// falls with the spread of the fit.

// padCell is a digit's place in the pad: row, column.
// padOpCell is a key of a calculator's pad placed by its layout: the cell
// of the digit grid it sits in (column, row; a key two rows tall has rows 2
// and its centre at row + 0.5).
type padOpCell struct {
	btn, text string
	col, row  float64
	rows      float64
}

// padOpCells: the operation keys of the common pad (galculator, GNOME's
// calculator): the column right of the digits — ÷, ×, −, + from the top —
// with = beside them at the bottom, and the bottom row's . and +/-.
var padOpCells = []padOpCell{
	{"desktop.button-op-divide", "/", 3, 0, 1},
	{"desktop.button-op-multiply", "*", 3, 1, 1},
	{"desktop.button-op-minus", "-", 3, 2, 1},
	{"desktop.button-op-equals", "=", 4, 2.5, 2},
	{"desktop.button-op-plus", "+", 3, 3, 1},
	{"desktop.button-op-decimal", ".", 1, 3, 1},
	{"desktop.button-op-negate", "+/-", 2, 3, 1},
	// The column right of the operations (galculator): √ above % above =.
	{"desktop.button-op-sqrt", "sqrt", 4, 0, 1},
	{"desktop.button-op-percent", "%", 4, 1, 1},
}

var padCell = map[int][2]int{7: {0, 0}, 8: {0, 1}, 9: {0, 2}, 4: {1, 0}, 5: {1, 1}, 6: {1, 2}, 1: {2, 0}, 2: {2, 1}, 3: {2, 2}, 0: {3, 0}}

// padKeysFromDigits names the keys of a calculator's pad once every prober
// ran: the glyphs were read as symbols (the written 7 at its own box); a key
// is the button around its digit — the button the pixels found around it, else
// a cell of the pad's grid (its pitch from the digits read) — and it gets the
// digit's button concept at that rectangle. The digit and the key are two
// things, two labels.
func (s *Space) padKeysFromDigits(obs *Observation) {
	key := "pixel.pad-keys|screen"
	if obs.Ran(key) {
		return
	}
	obs.MarkRan(key, ProberRun{ProberID: "pixel.pad-layout", ConceptID: "desktop.number-pad", Scope: "screen", At: time.Now()})
	var buttons []*Evidence
	for _, cid := range []string{"desktop.press-button", "desktop.button"} {
		buttons = append(buttons, obs.evidenceAll(cid)...)
	}
	// The pitch of the pad's grid from the digit glyphs' centres — the pad's
	// own glyphs: a clock's or a display's digits elsewhere would pair with
	// them at other distances and (being fewer but tied) win the count.
	var xs, ys []int
	for d := 0; d <= 9; d++ {
		for _, sym := range obs.evidenceAll(symbolDigitID(d)) {
			if !s.glyphInPad(obs, sym.Rect) {
				continue
			}
			x, y := sym.Rect.Center()
			xs, ys = append(xs, x), append(ys, y)
		}
	}
	// The pitch is the smallest distance that most glyph pairs lie at (a
	// grid of pitch p also has pairs at 2p and 3p: with few glyphs read, 2p
	// can tie with p — the smaller is the pitch). Every pair counts, whatever
	// the glyphs' order.
	pitch := func(v []int) int {
		w := append([]int(nil), v...)
		sort.Ints(w)
		count := map[int]int{}
		bestN := 0
		for i := 1; i < len(w); i++ {
			for j := 0; j < i; j++ {
				d := w[i] - w[j]
				if d >= 20 && d <= 640 {
					count[d]++
					bestN = max(bestN, count[d])
				}
			}
		}
		best := 0
		for d, n := range count {
			if n*10 >= bestN*6 && (best == 0 || d < best) {
				best = d
			}
		}
		return best
	}
	px, py := pitch(xs), pitch(ys)
	emitted := 0
	// The grid's origin from the digit glyphs read (least squares would do;
	// the median of (centre − cell·pitch) is robust to a misread digit).
	x0s, y0s := []float64{}, []float64{}
	for d := 0; d <= 9; d++ {
		cell, ok := padCell[d]
		if !ok {
			continue
		}
		for _, sym := range obs.evidenceAll(symbolDigitID(d)) {
			if !s.glyphInPad(obs, sym.Rect) {
				continue
			}
			cx, cy := sym.Rect.Center()
			x0s = append(x0s, float64(cx)-float64(cell[1])*float64(px))
			y0s = append(y0s, float64(cy)-float64(cell[0])*float64(py))
		}
	}
	gx, gy, gridOK := 0.0, 0.0, false
	if px > 0 && py > 0 && len(x0s) >= 3 {
		sort.Float64s(x0s)
		sort.Float64s(y0s)
		gx, gy = x0s[len(x0s)/2], y0s[len(y0s)/2]
		gridOK = true
	}
	if gridOK {
		s.padGridJudgesReads(obs, gx, gy, px, py)
	}
	// The operation keys the letter reader did not read (their glyphs are
	// tiny: ÷ × − =) are placed by the pad's layout the concept space gives:
	// the operation column right of the digits — ÷, ×, − stacked, = at the
	// bottom — and the bottom row's . and +/- and +.
	if gridOK {
		now := time.Now()
		kw, kh := px*85/100, py*85/100
		for _, oc := range padOpCells {
			cx, cy := int(gx+oc.col*float64(px)), int(gy+oc.row*float64(py))
			named := false
			for _, e := range obs.evidenceAll(oc.btn) {
				if e.Rect.W() < 24 || e.DetailBool("misplaced") {
					continue
				}
				ex, ey := e.Rect.Center()
				if abs64(ex-cx) <= px*6/10 && abs64(ey-cy) <= py*6/10 {
					named = true
				}
			}
			if named {
				continue
			}
			h := kh * int(oc.rows)
			if oc.rows > 1 {
				h = int(float64(kh) * oc.rows)
			}
			rect := Rect{X0: cx - kw/2, Y0: cy - h/2, X1: cx - kw/2 + kw, Y1: cy - h/2 + h}
			obs.Add(&Evidence{ConceptID: oc.btn, ProberID: "pixel.pad-layout", Conf: 0.6, Rect: rect, At: now,
				Details: map[string]any{"static": true, "text": oc.text, "alias": oc.text, "named": true, "inferred": true, "shape": "rectangle", "shapeConf": 0.75,
					"note": "from the pad's layout: the operation column right of the digits (the key's glyph was not read)"}})
			emitted++
		}
	}
	// The digits' own glyph height: the measure of a key's glyph here.
	medH := 0
	var hs []int
	for d := 0; d <= 9; d++ {
		for _, sym := range obs.evidenceAll(symbolDigitID(d)) {
			hs = append(hs, sym.Rect.H())
		}
	}
	if len(hs) > 0 {
		sort.Ints(hs)
		medH = hs[len(hs)/2]
	}
	now := time.Now()
	type keySpec struct{ btn, sym, text string }
	var specs []keySpec
	for d := 0; d <= 9; d++ {
		specs = append(specs, keySpec{"desktop.button-digit-" + itoa(d), symbolDigitID(d), itoa(d)})
	}
	for _, o := range []struct{ btn, sym, text string }{{"desktop.button-op-plus", "symbol.char-43", "+"}, {"desktop.button-op-minus", "symbol.char-45", "-"}, {"desktop.button-op-multiply", "symbol.char-42", "*"}, {"desktop.button-op-divide", "symbol.char-47", "/"}, {"desktop.button-op-equals", "symbol.char-61", "="}, {"desktop.button-op-clear", "symbol.char-67", "C"}, {"desktop.button-op-percent", "symbol.char-37", "%"}} {
		specs = append(specs, keySpec{o.btn, o.sym, o.text})
	}
	for _, spec := range specs {
		btn, text := spec.btn, spec.text
		for _, sym := range obs.evidenceAll(spec.sym) {
			if t := sym.DetailString("text"); len([]rune(t)) > 1 {
				continue // "+/-" is a sign key, not a digit
			}
			// A key's glyph is about the pad's glyph size; a box much bigger
			// than the digits read is a word ("+/-", "sqrt") the masks
			// squeezed into one sign — whatever the window's size.
			if medH > 0 && (sym.Rect.H() > medH*3/2+2 || sym.Rect.W() > medH*3/2+2) {
				continue
			}
			cx, cy := sym.Rect.Center()
			// Only the pad's digits are keys: a digit on the display (the
			// number the calculator holds) is a value, not something to press.
			if pad := obs.Evidence("desktop.number-pad"); len(pad) > 0 {
				inPad := false
				for _, p := range pad {
					if p.Conf >= 0.5 && p.Rect.ContainsPoint(cx, cy) {
						inPad = true
					}
				}
				if !inPad {
					continue
				}
			}
			onDisplay := false
			for _, d := range obs.Evidence("calc.display") {
				if d.Rect.Pad(4).ContainsPoint(cx, cy) {
					onDisplay = true
				}
			}
			if onDisplay {
				continue
			}
			// Already named as a key around there.
			named := false
			for _, e := range obs.evidenceAll(btn) {
				if e.Rect.ContainsPoint(cx, cy) && e.Rect.W() >= 24 {
					named = true
					break
				}
			}
			if named {
				continue
			}
			var key Rect
			for _, b := range buttons {
				if b.Rect.ContainsRect(sym.Rect) && b.Rect.W() >= sym.Rect.W()+10 && b.Rect.W() <= sym.Rect.W()*12 && b.Rect.H() >= sym.Rect.H()+6 && b.Rect.H() <= sym.Rect.H()*10 {
					key = b.Rect
					break
				}
			}
			note := "the key: the button the pixels found around the digit"
			if key.Empty() && px > 0 && py > 0 {
				bw, bh := px*85/100, py*85/100
				key = Rect{X0: cx - bw/2, Y0: cy - bh/2, X1: cx - bw/2 + bw, Y1: cy - bh/2 + bh}
				note = "the key: a cell of the number pad's grid around the digit"
			}
			if key.Empty() {
				continue
			}
			if t := sym.DetailString("text"); t != "" {
				text = t
			}
			obs.Add(&Evidence{ConceptID: btn, ProberID: "pixel.pad-layout", Conf: round(0.6+0.3*sym.Conf, 2), Rect: key, At: now,
				Details: map[string]any{"static": true, "text": text, "alias": text, "match": sym.Conf, "named": true, "shape": "rectangle", "shapeConf": 0.8, "contentRect": rectDetails(sym.Rect), "note": note}})
			emitted++
		}
	}
	// Keys named by a word the letter reader read on them ("sqrt", "AC",
	// "+/-", "<-"): the key is the button the pixels found around the word,
	// else a cell of the pad's grid around it — the word is what the key
	// does, whatever its size.
	wordKeys := map[string]string{
		"sqrt": "desktop.button-op-sqrt", "√": "desktop.button-op-sqrt",
		"%":  "desktop.button-op-percent",
		"ac": "desktop.button-op-all-clear", "c": "desktop.button-op-clear",
		"+/-": "desktop.button-op-negate", "-/+": "desktop.button-op-negate",
		"<-": "desktop.button-op-backspace", "⌫": "desktop.button-op-backspace", "←": "desktop.button-op-backspace",
	}
	for _, l := range obs.evidenceAll("desktop.label") {
		text := strings.TrimSpace(l.DetailString("text"))
		if text == "" {
			continue
		}
		btn, ok := wordKeys[strings.ToLower(text)]
		if !ok {
			continue
		}
		cx, cy := l.Rect.Center()
		// Only a word on a key of the pad (or the row of keys above it, the
		// C/AC row) is a key: the same word in a menu ("Calculator") is not.
		inPad := false
		for _, p := range obs.Evidence("desktop.number-pad") {
			padWithKeysAbove := Rect{X0: p.Rect.X0, Y0: p.Rect.Y0 - 2*max(24, p.Rect.H()/12), X1: p.Rect.X1, Y1: p.Rect.Y1}
			if p.Conf >= 0.5 && padWithKeysAbove.ContainsPoint(cx, cy) {
				inPad = true
			}
		}
		if len(obs.Evidence("desktop.number-pad")) == 0 {
			inPad = true
		}
		if !inPad || l.Rect.W() > 80 || l.Rect.H() > 40 {
			continue
		}
		named := false
		for _, e := range obs.evidenceAll(btn) {
			if e.Rect.ContainsPoint(cx, cy) && e.Rect.W() >= 24 {
				named = true
				break
			}
		}
		if named {
			continue
		}
		var key Rect
		for _, b := range buttons {
			if b.Rect.ContainsRect(l.Rect) && b.Rect.W() >= 24 && b.Rect.W() <= 160 && b.Rect.H() >= 16 && b.Rect.H() <= 120 {
				key = b.Rect
				break
			}
		}
		note := "the key: the button the pixels found around its word"
		if key.Empty() && px > 0 && py > 0 {
			kw, kh := px*85/100, py*85/100
			key = Rect{X0: cx - kw/2, Y0: cy - kh/2, X1: cx - kw/2 + kw, Y1: cy - kh/2 + kh}
			note = "the key: a cell of the number pad's grid around its word"
		}
		if key.Empty() {
			continue
		}
		obs.Add(&Evidence{ConceptID: btn, ProberID: "pixel.pad-layout", Conf: round(0.6+0.3*l.Conf, 2), Rect: key, At: now,
			Details: map[string]any{"static": true, "text": text, "alias": text, "match": l.Conf, "named": true, "shape": "rectangle", "shapeConf": 0.8, "contentRect": rectDetails(l.Rect), "note": note}})
		emitted++
	}
	// An operation key named off its cell — after every key was named — is a
	// misread glyph on another key ("sqrt" read as +, ⌫ read as +): it is
	// not that key, and the layout's inference for the cell stands.
	if gridOK {
		for _, oc := range padOpCells {
			cx, cy := int(gx+float64(oc.col)*float64(px)), int(gy+float64(oc.row)*float64(py))
			for _, e := range obs.evidenceAll(oc.btn) {
				if e.Rect.W() < 24 || e.DetailBool("inferred") {
					continue
				}
				ex, ey := e.Rect.Center()
				if abs64(ex-cx) > px*6/10 || abs64(ey-cy) > py*6/10 {
					e.Conf = 0.05
					e.Details["misplaced"] = true
				}
			}
		}
	}
	// Keys already named with a glyph-sized rectangle get the key's rectangle.
	for d := 0; d <= 9; d++ {
		for _, e := range obs.evidenceAll("desktop.button-digit-" + itoa(d)) {
			if e.Rect.W() >= 24 && e.Rect.H() >= 18 {
				continue
			}
			cx, cy := e.Rect.Center()
			for _, b := range buttons {
				if b.Rect.ContainsRect(e.Rect) && b.Rect.W() >= 24 && b.Rect.W() <= 120 && b.Rect.H() >= 18 && b.Rect.H() <= 90 {
					e.Rect = b.Rect
					e.Details["contentRect"] = rectDetails(Rect{X0: cx - 3, Y0: cy - 5, X1: cx + 4, Y1: cy + 5})
					break
				}
			}
		}
	}
}

// glyphInPad reports whether a glyph lies in a number pad the parts prober
// found (a calculator's pad, below its display); with no pad found, every
// glyph counts.
func (s *Space) glyphInPad(obs *Observation, r Rect) bool {
	pads := obs.Evidence("desktop.number-pad")
	if len(pads) == 0 {
		return true
	}
	for _, p := range pads {
		if p.Conf >= 0.5 && p.Rect.ContainsPoint(r.Center()) {
			return true
		}
	}
	return false
}

// padGridJudgesReads lets the pad's grid — read from the digit glyphs that
// agree with the layout — judge every digit read: a glyph off the cell of
// the digit it was read as sits in the cell of another digit, and the grid
// (four or more glyphs agreeing) is the stronger evidence — a 6 read as 5
// is where 6 is. A digit read right of the digits (the operators' columns)
// is an operator misread, not a digit key. The keys named from such a glyph
// follow it.
func (s *Space) padGridJudgesReads(obs *Observation, gx, gy float64, px, py int) {
	cellOf := func(cx, cy int) (int, int, bool) {
		col := int(math.Round((float64(cx) - gx) / float64(px)))
		row := int(math.Round((float64(cy) - gy) / float64(py)))
		if abs64(cx-int(gx+float64(col)*float64(px))) > px*35/100 || abs64(cy-int(gy+float64(row)*float64(py))) > py*35/100 {
			return 0, 0, false
		}
		return row, col, true
	}
	digitAt := func(row, col int) (int, bool) {
		for d, c := range padCell {
			if c[0] == row && c[1] == col {
				return d, true
			}
		}
		return 0, false
	}
	agree := 0
	for d := 0; d <= 9; d++ {
		for _, sym := range obs.evidenceAll(symbolDigitID(d)) {
			if cell, ok := padCell[d]; ok {
				cx, cy := sym.Rect.Center()
				if abs64(cx-int(gx+float64(cell[1])*float64(px))) <= px*35/100 && abs64(cy-int(gy+float64(cell[0])*float64(py))) <= py*35/100 {
					agree++
				}
			}
		}
	}
	if agree < 4 {
		return
	}
	for d := 0; d <= 9; d++ {
		for _, sym := range obs.evidenceAll(symbolDigitID(d)) {
			cx, cy := sym.Rect.Center()
			row, col, onGrid := cellOf(cx, cy)
			if !onGrid {
				continue
			}
			if want, ok := digitAt(row, col); ok {
				if want != d {
					obs.Reclassify(sym, symbolDigitID(want))
					sym.Details["readAs"] = itoa(d)
					sym.Details["text"], sym.Details["alias"] = itoa(want), itoa(want)
					sym.Details["note"] = fmt.Sprintf("read as %s (conf %.2f); the pad's grid places %s in this cell", itoa(d), sym.Conf, itoa(want))
					sym.Conf = round(max(sym.Conf, 0.8), 2)
				}
			} else if col >= 3 && row >= 0 && row <= 3 {
				// Right of the digits: an operator's cell. A digit read there
				// is a misread operator (= read as 1).
				sym.Conf = min(sym.Conf, 0.1)
				sym.Details["offGrid"] = true
			}
		}
		for _, e := range obs.evidenceAll("desktop.button-digit-" + itoa(d)) {
			if e.ProberID != "pixel.pad-layout" || e.DetailBool("inferred") {
				continue
			}
			cx, cy := e.Rect.Center()
			row, col, onGrid := cellOf(cx, cy)
			if !onGrid {
				continue
			}
			if want, ok := digitAt(row, col); ok && want != d {
				obs.Reclassify(e, "desktop.button-digit-"+itoa(want))
				e.Details["text"], e.Details["alias"] = itoa(want), itoa(want)
				e.Details["note"] = "the key at the cell of " + itoa(want) + " (its glyph was read as " + itoa(d) + "; the pad's grid decides)"
			} else if !ok && col >= 3 {
				e.Conf = 0.05
				e.Details["offGrid"] = true
			}
		}
	}
}

// symbolDigitID is the glyph concept of a digit.
func symbolDigitID(d int) string { return "symbol.digit-" + itoa(d) }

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

// padCellAround is the key around a digit glyph: from the pad's layout as it
// was read around it (the keys' size, else the grid's pitch), a rectangle of
// a key's size centred on the glyph.
func (s *Space) padCellAround(obs *Observation, glyph Rect) (Rect, bool) {
	cx, cy := glyph.Center()
	var xs, ys []int
	for d := 0; d <= 9; d++ {
		for _, e := range obs.evidenceAll("desktop.button-digit-" + itoa(d)) {
			x, y := e.Rect.Center()
			xs, ys = append(xs, x), append(ys, y)
		}
	}
	// The pitch is the closest spacing of the glyphs (adjacent keys): the
	// smallest difference that is at least a key's worth, so a missing row
	// does not double the pitch.
	pitch := func(v []int) int {
		sort.Ints(v)
		best := 0
		for i := 1; i < len(v); i++ {
			for j := i - 1; j >= 0; j-- {
				d := v[i] - v[j]
				if d >= 18 && d <= 640 && (best == 0 || d < best) {
					best = d
				}
			}
		}
		return best
	}
	px, py := pitch(xs), pitch(ys)
	if px == 0 || py == 0 {
		return Rect{}, false
	}
	bw, bh := px*80/100, py*80/100
	return Rect{X0: cx - bw/2, Y0: cy - bh/2, X1: cx - bw/2 + bw, Y1: cy - bh/2 + bh}, true
}
