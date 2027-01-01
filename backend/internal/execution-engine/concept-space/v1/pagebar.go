package conceptspace

import (
	"context"
	"sort"
	"strings"
	"time"
)

// ---- Text written on a coloured bar of a page --------------------------------
//
// A page's text is not always written on the page's paper: a navigation bar,
// a header, a footer or a coloured section has a fill of its own, and its
// text is written against that fill — white on the dark red of a site's
// navigation bar, say. To the page's paper the whole bar is ink, so the
// page's own text bands either skip the bar (a solid row across the page is
// a rule, not a line) or read the bar's gaps as letters ("\".~~-~"). The bars
// are found first — runs of rows where most of the width is off the paper —
// and their text is read against the bar's fill, in any colours.
//
// A label's box on a bar is the ink's own extent (the rows its glyphs
// occupy), never the band's: a logo, a field or a button on the same rows is
// taller than the text, and a box that tall misleads the letter reader's
// measure of the line ("About" is read "Atmm" in the band's height and read
// right in the text's own rows).

// barMaxH is the tallest strip the bar reader reads as a bar: a navigation
// bar, a header, a footer. A coloured block taller than this is a hero band
// (heroBlocks), read row by row like the page's own rows.
const barMaxH = 320

// heroMaxH is the tallest coloured block read as a hero band: a whole
// coloured page background is not a hero.
const heroMaxH = 760

// offPaperRuns returns the runs of rows of the page that are mostly off the
// paper (every other row is sampled; at least 60% of the sampled columns
// differ from the page's paper, at least 12 rows tall). A coloured bar, a
// hero band and a photo across the page are such runs.
func offPaperRuns(px *Pixels, page Rect, bg rgb) []Rect {
	page = page.Clamp(px.obs.W, px.obs.H)
	if page.W() < 40 || page.H() < 12 {
		return nil
	}
	const stride = 4
	cols := max(1, page.W()/stride)
	offPaper := func(y int) int {
		n := 0
		for i := 0; i < cols; i++ {
			if dist(px.At(page.X0+i*stride, y), bg) > 48 {
				n++
			}
		}
		return n
	}
	var out []Rect
	run := -1
	for y := page.Y0; y <= page.Y1; y += 2 {
		if y < page.Y1 && offPaper(y)*10 >= cols*6 {
			if run < 0 {
				run = y
			}
			continue
		}
		if run >= 0 && y-run >= 12 {
			// Only the rows that are off the paper: the scan looks at every
			// other row, so the run's first or last row may be the paper's.
			for run < y && offPaper(run)*10 < cols*6 {
				run++
			}
			for y-1 > run && offPaper(y-1)*10 < cols*6 {
				y--
			}
			if y-run >= 12 {
				out = append(out, Rect{X0: page.X0, Y0: run, X1: page.X1, Y1: y})
			}
		}
		run = -1
	}
	return out
}

// colorBars finds the coloured bars of a page: runs of rows where at least
// 60% of the sampled columns are off the paper, a bar's height tall, split
// where the fill changes. A hero band (a big coloured block with a picture
// in it) is taller than a bar and is read by heroBlocks instead.
func colorBars(px *Pixels, page Rect, bg rgb) []Rect {
	var out []Rect
	for _, run := range offPaperRuns(px, page, bg) {
		if run.H() > barMaxH {
			continue // a hero band, not a bar
		}
		out = append(out, splitBarByFill(px, page, bg, run)...)
	}
	return out
}

// heroBlock is a page's hero band: a large coloured block across the page
// (a hero banner) and the fill its text is written against.
type heroBlock struct {
	Rect Rect
	Fill rgb
}

// heroBlocks finds the page's hero bands: runs of rows off the paper taller
// than a bar (barMaxH..heroMaxH) of which one dominant colour covers most of
// the block — a big coloured section, gradient and picture included. A photo
// or a collage with no dominant colour is not a hero band.
func heroBlocks(px *Pixels, page Rect, bg rgb) []heroBlock {
	var out []heroBlock
	for _, run := range offPaperRuns(px, page, bg) {
		if run.H() <= barMaxH || run.H() > heroMaxH {
			continue
		}
		fill, share := regionColorShare(px, run)
		if share < 0.5 || dist(fill, bg) < 48 {
			continue // not one coloured block: a photo, a page of pictures
		}
		out = append(out, heroBlock{Rect: run, Fill: fill})
	}
	return out
}

