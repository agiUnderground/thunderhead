package conceptspace

import (
	"context"
	"time"
)

// ---- A described look: the colour staircase prober ------------------------------
//
// A request can describe what a thing looks like: "press on the orange button
// amd64", "click the little green square". Such a thing is found by its
// colour — the colour staircase samples the target area at ~100 jittered
// points (a small thing is not stepped over), re-randomises the phase and
// densifies where a pixel of the colour family turned up, grows the cluster
// into a box and confirms it is filled. The family is a flavour of the colour
// (orange accepts yellow and gold, a button painted gold is "orange" enough);
// when nothing of the family turns up at the densest density the hue range is
// widened along the spectrum (neighbour colours are tried).
//
// The area is the web page's content when a browser page is the context — a
// look on a page is looked for on the page, never over the whole screen —
// else the scope's rectangle, else the screen.

type lookProber struct{}

func (lookProber) ID() string   { return "pixel.look" }
func (lookProber) Kind() string { return "pixel" }
func (lookProber) Desc() string {
	return "A described look (colour family, shape, size): a sparse jittered colour staircase (~100 probes) re-randomised and densified at the colour, hue widened along the spectrum when nothing of the family turns up."
}
func (lookProber) Needs() []string { return nil }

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
	var out []*Evidence
	seen := map[Rect]bool{}
	vocab := s.words()
	read := 0
	for _, h := range hints.Colors {
		for _, box := range colourStaircase(ctx, px, area, h, hints) {
			if seen[box] {
				continue
			}
			seen[box] = true
			details := map[string]any{"look": "colour", "color": h.Family, "colorWord": h.Word, "shape": "rectangle",
				"fill": boxFillColor(px, box), "contentRect": rectDetails(box),
				"note": "a thing of the described look (" + h.Family + ")"}
			// The label written on the box names it ("the orange button
			// amd64"): read against the box's own fill colour, so the box
			// the request names is the one picked. The letter reader is
			// costly, so only boxes of a button's size are read (a band of
			// the colour is not a button whatever is written on it), and at
			// most a dozen of them per look.
			if fill := boxFillRGB(px, box); fill != (rgb{}) && read < 12 && box.W() <= 320 && box.H() <= 90 {
				read++
				if label := readButtonLabel(px, box, fill, vocab); label != "" {
					details["text"] = label
					details["word"] = label
				}
			}
			out = append(out, &Evidence{ConceptID: scope.ConceptID, ProberID: p.ID(), Conf: 0.8, Rect: box, At: time.Now(), Details: details})
		}
	}
	return out, nil
}

// lookArea is where a described look is looked for: the scope's rectangle
// (the page a page concept lives on), else the web page shown in the browser
// when one is the context, else the screen.
func lookArea(ctx context.Context, obs *Observation, scope Scope) Rect {
	if r := scope.Rect.Clamp(obs.W, obs.H); !r.Empty() && r.Area() < obs.W*obs.H*85/100 {
		return r
	}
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
	return Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}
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

// colourStaircase finds filled boxes of a colour family in area: sparse
// jittered probes first (~100 over the area), re-randomised and denser on
// each pass. The family itself is looked for first at every density; the
// neighbouring flavours of it (an orange look takes yellow and gold, and as
// a last resort red) and then the hue widened along the spectrum are tried
// only when the family itself found nothing — on a page with gold buttons
// under a dark red navigation bar, "the orange button" is a gold one, never
// a piece of the bar. It stops at the first phase that finds a box.
func colourStaircase(ctx context.Context, px *Pixels, area Rect, hint VisualColorHint, hints *VisualHints) []Rect {
	area = area.Clamp(px.obs.W, px.obs.H)
	if area.W() < 8 || area.H() < 8 || hint.Family == "" {
		return nil
	}
	fams := colourFlavours[hint.Family]
	if len(fams) == 0 {
		fams = []string{hint.Family}
	}
	minW, maxW, minH, maxH := 12, 520, 8, 160
	if hints != nil {
		for _, sz := range hints.Sizes {
			switch sz.Size {
			case "small", "little", "tiny", "mini":
				maxW, maxH = min(maxW, 260), min(maxH, 90)
			case "large", "big", "huge", "giant":
				minW, minH = max(minW, 40), max(minH, 24)
			}
		}
	}
	rng := px.RNG()
	// A shape that says square or round lets a thing be as tall as it is wide;
	// otherwise a thing to press is no tall sliver.
	squareish := false
	if hints != nil {
		for _, sh := range hints.Shapes {
			switch sh.Shape {
			case "square", "circle", "round", "box", "cube":
				squareish = true
			}
		}
	}
	type pass struct {
		step  int
		widen float64
		fams  []string
		phase int // 0: the family itself, 1: its flavours, 2: the hue widened
	}
	// ~100 probes at 96 px spacing over a page-sized area; each pass is
	// re-randomised and denser. The family itself at every density first,
	// then the same with its neighbouring flavours, then the hue widened.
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
	var boxes []Rect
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
				box, ok := colourBoxAt(px, area, x, y, same, minW, maxW, minH, maxH, squareish)
				if !ok {
					continue
				}
				dup := false
				for _, b := range boxes {
					if b.IoU(box) > 0.3 {
						dup = true
						break
					}
				}
				if !dup {
					boxes = append(boxes, box)
					added++
				}
			}
		}
		// Once boxes are found, the denser passes look for the neighbours
		// the sparse ones stepped over; two dense passes that add nothing
		// mean the area is covered.
		if len(boxes) > 0 && ps.step <= 20 && added == 0 {
			break
		}
	}
	return boxes
}

