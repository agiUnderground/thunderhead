package conceptspace

import (
	"context"
	"math"
	"sort"
	"strings"
	"time"
)

// ---- A described look: the colour staircase prober ------------------------------
//
// A request can describe what a thing looks like: "press on the orange button
// amd64", "click the little blue rectangle", "the green round button", "the
// red X". Such a thing is found by its look — the colour staircase samples the
// target area at ~100 jittered points (a small thing is not stepped over),
// re-randomises the phase and densifies where a pixel of the colour family
// turned up, grows the connected blob of the colour into its bounding box and
// grades it against the shape, kind and size the request described (connected
// colour blobs → bounding box → shape/size score). The family is a flavour of
// the colour (orange accepts yellow and gold, a button painted gold is
// "orange" enough); when nothing of the family turns up at the densest density
// the hue range is widened along the spectrum (neighbour colours are tried).
//
// The area is the window when the request names one, the web page's content
// when a browser page is the context (a look on a page is looked for on the
// page, never over the whole screen), else the whole screen.

type lookProber struct{}

func (lookProber) ID() string   { return "pixel.look" }
func (lookProber) Kind() string { return "pixel" }
func (lookProber) Desc() string {
	return "A described look (colour family, shape, size): a sparse jittered colour staircase (~100 probes) re-randomised and densified at the colour, connected colour blobs grown to boxes and scored by shape and size, hue widened along the spectrum when nothing of the family turns up."
}
func (lookProber) Needs() []string { return nil }

// lookBox is one thing a described look found: its bounding box, the colour
// family it was found by, the shape measured on its blob and how well it fits
// the description (0..1, the best first).
type lookBox struct {
	Rect      Rect
	Color     string
	ColorWord string
	Shape     string
	Fill      rgb
	Score     float64
	Text      string
}

func (p lookProber) Probe(ctx context.Context, obs *Observation, px *Pixels, scope Scope) ([]*Evidence, error) {
	s := scope.Space
	if s == nil || ctx.Err() != nil || px == nil || scope.ConceptID == "" {
		return nil, nil
	}
	hints := s.VisualHints()
	if hints == nil || len(hints.Colors) == 0 {
		return nil, nil
	}
	area := lookArea(ctx, obs, scope)
	if area.W() < 12 || area.H() < 12 {
		return nil, nil
	}
	boxes := findLooks(ctx, px, area, hints)
	if len(boxes) == 0 {
		return nil, nil
	}
	vocab := s.words()
	out := make([]*Evidence, 0, len(boxes))
	labelReads := 0
	for _, b := range boxes {
		fill := boxFillRGB(px, b.Rect)
		details := map[string]any{"look": "colour", "color": b.Color, "colorWord": b.ColorWord, "shape": b.Shape,
			"lookScore": round(b.Score, 2), "fill": boxFillColor(px, b.Rect), "contentRect": rectDetails(b.Rect),
			"note": "a thing of the described look (" + describeLook(hints) + ")"}
		// The label written on the box names it ("the orange button amd64"):
		// read against the box's own fill colour, so the box the request
		// names is the one picked. An X or a round blob carries no label.
		// The letter reader is costly, so only boxes of a button's size are
		// read (a band of the colour is not a button whatever is written on
		// it), and at most a dozen of them per look.
		if b.Shape != "x" && b.Rect.W() >= 20 && b.Rect.W() <= 320 && b.Rect.H() >= 12 && b.Rect.H() <= 90 && fill != (rgb{}) && labelReads < 12 {
			labelReads++
			if label := readButtonLabel(px, b.Rect, fill, vocab); label != "" {
				details["text"] = label
				details["word"] = label
			}
		}
		// A box that fits the description better is believed more: the
		// recognizer picks the best-fitting region among the candidates.
		conf := round(clamp(0.62+0.32*b.Score, 0.62, 0.94), 2)
		out = append(out, &Evidence{ConceptID: scope.ConceptID, ProberID: p.ID(), Conf: conf, Rect: b.Rect, At: time.Now(), Details: details})
	}
	return out, nil
}