// splitBarByFill cuts a run of bar rows into bars of one fill: the colour is
// sampled down a column just inside the bar's left edge, and a new bar starts
// where it changes. Each bar's horizontal extent is the run of off-paper
// pixels on its middle row (a bar is usually the page's full width).
func splitBarByFill(px *Pixels, page Rect, bg rgb, run Rect) []Rect {
	extent := func(y int) (int, int) {
		x0, x1 := -1, -1
		for x := page.X0; x < page.X1; x++ {
			if dist(px.At(x, y), bg) > 48 {
				x0 = x
				break
			}
		}
		for x := page.X1 - 1; x >= page.X0; x-- {
			if dist(px.At(x, y), bg) > 48 {
				x1 = x + 1
				break
			}
		}
		if x0 < 0 || x1 <= x0 {
			return page.X0, page.X1
		}
		return x0, x1
	}
	midY := run.Y0 + run.H()/2
	x0, x1 := extent(midY)
	cx := min(x0+6, x1-1)
	fill := regionColor(px, Rect{X0: x0, Y0: run.Y0, X1: x1, Y1: min(run.Y1, run.Y0+6)})
	var out []Rect
	start := run.Y0
	for y := run.Y0 + 4; y < run.Y1; y += 4 {
		if c := px.At(cx, y); dist(c, fill) > 40 && y-start >= 12 {
			out = append(out, Rect{X0: x0, Y0: start, X1: x1, Y1: y})
			start = y
			fill = c
		}
	}
	if run.Y1-start >= 12 {
		out = append(out, Rect{X0: x0, Y0: start, X1: x1, Y1: run.Y1})
	}
	return out
}

// regionColorShare is regionColor with the share of the region the dominant
// colour covers.
func regionColorShare(px *Pixels, r Rect) (rgb, float64) {
	r = r.Clamp(px.obs.W, px.obs.H)
	if r.Area() == 0 {
		return rgb{}, 0
	}
	const cols, rows = 16, 8
	samples := make([]rgb, 0, cols*rows)
	for j := 0; j < rows; j++ {
		y := r.Y0 + (2*j+1)*r.H()/(2*rows)
		for i := 0; i < cols; i++ {
			x := r.X0 + (2*i+1)*r.W()/(2*cols)
			samples = append(samples, px.At(x, y))
		}
	}
	cs := dominantOf(samples, 24)
	return cs.Color, cs.Share
}

// barLabel is one thing written on a bar: a word or a run of words (with its
// chevron), a logo, or a filled box with a label. lone says the label is one
// segment of ink — a box of its own colour on the bar (a button), whose
// label is read against the box, not against the bar.
type barLabel struct {
	rect Rect // where the words are read
	lone bool // a filled box of its own colour on the bar: its label is read against the box
	box  Rect // the box itself (lone only)
	fill rgb  // the box's fill (lone only)
}