// colourBoxAt grows the filled box of the colour around a point inside it and
// confirms its shape: a filled rectangle of a plausible size (not a page-wide
// band, not a stray pixel).
func colourBoxAt(px *Pixels, area Rect, x, y int, same func(rgb) bool, minW, maxW, minH, maxH int, squareish bool) (Rect, bool) {
	box := growFilledBox(px, area, x, y, same)
	if box.W() < minW || box.H() < minH || box.W() > maxW || box.H() > maxH {
		return Rect{}, false
	}
	// A box is filled: the colour covers most of it (a label's ink is the
	// rest); an outline or a texture is not.
	if fillShare(px, box, same) < 0.45 {
		return Rect{}, false
	}
	// It is one flat colour: a button is painted in one shade, while a piece
	// of a picture or a logo of the family's hue is a gradient whose samples
	// agree with no single colour (the red daemon's orange highlights are not
	// "the orange button").
	if _, share := regionColorShare(px, box); share < 0.55 {
		return Rect{}, false
	}
	// It lies on something of one other colour (the page's paper, a bar): a
	// piece of a picture is surrounded by the picture's other colours.
	if around, share := ringColorShare(px, box); share < 0.6 || same(around) {
		return Rect{}, false
	}
	// A thing to press is no tall sliver: unless the shape says square or
	// round, it is at least as wide as it is tall (a tall run of a picture's
	// highlights is not a button).
	if !squareish && box.W()*10 < box.H()*9 {
		return Rect{}, false
	}
	// Its corners carry the colour too (a filled rectangle, round or square).
	ok := 0
	for _, q := range [][2]int{{box.X0 + 1, box.Y0 + 1}, {box.X1 - 2, box.Y0 + 1}, {box.X0 + 1, box.Y1 - 2}, {box.X1 - 2, box.Y1 - 2}} {
		if same(px.At(q[0], q[1])) {
			ok++
		}
	}
	if ok < 3 {
		return Rect{}, false
	}
	// Not a page-wide band (a heading rule, a coloured page band): a thing
	// the person described as clickable is part of what is on the page.
	if box.W()*10 > area.W()*8 && box.H() < 40 {
		return Rect{}, false
	}
	return box, true
}

// ringColorShare is the dominant colour of the samples just outside a box
// (3 px past its edges) and the share of them it covers: what the box lies
// on.
func ringColorShare(px *Pixels, box Rect) (rgb, float64) {
	const gap = 3
	var samples []rgb
	add := func(x, y int) {
		if x >= 0 && y >= 0 && x < px.obs.W && y < px.obs.H {
			samples = append(samples, px.At(x, y))
		}
	}
	for x := box.X0 - gap; x <= box.X1+gap; x += 4 {
		add(x, box.Y0-gap)
		add(x, box.Y1+gap-1)
	}
	for y := box.Y0 - gap; y <= box.Y1+gap; y += 4 {
		add(box.X0-gap, y)
		add(box.X1+gap-1, y)
	}
	if len(samples) < 8 {
		return rgb{}, 0
	}
	cs := dominantOf(samples, 28)
	return cs.Color, cs.Share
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