// describeLook is the description in words ("approximate small blue
// rectangle").
func describeLook(h *VisualHints) string {
	if h == nil {
		return "look"
	}
	if s := h.Summary(); s != "" {
		return strings.TrimPrefix(s, "approximate ")
	}
	return "look"
}

// lookArea is where a described look is looked for: the scope's rectangle,
// else the window the request named (or the active one), else the web page
// shown when a browser page is the context, else the screen.
func lookArea(ctx context.Context, obs *Observation, scope Scope) Rect {
	if r := scope.Rect.Clamp(obs.W, obs.H); !r.Empty() && r.Area() < obs.W*obs.H*85/100 {
		return r
	}
	kind, win := "", ""
	if s := scope.Space; s != nil {
		kind, win = s.LookScope()
		if kind == "" {
			if h := s.VisualHints(); h != nil && h.Container == "window" {
				kind = "window"
			}
		}
	}
	if kind == "window" {
		if r := lookWindowRect(obs, win); !r.Empty() {
			return r
		}
	}
	if kind != "screen" {
		if s := scope.Space; s != nil {
			_ = s.ensureEvidence(ctx, obs, "web.page", 1)
			var page Rect
			for _, e := range obs.Evidence("web.page") {
				r := e.Rect.Clamp(obs.W, obs.H)
				if r.Empty() {
					continue
				}
				if page.Empty() {
					page = r
				} else {
					page = unionRect(page, r)
				}
			}
			if page.W() >= 120 && page.H() >= 60 {
				return page
			}
		}
	}
	return Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}
}

// lookWindowRect is the rectangle of the window a look is scoped to: the
// window whose class, instance or title names the program the request named
// ("the browser window", "the terminal window"), else the active window, else
// the topmost application window.
func lookWindowRect(obs *Observation, name string) Rect {
	needle := strings.ToLower(strings.TrimSpace(name))
	var active, top Rect
	topRank := -1
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.Width < 120 || w.Height < 80 {
			continue
		}
		r := w.rect().Clamp(obs.W, obs.H)
		if r.Empty() {
			continue
		}
		if needle != "" {
			hay := strings.ToLower(w.Class + " " + w.Instance + " " + w.Title)
			if strings.Contains(hay, needle) {
				return r
			}
		}
		if w.Active {
			active = r
		}
		rank := w.StackRank
		if rank == 0 {
			rank = 1
		}
		if rank >= topRank {
			topRank, top = rank, r
		}
	}
	if !active.Empty() {
		return active
	}
	return top
}

// colourFlavours are the colour families a described family accepts: the
// family itself and its neighbours on the spectrum — an orange button may be
// painted gold or yellow and still be called orange.
var colourFlavours = map[string][]string{
	"red":    {"red", "orange", "pink"},
	"orange": {"orange", "yellow", "red"},
	"yellow": {"yellow", "orange", "green"},
	"green":  {"green", "yellow", "cyan"},
	"cyan":   {"cyan", "green", "blue"},
	"blue":   {"blue", "cyan", "purple"},
	"purple": {"purple", "blue", "pink"},
	"pink":   {"pink", "purple", "red"},
	"brown":  {"brown", "orange", "red"},
	"black":  {"black", "gray"},
	"white":  {"white", "gray"},
	"gray":   {"gray", "white", "black"},
}

// colourMatchesFamily reports whether a pixel is of the family (any shade),
// with the hue range widened by widen degrees ("try nearby colours").
func colourMatchesFamily(c rgb, fam string, widen float64) bool {
	spec := colorFamilySpec(fam)
	h, s, v := rgbToHSV(c)
	if spec.achromatic {
		if v < spec.aVMin-0.14-widen/100 || v > spec.aVMax+0.14+widen/100 || s > spec.aSMax+0.10+widen/200 {
			return false
		}
		return true
	}
	if !hueInRange(h, spec.h0, spec.h1, 8+widen) {
		return false
	}
	if s < spec.sMin*0.5 || v < spec.vMin*0.5 || (spec.vMax > 0 && v > spec.vMax*1.15) {
		return false
	}
	return true
}