// barLabels finds the labels on one text band of a bar: the ink against the
// bar's fill. Segments of the text's own height (the median) are words,
// grouped by gaps of up to one and a half text heights — the text's height
// sets the gap that separates things, never the band's height: a logo, a
// field or a button on the same rows is taller than the text and would merge
// the whole row. A taller segment (a box, an icon, a logo) is a label of its
// own. Each label's box is the ink's own extent.
func barLabels(px *Pixels, band Rect, fill rgb) []barLabel {
	sp := px.bandProfile(band, fill, 60)
	segs := px.segments(sp, 0)
	// A frame column at the band's edge is not a glyph (as in probeBand).
	margin := max(3, band.H()/2)
	var clean []segment
	for _, sg := range segs {
		w, h := sg.X1-sg.X0+1, sg.YMax-sg.YMin+1
		if w <= 8 && h*10 >= band.H()*9 && (sg.X0 <= band.X0+margin || sg.X1 >= band.X1-margin) {
			continue
		}
		clean = append(clean, sg)
	}
	if len(clean) == 0 {
		return nil
	}
	hs := make([]int, len(clean))
	for i, sg := range clean {
		hs[i] = sg.YMax - sg.YMin + 1
	}
	sort.Ints(hs)
	lineH := max(6, hs[len(hs)/2])
	splitGap := max(6, lineH*3/2)
	keep := func(r Rect) bool { return r.W() >= 6 && r.H() >= 5 && r.W() <= 1000 && r.H() <= 120 }
	// A taller segment is a label of its own only when it is a filled box of
	// one colour other than the bar's — a button, a field (a logo, an icon or
	// a picture on the bar is not read: nothing written on it is a word).
	box := func(sg segment) (barLabel, bool) {
		b := barLabel{box: Rect{X0: sg.X0 - 1, Y0: sg.YMin, X1: sg.X1 + 2, Y1: sg.YMax + 1}, lone: true}
		if !keep(b.box) {
			return b, false
		}
		f, ok := filledBoxOnBar(px, b.box, fill)
		if !ok {
			return b, false
		}
		b.fill = f
		b.rect = buttonInkBox(px, b.box, f).Pad(3)
		return b, !b.rect.Empty()
	}
	var out []barLabel
	var group []segment
	flush := func() {
		if len(group) == 0 {
			return
		}
		r := Rect{X0: group[0].X0 - 1, Y0: group[0].YMin, X1: group[0].X1 + 2, Y1: group[0].YMax + 1}
		for _, sg := range group[1:] {
			r = Rect{X0: min(r.X0, sg.X0-1), Y0: min(r.Y0, sg.YMin), X1: max(r.X1, sg.X1+2), Y1: max(r.Y1, sg.YMax+1)}
		}
		if keep(r) {
			out = append(out, barLabel{rect: r})
		}
		group = nil
	}
	// A tall thing that is no filled box may carry text in some of its rows
	// (a menu opened under a navigation item merges the item with the menu
	// below it): its rows of sparse ink are a line, read on their own.
	var split []segment
	for _, sg := range clean {
		if sg.YMax-sg.YMin+1 > max(12, lineH*8/5) {
			flush()
			if b, ok := box(sg); ok {
				out = append(out, b)
				continue
			}
			if sg.X1-sg.X0+1 >= 6*lineH {
				if rows, ok := sparseRows(px, sg, fill); ok {
					sub := Rect{X0: sg.X0, Y0: rows[0], X1: sg.X1 + 1, Y1: rows[1] + 1}
					for _, s2 := range px.segments(px.bandProfile(sub, fill, 60), 0) {
						if s2.YMax-s2.YMin+1 <= max(12, lineH*8/5) {
							split = append(split, s2)
						}
					}
				}
			}
			continue
		}
		if n := len(group); n > 0 && sg.X0-group[n-1].X1-1 <= splitGap {
			group = append(group, sg)
			continue
		}
		flush()
		group = []segment{sg}
	}
	flush()
	for _, sg := range split {
		if n := len(group); n > 0 && sg.X0-group[n-1].X1-1 <= splitGap {
			group = append(group, sg)
			continue
		}
		flush()
		group = []segment{sg}
	}
	flush()
	sort.SliceStable(out, func(i, j int) bool { return out[i].rect.X0 < out[j].rect.X0 })
	return out
}

