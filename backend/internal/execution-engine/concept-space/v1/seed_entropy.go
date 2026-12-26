package conceptspace

import (
	"strconv"
	"strings"
)

// ---- What visual concepts approximate: entropy and size --------------------------
//
// Every visual concept carries the entropy an instance of it approximates
// and the size it approximates; the entropy is a key into the concept space.
// Leaf concepts are not leaves: what a thing is made of, in each context it
// is known in, branches below it (a color is a wavelength in physics and a
// typed value in a digital system), down to the raw values and, for what is
// recognized on screen, to the prober that recognizes it and the validator
// that confirms it.

func entropyOf(typical, tolerance float64) conceptOpt {
	return func(c *Concept) { c.Entropy = &EntropyProfile{Typical: typical, Tolerance: tolerance, Granularity: 2} }
}

func geometryOf(wmin, wmax, hmin, hmax int, aspect float64) conceptOpt {
	return func(c *Concept) {
		c.Geometry = &GeometryProfile{WMin: wmin, WMax: wmax, HMin: hmin, HMax: hmax, Aspect: aspect}
	}
}

// seedEntropyAndStructure gives the visual concepts their approximate entropy
// and geometry, branches the leaf concepts below what they are, and hangs the
// recognition of a glyph from its concept: prober, bounding-box entropy,
// validator with its granularity and raw arguments.
func seedEntropyAndStructure(g *Graph) {
	add := func(id, name, desc, kind string, opts ...conceptOpt) {
		c := &Concept{ID: id, Name: name, Description: desc, Kind: kind}
		for _, o := range opts {
			o(c)
		}
		g.AddConcept(c)
	}
	e := g.AddEdge

	// ---- Contexts and what a color is made of in each -----------------------
	add("ctx.real-world", "real world context", "the physical world, outside computers", KindAbstract, assumed(0.9), hidden())
	add("ctx.digital", "digital systems context", "computers and their displays: everything is numbers here", KindAbstract, assumed(0.9), hidden())
	add("physical.wave-length", "wave length", "the length of the light wave a color is", KindAbstract, assumed(0.5), aliases("wave length", "wavelength"))
	add("measure.value", "value", "how much a measure is", KindAbstract, assumed(0.5), hidden())
	add("measure.raw-interval", "raw interval", "a measure known only between two bounds", KindAbstract, assumed(0.5), hidden())
	add("type.integer", "integer type", "a whole number stored in a computer", KindAbstract, assumed(0.5), aliases("integer type", "integer"))
	add("measure.typed-range", "typed value range", "a value stored as a type between its smallest and largest possible numbers", KindAbstract, assumed(0.5), hidden())
	add("measure.raw-values", "raw values", "the numbers themselves, as stored", KindAbstract, assumed(0.5), hidden())
	e("color", "ctx.real-world", RelHasPart, 0.9, map[string]any{"note": "in physics a color is a wave length", "structural": true})
	e("color", "ctx.digital", RelHasPart, 0.9, map[string]any{"note": "on a screen a color is a number per channel", "structural": true})
	e("physical.wave-length", "measure.value", RelHasPart, 0.95, map[string]any{"note": "a wave length has a value"})
	e("measure.value", "measure.raw-interval", RelHasPart, 0.9, map[string]any{"note": "known as an interval", "args": []any{"integer", "integer"}})
	e("measure.typed-range", "type.integer", RelHasPart, 0.95, map[string]any{"note": "both bounds are integers", "args": []any{"integer type", "integer type"}})
	e("type.integer", "measure.raw-values", RelHasPart, 0.9, map[string]any{"note": "what an integer is: its values", "args": []any{0, 255}})
	e("measure.typed-range", "measure.raw-values", RelHasPart, 0.9, map[string]any{"note": "the range's raw values", "args": []any{0, 255}})

	// Every color branches into both chains with its own numbers.
	for _, c := range []struct {
		id, nm string
		lo, hi int
	}{
		{"color.red", "red", 620, 750}, {"color.orange", "orange", 590, 620}, {"color.yellow", "yellow", 570, 590},
		{"color.green", "green", 495, 570}, {"color.blue", "blue", 450, 495}, {"color.purple", "purple", 380, 450},
	} {
		cid := "color.wave-length." + c.nm
		add(cid, c.nm+" wave length", "the wave length of "+c.nm+" light", KindAbstract, assumed(0.5), aliases(c.nm+" wave length"), hidden())
		e(c.id, cid, RelHasPart, 0.9, map[string]any{"note": "in the real world", "context": "real-world"})
		e(cid, "physical.wave-length", RelIsA, 0.95, nil)
		e(cid, "measure.value", RelHasPart, 0.95, map[string]any{"note": "its value, in nanometers", "args": []any{c.lo, c.hi}})
		// The digital side: what the display stores for this color.
		if rgb, ok := g.concepts[c.id].Attributes["rgb"]; ok {
			e(c.id, "measure.typed-range", RelHasPart, 0.9, map[string]any{"note": "on a screen: " + toStr(rgb) + " — three integers", "context": "digital", "args": rgbArgs(toStr(rgb))})
		}
	}
	// The other colors: white, black and the greys have no wave length of
	// their own (they are mixtures or the absence of light) — only values.
	for _, id := range []string{"color.black", "color.white", "color.grey", "color.light-grey", "color.dark-grey", "color.brown"} {
		if c, ok := g.concepts[id]; ok {
			if rgb, ok := c.Attributes["rgb"]; ok {
				e(id, "measure.typed-range", RelHasPart, 0.9, map[string]any{"note": "on a screen: " + toStr(rgb) + " — three integers; no single wave length (a mixture, or no light)", "context": "digital", "args": rgbArgs(toStr(rgb))})
			}
		}
	}

	// ---- Primitive geometry forms -------------------------------------------
	add("geo.primitive-form", "primitive geometry form", "one of the basic forms every shape on screen is made of", KindGeo, assumed(0.5), aliases("primitive geometry form", "primitive form"))
	for _, id := range []string{"geo.rectangle", "geo.square", "geo.ring"} {
		if _, ok := g.concepts[id]; ok {
			e(id, "geo.primitive-form", RelIsA, 0.95, nil)
		}
	}
	// A number pad is made of buttons — the generic button, of which the digit
	// and operation buttons are the kinds by place; a button is a primitive
	// geometry form (a rectangle) carrying something (a label, an icon).
	if _, ok := g.concepts["desktop.number-pad"]; ok {
		e("desktop.number-pad", "desktop.press-button", RelHasPart, 0.9, map[string]any{"note": "made of buttons: the digit and operation buttons are its buttons by kind and place"})
	}
	e("desktop.press-button", "geo.primitive-form", RelHasPart, 0.9, map[string]any{"note": "a button is a primitive geometry form — a rectangle — with something on it"})
	e("desktop.press-button", "desktop.label", RelShows, 0.8, map[string]any{"optional": true, "note": "usually a label: a word or a glyph"})

	// ---- Glyphs: what recognizes a symbol and what confirms it -------------
	add("symbol.glyph", "glyph", "the written form of one letter, digit or symbol: what text is made of", KindSymbol, assumed(0.5), aliases("glyph", "letter form"))
	e("desktop.label", "symbol.glyph", RelHasPart, 0.9, map[string]any{"note": "a label is made of glyphs", "structural": true})
	add("prober.letters", "letter form prober", "reads letter forms geometrically from pixels (no templates, no OCR) and names the concepts the text mentions", KindProber, assumed(0.5), aliases("letter form prober"), hidden())
	add("validator.entropy", "entropy validator", "confirms a glyph by the entropy inside its bounding box, compared with the concept's raw ink grid at a granularity that can be changed", KindValidator, assumed(0.5), aliases("entropy validator"), hidden(),
		attr("modifiable", true), attr("granularity", []any{4, 3}))
	add("measure.bbox-entropy", "bounding box entropy", "the entropy (bits) measured inside a thing's bounding box", KindMeasure, assumed(0.5), aliases("bounding box entropy"), hidden())
	e("validator.entropy", "measure.bbox-entropy", RelMeasures, 0.95, map[string]any{"note": "what it measures"})
	e("validator.entropy", "measure.raw-values", RelHasPart, 0.9, map[string]any{"note": "its argument list: the ink share of each cell of the grid", "structural": true})

	ref, _ := GlyphReference()
	byRune := map[rune]ReferenceGlyph{}
	if ref != nil {
		for _, rg := range ref.Glyphs {
			byRune[rg.Rune] = rg
		}
	}
	// symbolFor adds (once) the glyph concept of a rune, hung below what
	// shows it: the specialized prober that reads it, the bounding box
	// entropy, and the entropy validator with its raw arguments.
	symbolFor := func(r rune) string {
		id := "symbol." + symbolID(r)
		if _, ok := g.concepts[id]; ok {
			return id
		}
		name, desc := "glyph "+string(r), "the written form of "+string(r)
		if r >= '0' && r <= '9' {
			name, desc = "digit "+string(r), "the written digit "+string(r)
		} else if strings.ContainsRune("+-*/=.(),%×÷−", r) {
			name, desc = "sign "+string(r), "the written sign "+string(r)
		}
		var opts []conceptOpt
		if rg, ok := byRune[r]; ok {
			opts = append(opts, entropyOf(rg.Spatial, 0.25), geometryOf(max(2, rg.W-2), rg.W+6, max(4, rg.H-3), scaleRef(rg.H, 48)+6, aspectOf(rg.W, rg.H)),
				attr("inkGrid", rg.Grid), attr("gridGranularity", []any{4, 3}), attr("dualEntropy", rg.Entropy), attr("spatialEntropy", rg.Spatial))
		} else {
			opts = append(opts, entropyOf(0.9, 0.2), geometryOf(3, 48, 5, 52, 0.6))
		}
		// What the sign is made of as geometric primitives (strokes across and
		// down, diagonals, dots): the sign reader reads it off the concept.
		if sh, ok := glyphShapes[r]; ok {
			opts = append(opts, attr("glyphShape", sh))
		}
		add(id, name, desc, KindSymbol, append(opts, aliases(string(r)), assumed(0.5), hidden(), attr("glyph", string(r)))...)
		if r >= '0' && r <= '9' || strings.ContainsRune("+-*/=.(),%×÷−", r) {
			// A digit or an operator read on screen is a thing to show: the
			// written 7 is labelled as the written 7 (the key it sits in is
			// another thing, the digit button).
			if c, ok := g.concepts[id]; ok {
				c.Hidden, c.Salient = false, true
				c.Probers = append(c.Probers, "pixel.letters")
			}
		}
		if r >= '0' && r <= '9' {
			e(id, "digit", RelIsA, 0.95, nil)
		}
		e(id, "symbol.glyph", RelIsA, 0.95, nil)
		e(id, "measure.bbox-entropy", RelHasPart, 0.9, map[string]any{"note": "measured inside its bounding box", "structural": true})
		e(id, "prober.letters", RelProbedBy, 0.95, map[string]any{"note": "the specialized prober that reads it"})
		e(id, "validator.entropy", RelValidatedBy, 0.95, map[string]any{"note": "its bounding-box entropy against its raw ink grid", "granularity": []any{4, 3}, "args": inkGridOf(byRune, r)})
		return id
	}
	// The calculator's digit buttons show a digit: button → primitive form →
	// rectangle; button → digit → the glyph → prober → bounding-box entropy
	// → entropy validator (granularity + raw arguments).
	for d := 0; d <= 9; d++ {
		btn := "desktop.button-digit-" + strconv.Itoa(d)
		if _, ok := g.concepts[btn]; !ok {
			continue
		}
		sym := symbolFor(rune('0' + d))
		// digit button → digit → "7": the button carries the glyph (through its label).
		e(btn, sym, RelHasPart, 0.9, map[string]any{"note": "the digit it shows — the glyph on its label", "via": "desktop.label", "structural": true})
		e(btn, "geo.rectangle", RelHasShape, 0.95, map[string]any{"hard": true, "attr": "shape", "value": "rectangle", "note": "a button is a rectangle: the primitive form of every control"})
	}
	// The signs a calculator's keys show are glyphs too (read by the same
	// masks as the digits): + − × ÷ = . ( ) , % and the sign-change key.
	for _, r := range "+-*/=.(),%×÷−" {
		symbolFor(r)
	}
	// The kinds of glyphs a label is made of hang under the generic glyph.
	for _, r := range "abcde" {
		symbolFor(r)
	}

	// ---- Approximate entropy and size of the visual concepts ----------------
	// Color entropy (bits) an instance measures, the spread tolerated, and
	// the size it has on a 1920×1080 screen.
	profiles := map[string]struct {
		e, tol         float64
		w0, w1, h0, h1 int
		aspect         float64
	}{
		"display":               {e: 3.5, tol: 2.0, w0: 1280, w1: 3840, h0: 720, h1: 2160, aspect: 1.78},
		"desktop":               {e: 2.5, tol: 2.0, w0: 1280, w1: 3840, h0: 720, h1: 2160, aspect: 1.78},
		"desktop.window":        {e: 3.0, tol: 2.0, w0: 160, w1: 3840, h0: 100, h1: 2160, aspect: 1.4},
		"desktop.window-header": {e: 2.0, tol: 1.2, w0: 160, w1: 3840, h0: 20, h1: 60, aspect: 20},
		"desktop.window-button": {e: 0.6, tol: 0.5, w0: 12, w1: 60, h0: 12, h1: 40, aspect: 1.0},
		"desktop.panel":         {e: 1.8, tol: 1.5, w0: 200, w1: 3840, h0: 20, h1: 80, aspect: 24},
		"desktop.panel-button":  {e: 1.4, tol: 0.9, w0: 20, w1: 400, h0: 20, h1: 60, aspect: 3},
		"desktop.label":         {e: 2.3, tol: 0.6, w0: 8, w1: 800, h0: 6, h1: 60, aspect: 6},
		"desktop.text-area":     {e: 2.6, tol: 0.8, w0: 40, w1: 1900, h0: 12, h1: 1000, aspect: 1.5},
		"desktop.button":        {e: 0.8, tol: 0.6, w0: 16, w1: 400, h0: 14, h1: 120, aspect: 2.5},
		"desktop.press-button":  {e: 0.7, tol: 0.6, w0: 16, w1: 200, h0: 14, h1: 80, aspect: 1.6},
		"desktop.icon":          {e: 2.4, tol: 1.5, w0: 12, w1: 128, h0: 12, h1: 128, aspect: 1.0},
		"desktop.launcher":      {e: 2.2, tol: 1.5, w0: 16, w1: 96, h0: 16, h1: 96, aspect: 1.0},
		"desktop.menu":          {e: 2.0, tol: 1.2, w0: 80, w1: 800, h0: 40, h1: 900, aspect: 0.6},
		"desktop.dialog":        {e: 2.2, tol: 1.4, w0: 200, w1: 1200, h0: 80, h1: 800, aspect: 1.3},
		"desktop.prompt":        {e: 2.2, tol: 0.7, w0: 30, w1: 800, h0: 8, h1: 40, aspect: 12},
		"desktop.output":        {e: 2.6, tol: 0.8, w0: 40, w1: 1900, h0: 12, h1: 1000, aspect: 1.5},
		"desktop.cursor":        {e: 0.3, tol: 0.5, w0: 6, w1: 48, h0: 6, h1: 48, aspect: 1.0},
		"background":            {e: 0.2, tol: 0.6, w0: 100, w1: 3840, h0: 100, h1: 2160, aspect: 1.78},
		"desktop.number-pad":    {e: 1.2, tol: 0.8, w0: 80, w1: 400, h0: 100, h1: 500, aspect: 0.9},
		"desktop.display-area":  {e: 1.6, tol: 0.9, w0: 60, w1: 600, h0: 16, h1: 80, aspect: 8},
		"geo.rectangle":         {e: 1.0, tol: 1.5, w0: 8, w1: 3840, h0: 8, h1: 2160, aspect: 1.0},
		"ui.resize-handle":      {e: 0.4, tol: 0.5, w0: 6, w1: 24, h0: 6, h1: 24, aspect: 1.0},
	}
	for id, p := range profiles {
		c, ok := g.concepts[id]
		if !ok {
			continue
		}
		c.Entropy = &EntropyProfile{Typical: p.e, Tolerance: p.tol, Granularity: 2}
		c.Geometry = &GeometryProfile{WMin: p.w0, WMax: p.w1, HMin: p.h0, HMax: p.h1, Aspect: p.aspect}
	}
	// What is recognized by its entropy: text and text-like things carry the
	// entropy prober, so a high-entropy area appearing anywhere is a
	// candidate for them before anything reads it.
	if c, ok := g.concepts["desktop.label"]; ok {
		c.Probers = append(c.Probers, "pixel.entropy")
	}
	// Colors have no structure of their own: the least entropy there is.
	for _, c := range g.Concepts() {
		if c.Kind == KindColor && c.Entropy == nil {
			c.Entropy = &EntropyProfile{Typical: 0.0, Tolerance: 0.3, Granularity: 2}
		}
	}
}

func symbolID(r rune) string {
	if r >= '0' && r <= '9' {
		return "digit-" + string(r)
	}
	if r >= 'a' && r <= 'z' || r >= 'A' && r <= 'Z' {
		return "letter-" + string(r)
	}
	return "char-" + strconv.Itoa(int(r))
}

func inkGridOf(byRune map[rune]ReferenceGlyph, r rune) []any {
	rg, ok := byRune[r]
	if !ok {
		return []any{}
	}
	out := make([]any, len(rg.Grid))
	for i, v := range rg.Grid {
		out[i] = v
	}
	return out
}

func scaleRef(h, to int) int { return h * to / 24 }

func aspectOf(w, h int) float64 {
	if h <= 0 {
		return 1
	}
	return round(float64(w)/float64(h), 2)
}

func toStr(v any) string {
	s, _ := v.(string)
	return s
}

// rgbArgs turns "#rrggbb" into the three integers a display stores.
func rgbArgs(hex string) []any {
	c, ok := parseHexColor(hex)
	if !ok {
		return []any{}
	}
	return []any{int(c.R), int(c.G), int(c.B)}
}