func colourMatchesAny(c rgb, fams []string, widen float64) bool {
	for _, f := range fams {
		if colourMatchesFamily(c, f, widen) {
			return true
		}
	}
	return false
}

// findLooks finds every thing in area that looks like the description: for
// each colour family the colour staircase runs, each connected blob found is
// grown to its bounding box and scored against the shape, kind and size
// hints; only what fits them is kept, the best-fitting first.
func findLooks(ctx context.Context, px *Pixels, area Rect, hints *VisualHints) []lookBox {
	if px == nil || hints == nil || len(hints.Colors) == 0 {
		return nil
	}
	area = area.Clamp(px.obs.W, px.obs.H)
	if area.W() < 8 || area.H() < 8 {
		return nil
	}
	var out []lookBox
	for _, h := range hints.Colors {
		if h.Family == "" {
			continue
		}
		for _, b := range colourBlobs(ctx, px, area, h, hints) {
			dup := false
			for _, o := range out {
				if o.Rect.IoU(b.Rect) > 0.3 {
					dup = true
					break
				}
			}
			if !dup {
				out = append(out, b)
			}
		}
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i].Score > out[j].Score })
	return out
}

// colourStaircase finds filled boxes of a colour family in area: sparse
// jittered probes first (~100 over the area), re-randomised and denser on
// each pass, and the hue widened along the spectrum when the family itself
// finds nothing. It stops at the first pass that finds a box.
func colourStaircase(ctx context.Context, px *Pixels, area Rect, hint VisualColorHint, hints *VisualHints) []Rect {
	var hs *VisualHints
	if hints != nil {
		cp := *hints
		cp.Colors = []VisualColorHint{hint}
		hs = &cp
	} else {
		hs = &VisualHints{Colors: []VisualColorHint{hint}, Approx: true}
	}
	var out []Rect
	for _, b := range colourBlobs(ctx, px, area, hint, hs) {
		out = append(out, b.Rect)
	}
	return out
}