// sparseRows is the line of text inside a tall segment: the longest run of
// rows whose ink covers at most half of its width (letters on the bar, where
// a menu's rows are full), kept to the rows that carry most of that ink (the
// text's own rows, not a fringe of shadow or hover above and below it).
func sparseRows(px *Pixels, sg segment, fill rgb) ([2]int, bool) {
	w := sg.X1 - sg.X0 + 1
	counts := map[int]int{}
	var rows []int
	runLast := -1 << 30
	for y := sg.YMin; y <= sg.YMax; y++ {
		n := 0
		for x := sg.X0; x <= sg.X1; x++ {
			if dist(px.At(x, y), fill) > 60 {
				n++
			}
		}
		if n > 0 && n*2 <= w {
			counts[y] = n
			rows = append(rows, y)
		}
	}
	// The longest run of consecutive sparse rows.
	best, run := [2]int{0, -1}, -1
	for _, y := range append(rows, sg.YMax+2) {
		if run >= 0 && y-runLast != 1 {
			if y-run >= 5 && y-run > best[1]-best[0] {
				best = [2]int{run, y - 1}
			}
			run = -1
		}
		runLast = y
		if run < 0 {
			run = y
		}
	}
	if best[1] < best[0] {
		return best, false
	}
	// The text's rows: those with at least a fifth of the run's most ink,
	// around the densest row, grown by the rows whose ink lies only under (or
	// over) the text's own columns — the top of a capital, a descender — never
	// by a fringe spread over other columns (a shadow, a hover).
	maxN, maxY := 0, best[0]
	for y := best[0]; y <= best[1]; y++ {
		if counts[y] > maxN {
			maxN, maxY = counts[y], y
		}
	}
	y0, y1 := maxY, maxY
	for y0-1 >= best[0] && counts[y0-1]*5 >= maxN {
		y0--
	}
	for y1+1 <= best[1] && counts[y1+1]*5 >= maxN {
		y1++
	}
	core := make([]bool, w)
	for y := y0; y <= y1; y++ {
		for x := sg.X0; x <= sg.X1; x++ {
			if dist(px.At(x, y), fill) > 60 {
				core[x-sg.X0] = true
			}
		}
	}
	underText := func(y int) bool {
		any := false
		for x := sg.X0; x <= sg.X1; x++ {
			if dist(px.At(x, y), fill) > 60 {
				if !core[x-sg.X0] {
					return false
				}
				any = true
			}
		}
		return any
	}
	for k := 0; k < 4 && y0-1 >= sg.YMin && underText(y0-1); k++ {
		y0--
	}
	for k := 0; k < 4 && y1+1 <= sg.YMax && underText(y1+1); k++ {
		y1++
	}
	return [2]int{y0, y1}, y1-y0 >= 4
}

// barTextBudget is how long one bar's labels are read for: a few words are
// what a bar carries; a picture that passed for one is not read whole.
const barTextBudget = 8 * time.Second

// filledBoxOnBar reports whether a box on a bar is a filled rectangle of one
// colour other than the bar's fill (a button, a field): its dominant colour
// covers most of it and its corners are that colour. A logo or a picture has
// the bar's colour at its corners.
func filledBoxOnBar(px *Pixels, box Rect, fill rgb) (rgb, bool) {
	inner := box.Pad(1)
	if inner.W() < 4 || inner.H() < 4 {
		return rgb{}, false
	}
	f, share := regionColorShare(px, inner)
	if share < 0.5 || dist(f, fill) < 60 {
		return rgb{}, false
	}
	same := func(c rgb) bool { return dist(c, f) <= 40 }
	// The corners are looked at a little inside the box: a button's corners
	// are rounded, and the round is the bar's colour.
	inset := max(2, min(inner.W(), inner.H())/8)
	for _, q := range [][2]int{{inner.X0 + inset, inner.Y0 + inset}, {inner.X1 - 1 - inset, inner.Y0 + inset}, {inner.X0 + inset, inner.Y1 - 1 - inset}, {inner.X1 - 1 - inset, inner.Y1 - 1 - inset}} {
		if !same(px.At(q[0], q[1])) {
			return rgb{}, false
		}
	}
	return f, true
}