// colourBlobs is the staircase for one colour: it samples the area at ~100
// jittered points, densifies where the colour turned up (a new phase each
// pass) and grows each connected blob of the colour into a box graded by the
// description.
func colourBlobs(ctx context.Context, px *Pixels, area Rect, hint VisualColorHint, hints *VisualHints) []lookBox {
	area = area.Clamp(px.obs.W, px.obs.H)
	if area.W() < 8 || area.H() < 8 || hint.Family == "" {
		return nil
	}
	fams := colourFlavours[hint.Family]
	if len(fams) == 0 {
		fams = []string{hint.Family}
	}
	maxW, maxH := 560, 200
	minW, minH := 12, 8
	if hints != nil {
		for _, sz := range hints.Sizes {
			switch sz.Size {
			case "small", "little", "tiny", "mini":
				maxW, maxH = min(maxW, 260), min(maxH, 110)
			case "large", "big", "huge", "giant":
				maxW, maxH = max(maxW, 900), max(maxH, 360)
				minW, minH = max(minW, 24), max(minH, 16)
			}
		}
	}
	rng := px.RNG()
	type pass struct {
		step  int
		widen float64
		fams  []string
		phase int // 0: the family itself, 1: its flavours, 2: the hue widened
	}
	// ~100 probes at 96 px spacing over a page-sized area; each pass is
	// re-randomised (a new phase) and denser. The family itself is looked
	// for first at every density; the neighbouring flavours of it (an orange
	// look takes yellow and gold, and as a last resort red) and then the hue
	// widened along the spectrum are tried only when the family itself found
	// nothing — on a page with gold buttons under a dark red navigation bar,
	// "the orange button" is a gold one, never a piece of the bar.
	own := []string{hint.Family}
	var passes []pass
	for _, st := range []int{96, 72, 48, 32, 20, 14} {
		passes = append(passes, pass{step: st, fams: own})
	}
	if len(fams) > 1 {
		for _, st := range []int{96, 48, 20, 14} {
			passes = append(passes, pass{step: st, fams: fams, phase: 1})
		}
	}
	passes = append(passes, pass{step: 14, widen: 12, fams: fams, phase: 2}, pass{step: 10, widen: 24, fams: fams, phase: 2})
	var boxes []lookBox
	var covered []Rect // every blob grown (kept or not), so later probes skip it
	added := 0
	for _, ps := range passes {
		if ctx.Err() != nil {
			return boxes
		}
		// The family (or an earlier phase) found them: the next phase is
		// not tried.
		if ps.phase > 0 && len(boxes) > 0 {
			break
		}
		ox, oy := area.X0, area.Y0
		if ps.step > 1 && rng != nil {
			ox += rng.Intn(ps.step)
			oy += rng.Intn(ps.step)
		}
		same := func(c rgb) bool { return colourMatchesAny(c, ps.fams, ps.widen) }
		added = 0
		for y := oy; y < area.Y1; y += ps.step {
			for x := ox; x < area.X1; x += ps.step {
				if !same(px.At(x, y)) {
					continue
				}
				known := false
				for _, b := range covered {
					if b.ContainsPoint(x, y) {
						known = true
						break
					}
				}
				if known {
					continue
				}
				box, count, ok := colourBlobAt(px, area, x, y, same, maxW, maxH)
				if !ok {
					continue
				}
				covered = append(covered, box.Pad(2))
				if box.W() < minW || box.H() < minH || box.W() > maxW || box.H() > maxH {
					continue
				}
				// Not a page-wide band (a heading rule, a coloured page
				// band): a thing the person described is part of what is on
				// the page.
				if box.W()*10 > area.W()*8 && box.H() < 40 {
					continue
				}
				dup := false
				for _, b := range boxes {
					if b.Rect.IoU(box) > 0.3 {
						dup = true
						break
					}
				}
				if dup {
					continue
				}
				score, shape, fits := lookFit(px, box, count, same, hints)
				if !fits {
					continue
				}
				boxes = append(boxes, lookBox{Rect: box, Color: hint.Family, ColorWord: hint.Word, Shape: shape, Score: score})
				added++
			}
		}
		// Once boxes are found, the denser passes look for the neighbours
		// the sparse ones stepped over; two dense passes that add nothing
		// mean the area is covered.
		if len(boxes) > 0 && ps.step <= 20 && added == 0 {
			break
		}
	}
	sort.SliceStable(boxes, func(i, j int) bool { return boxes[i].Score > boxes[j].Score })
	return boxes
}

// colourBlobAt grows the connected blob of the colour around (x,y) — a
// scanline flood fill inside the area, the way a person's eye follows one
// coloured shape — and returns its bounding box and how many pixels of the
// colour it covers. A blob wider or taller than maxW/maxH (a band the size of
// the page) is refused.
func colourBlobAt(px *Pixels, area Rect, x, y int, same func(rgb) bool, maxW, maxH int) (Rect, int, bool) {
	if !same(px.At(x, y)) {
		return Rect{}, 0, false
	}
	// The window the blob may occupy around the seed: a page-wide fill never
	// allocates or scans further than a blob could be.
	wx0, wy0 := max(area.X0, x-maxW+1), max(area.Y0, y-maxH+1)
	wx1, wy1 := min(area.X1, x+maxW), min(area.Y1, y+maxH)
	ww, wh := wx1-wx0, wy1-wy0
	if ww <= 0 || wh <= 0 {
		return Rect{}, 0, false
	}
	seen := make([]bool, ww*wh)
	idx := func(xx, yy int) int { return (yy-wy0)*ww + (xx - wx0) }
	inWin := func(xx, yy int) bool { return xx >= wx0 && xx < wx1 && yy >= wy0 && yy < wy1 }
	stack := [][2]int{{x, y}}
	minX, maxX, minY, maxY := x, x, y, y
	count := 0
	for len(stack) > 0 {
		p := stack[len(stack)-1]
		stack = stack[:len(stack)-1]
		sx, sy := p[0], p[1]
		if !inWin(sx, sy) || seen[idx(sx, sy)] || !same(px.At(sx, sy)) {
			continue
		}
		l := sx
		for l-1 >= wx0 && sx-l < maxW && !seen[idx(l-1, sy)] && same(px.At(l-1, sy)) {
			l--
		}
		r := sx
		for r+1 < wx1 && r-sx < maxW && !seen[idx(r+1, sy)] && same(px.At(r+1, sy)) {
			r++
		}
		for xx := l; xx <= r; xx++ {
			seen[idx(xx, sy)] = true
		}
		count += r - l + 1
		if l < minX {
			minX = l
		}
		if r > maxX {
			maxX = r
		}
		if sy < minY {
			minY = sy
		}
		if sy > maxY {
			maxY = sy
		}
		if maxX-minX+1 > maxW || maxY-minY+1 > maxH {
			return Rect{}, 0, false
		}
		for _, dy := range []int{-1, 1} {
			ny := sy + dy
			if ny < wy0 || ny >= wy1 {
				continue
			}
			inRun := false
			for xx := l; xx <= r; xx++ {
				if seen[idx(xx, ny)] {
					inRun = false
					continue
				}
				if same(px.At(xx, ny)) {
					if !inRun {
						stack = append(stack, [2]int{xx, ny})
						inRun = true
					}
				} else {
					inRun = false
				}
			}
		}
	}
	return Rect{X0: minX, Y0: minY, X1: maxX + 1, Y1: maxY + 1}, count, true
}

// lookFit grades a blob's bounding box against the shape, kind and size the
// description named: the fill share, how far the colour reaches the box's
// border, the corners and the diagonals tell a rectangle from a round thing
// or an X, and the box's size tells a little thing from a big one. It reports
// whether the blob fits the description at all and how well (0..1).
func lookFit(px *Pixels, box Rect, count int, same func(rgb) bool, hints *VisualHints) (float64, string, bool) {
	if box.W() < 6 || box.H() < 6 {
		return 0, "", false
	}
	fill := float64(count) / float64(box.Area())
	edge, corners, diag := blobEdges(px, box, same)
	aspect := float64(box.W()) / float64(max(1, box.H()))
	want := ""
	if hints != nil && len(hints.Shapes) > 0 {
		want = hints.Shapes[0].Shape
	} else if hints != nil {
		want = hints.Kind
	}
	var shapeScore float64
	var shape string
	var fits bool
	switch want {
	case "circle":
		shape = "circle"
		shapeScore, fits = scoreCircle(fill, edge, corners, aspect)
	case "rectangle", "square":
		shape = want
		shapeScore, fits = scoreRect(fill, edge)
		if fits && want == "square" {
			if aspect < 0.62 || aspect > 1.62 {
				fits = false
			} else {
				shapeScore = clamp01(shapeScore * clamp01(1-0.7*math.Abs(math.Log(aspect))))
			}
		}
	case "button":
		rs, rok := scoreRect(fill, edge)
		cs, cok := scoreCircle(fill, edge, corners, aspect)
		if rok {
			// A button is usually wider than tall: a square blob of the
			// colour is as likely an icon or a swatch as a button.
			rs *= 0.82 + 0.18*clamp01((aspect-1)/1.5)
			if aspect < 0.5 {
				rs -= 0.25 // a tall narrow strip is no button
			}
		}
		if cok {
			cs = clamp01(cs + 0.05)
		}
		switch {
		case rok && (!cok || rs >= cs) && rs >= 0.35:
			shape, shapeScore, fits = "rectangle", rs, true
		case cok && cs >= 0.5:
			shape, shapeScore, fits = "circle", cs, true
		}
	case "icon":
		shape = "icon"
		shapeScore, fits = scoreIcon(fill, diag, aspect)
	case "x":
		shape = "x"
		shapeScore, fits = scoreX(fill, edge, diag, aspect)
	case "":
		// No shape named: a filled thing, rectangular or round.
		shape = "rectangle"
		shapeScore, fits = scoreRect(fill, edge)
		if cs, cok := scoreCircle(fill, edge, corners, aspect); cok && (!fits || cs > shapeScore) {
			shape, shapeScore, fits = "circle", cs, true
		}
	default:
		shape = want
		shapeScore, fits = scoreRect(fill, edge)
	}
	if !fits {
		return 0, shape, false
	}
	if hints != nil && len(hints.Sizes) > 0 {
		sizeScore, sizeOK := scoreSize(hints, box.W(), box.H())
		if !sizeOK {
			return 0, shape, false
		}
		return clamp01(0.68*shapeScore + 0.32*sizeScore), shape, true
	}
	return clamp01(shapeScore), shape, true
}