// probeBar reads the text of one coloured bar of the page and adds the page
// elements found on it: a link per word read (a navigation item is a link),
// a button for a filled box of its own colour with a centred label, and the
// row of text as a text block.
func (p pageTextProber) probeBar(ctx context.Context, obs *Observation, px *Pixels, page Rect, bar Rect, bg rgb, vocab map[string]bool, out *[]*Evidence) {
	fill, share := regionColorShare(px, bar)
	if share < 0.5 || dist(fill, bg) < 48 {
		return // not one colour: an image or a photo, not a bar with text on it
	}
	bands := textBands(px, bar, fill)
	deadline := time.Now().Add(barTextBudget)
	read := 0
	for _, band := range bands {
		if ctx.Err() != nil {
			return
		}
		if band.H() < 6 || read >= 6 || time.Now().After(deadline) {
			continue
		}
		labels := barLabels(px, band, fill)
		if len(labels) == 0 {
			continue
		}
		read++
		var rowTexts []string
		row := Rect{}
		for _, l := range labels {
			rd := readLine(px, l.rect, vocab)
			txt := strings.TrimSpace(rd.Text)
			if txt == "" {
				continue
			}
			rowTexts = append(rowTexts, txt)
			row = unionRect(row, l.rect)
			for _, w := range rd.Words {
				r := wordRect(w)
				if r.Area() == 0 {
					continue
				}
				var sb strings.Builder
				for _, it := range w {
					sb.WriteRune(it.s.best)
				}
				p.barWord(px, bar, fill, l, r, sb.String(), txt, vocab, out)
			}
		}
		if !row.Empty() && len(rowTexts) > 0 {
			rowText := strings.Join(rowTexts, " ")
			*out = append(*out, &Evidence{ConceptID: "web.page.text-block", ProberID: p.ID(), Conf: 0.62, Rect: row, At: time.Now(),
				Details: map[string]any{"text": rowText, "line": rowText, "bar": []int{int(fill.R), int(fill.G), int(fill.B)},
					"contentRect": rectDetails(row), "note": "a row of text on a coloured bar of the page"}})
		}
	}
}

// barWord adds the page element a word read on a bar is: a button when the
// word sits on a filled box of its own colour (centred in it, when the box
// was the one thing the band showed), a link otherwise.
func (p pageTextProber) barWord(px *Pixels, bar Rect, fill rgb, l barLabel, r Rect, raw, line string, vocab map[string]bool, out *[]*Evidence) {
	word := strings.Trim(raw, "()[]{}<>.,;:!?'\"")
	if len([]rune(word)) < 3 {
		return
	}
	box, bfill, ok := Rect{}, rgb{}, false
	if l.lone {
		// The label of a box is read against the box, and it is a button's
		// only when it sits centred in the box: a field's placeholder is
		// neither a button nor a link.
		box, bfill, ok = l.box, l.fill, l.rect.ContainsRect(r.Pad(-2)) && centredLabel(r, l.box)
		if !ok {
			return
		}
	} else {
		box, bfill, ok = buttonAround(px, r, fill, bar)
	}
	if ok {
		cc := nearestColorFamily(bfill)
		label := readButtonLabel(px, box, bfill, vocab)
		if label == "" {
			label = raw
		}
		*out = append(*out, &Evidence{ConceptID: "web.page.button", ProberID: p.ID(), Conf: 0.84, Rect: box, At: time.Now(),
			Details: map[string]any{"text": label, "word": label, "line": line, "row": line,
				"color": cc, "fill": []int{int(bfill.R), int(bfill.G), int(bfill.B)}, "bar": []int{int(fill.R), int(fill.G), int(fill.B)},
				"contentRect": rectDetails(box), "note": "a button on a coloured bar of the page (a filled box with a label)"}})
		return
	}
	rect := r.Pad(3).Clamp(px.obs.W, px.obs.H)
	*out = append(*out, &Evidence{ConceptID: "web.page.link", ProberID: p.ID(), Conf: 0.8, Rect: rect, At: time.Now(),
		Details: map[string]any{"text": raw, "word": word, "line": line, "row": line,
			"bar": []int{int(fill.R), int(fill.G), int(fill.B)}, "contentRect": rectDetails(r),
			"note": "a word written on a coloured bar of the page (a navigation item)"}})
}

// centredLabel reports whether a word lies near the middle of a box (a
// button's label is centred; a field's placeholder or a title is not).
func centredLabel(word, box Rect) bool {
	if box.W() <= 0 {
		return false
	}
	wx, _ := word.Center()
	bx, _ := box.Center()
	return abs64(wx-bx) <= box.W()/5
}