// scoreRect grades a filled box: the colour covers most of its interior (a
// label's ink is the rest) and reaches all four sides.
func scoreRect(fill, edge float64) (float64, bool) {
	if edge < 0.32 || fill < 0.32 {
		return 0, false
	}
	return clamp01(0.5*clamp01(fill/0.8) + 0.5*edge), true
}

// scoreCircle grades a round thing: the middle is filled, the border is not
// (the box's edges and corners are the background around a circle) and the
// box is roughly square. A filled rectangle or a rounded square fails it.
func scoreCircle(fill, edge, corners, aspect float64) (float64, bool) {
	if fill < 0.35 || fill > 0.96 || edge > 0.8 {
		return 0, false
	}
	if aspect < 0.62 || aspect > 1.62 {
		return 0, false
	}
	s := 0.45*clamp01((fill-0.35)/0.4) + 0.35*(1-clamp01(edge/0.8)) + 0.20*(1-corners)
	return clamp01(s), s >= 0.5
}

// scoreX grades an X (or a cross): two diagonal strokes, a low fill share and
// the colour along both diagonals.
func scoreX(fill, edge, diag, aspect float64) (float64, bool) {
	if fill > 0.6 || diag < 0.5 {
		return 0, false
	}
	if aspect < 0.55 || aspect > 1.8 {
		return 0, false
	}
	s := 0.55*diag + 0.25*(1-clamp01(fill/0.5)) + 0.20*(1-clamp01(edge/0.5))
	return clamp01(s), s >= 0.5
}

// scoreIcon grades an icon: a compact picture, roughly square, filled (or an
// X-like glyph), never a long strip.
func scoreIcon(fill, diag, aspect float64) (float64, bool) {
	if aspect < 0.45 || aspect > 2.2 {
		return 0, false
	}
	if fill < 0.22 && diag < 0.5 {
		return 0, false
	}
	fillness := math.Max(fill, diag*0.75)
	fit := clamp01(1 - math.Abs(math.Log(aspect))/math.Log(2.2))
	return clamp01(0.55*fit + 0.45*clamp01(fillness/0.6)), true
}

// scoreSize grades a box's size against the size words of the description:
// "little"/"small" keeps only small things, "big"/"large" only big ones.
func scoreSize(hints *VisualHints, w, h int) (float64, bool) {
	if hints == nil || len(hints.Sizes) == 0 {
		return 1, true
	}
	best, ok := 0.0, false
	for _, sz := range hints.Sizes {
		switch sz.Size {
		case "small", "little", "tiny", "mini":
			if w > 260 || h > 110 {
				continue
			}
			m := float64(max(w, h))
			ok = true
			if s := clamp01(1 - (m-90)/170); s > best {
				best = s
			}
		case "large", "big", "huge", "giant":
			if w < 80 && h < 50 {
				continue
			}
			m := float64(max(w, h))
			ok = true
			if s := clamp01(0.55 + (m-90)/240); s > best {
				best = s
			}
		case "wide":
			if w >= 48 && w >= h*2 {
				best, ok = 1, true
			}
		case "narrow", "tall":
			if h >= w {
				best, ok = 1, true
			}
		}
	}
	if !ok {
		return 0, false
	}
	return clamp01(best), true
}

// blobEdges measures a blob's box: the share of its border (1 px inside the
// box) that is the colour, the share of its corners (at an inset inside any
// rounding) and the share of its two diagonals. A filled rectangle has all
// three; a round thing has the diagonals but neither the border nor the
// corners; an X has the diagonals and low fill.
func blobEdges(px *Pixels, box Rect, same func(rgb) bool) (edge, corners, diag float64) {
	n, hit := 0, 0
	for i := 0; i < 16; i++ {
		x := box.X0 + 1 + i*(box.W()-3)/15
		y := box.Y0 + 1 + i*(box.H()-3)/15
		for _, q := range [][2]int{{x, box.Y0 + 1}, {x, box.Y1 - 2}, {box.X0 + 1, y}, {box.X1 - 2, y}} {
			n++
			if same(px.At(q[0], q[1])) {
				hit++
			}
		}
	}
	if n > 0 {
		edge = float64(hit) / float64(n)
	}
	ci := max(2, min(box.W(), box.H())/10)
	cn, ch := 0, 0
	for _, q := range [][2]int{{box.X0 + ci, box.Y0 + ci}, {box.X1 - 1 - ci, box.Y0 + ci}, {box.X0 + ci, box.Y1 - 1 - ci}, {box.X1 - 1 - ci, box.Y1 - 1 - ci}} {
		cn++
		if q[0] >= box.X0 && q[0] < box.X1 && q[1] >= box.Y0 && q[1] < box.Y1 && same(px.At(q[0], q[1])) {
			ch++
		}
	}
	if cn > 0 {
		corners = float64(ch) / float64(cn)
	}
	dn, dh := 0, 0
	for i := 1; i < 13; i++ {
		x1 := box.X0 + i*box.W()/13
		y1 := box.Y0 + i*box.H()/13
		x2 := box.X1 - 1 - i*box.W()/13
		y2 := box.Y0 + i*box.H()/13
		for _, q := range [][2]int{{x1, y1}, {x2, y2}} {
			dn++
			if same(px.At(q[0], q[1])) {
				dh++
			}
		}
	}
	if dn > 0 {
		diag = float64(dh) / float64(dn)
	}
	return edge, corners, diag
}

// boxFillRGB is the mean colour of a box's samples (its fill) as an rgb.
func boxFillRGB(px *Pixels, r Rect) rgb {
	cc := boxFillColor(px, r)
	if len(cc) < 3 {
		return rgb{}
	}
	return rgb{uint8(cc[0]), uint8(cc[1]), uint8(cc[2])}
}

// boxFillColor is the mean colour of a box's samples (its fill, for the
// report).
func boxFillColor(px *Pixels, r Rect) []int {
	if r.W() <= 0 || r.H() <= 0 {
		return nil
	}
	var sr, sg, sb, n int
	for j := 0; j < 3; j++ {
		y := r.Y0 + (2*j+1)*r.H()/6
		for i := 0; i < 5; i++ {
			x := r.X0 + (2*i+1)*r.W()/10
			c := px.At(x, y)
			sr, sg, sb, n = sr+int(c.R), sg+int(c.G), sb+int(c.B), n+1
		}
	}
	if n == 0 {
		return nil
	}
	return []int{sr / n, sg / n, sb / n}
}
