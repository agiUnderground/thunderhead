package conceptspace

import (
	"context"
	"fmt"
	"math"
	"sort"
	"strings"
	"time"
)

// ---- Entropy of an area --------------------------------------------------------
//
// The entropy of an area is the Shannon entropy (bits) of the distribution
// of what its pixels are. Two spellings of it are kept, because they tell
// different things apart:
//
//   - color entropy: over color classes (3 bits per channel). One solid color
//     → 0; text (ink over a solid ground) → about 1 bit; a photo → 3–6 bits.
//   - dual entropy: over ink versus ground, the ground being the dominant
//     color family. This is the one that characterizes a glyph or a line of
//     text: 0 (nothing but ground) … 1 (half ink).
//
// Every visual concept carries the entropy an instance of it approximates
// (Concept.Entropy) and the size it approximates (Concept.Geometry). The
// entropy is a key into the concept space: an area of a given entropy, in a
// given context, is closest to the concepts whose entropy is nearest.

// EntropyProfile is a concept's approximate entropy: what an instance of it
// measures, how far it may be off, and at which sampling step (pixels) the
// number is taken.
type EntropyProfile struct {
	Typical     float64 `json:"typical"`     // bits
	Tolerance   float64 `json:"tolerance"`   // bits
	Granularity int     `json:"granularity"` // sampling step in pixels
}

// GeometryProfile is a concept's approximate size on screen, in pixels.
type GeometryProfile struct {
	WMin   int     `json:"wMin"` // width range (pixels)
	WMax   int     `json:"wMax"`
	HMin   int     `json:"hMin"` // height range (pixels)
	HMax   int     `json:"hMax"`
	Aspect float64 `json:"aspect"` // typical width / height
}

// RegionEntropy is the color entropy (bits) of an area, sampled every step
// pixels (1 = every pixel).
func RegionEntropy(img *Observation, r Rect, step int) float64 {
	if img == nil || r.Empty() {
		return 0
	}
	if step < 1 {
		step = 1
	}
	// A 9-bit colour class (3 bits per channel) is at most 512 buckets: a
	// fixed histogram keeps the per-pixel inner loop off the map runtime.
	var hist [512]int32
	n := 0
	for y := r.Y0; y < r.Y1; y += step {
		for x := r.X0; x < r.X1; x += step {
			if x < 0 || y < 0 || x >= img.W || y >= img.H {
				continue
			}
			c := img.Pix[y*img.W+x]
			hist[int(c.R>>5)<<6|int(c.G>>5)<<3|int(c.B>>5)]++
			n++
		}
	}
	return shannon(hist[:], n)
}

// DualEntropy is the entropy (bits) of ink against ground in an area: the
// ground is the dominant color family (within tol), everything else is ink.
// It also returns the ink share.
func DualEntropy(img *Observation, r Rect, step, tol int) (entropy, ink float64) {
	if img == nil || r.Empty() {
		return 0, 0
	}
	if step < 1 {
		step = 1
	}
	if tol <= 0 {
		tol = 48
	}
	ground := dominantColor(img, r, step)
	inkN, n := 0, 0
	for y := r.Y0; y < r.Y1; y += step {
		for x := r.X0; x < r.X1; x += step {
			if x < 0 || y < 0 || x >= img.W || y >= img.H {
				continue
			}
			n++
			if dist(img.Pix[y*img.W+x], ground) > tol {
				inkN++
			}
		}
	}
	if n == 0 {
		return 0, 0
	}
	p := float64(inkN) / float64(n)
	return binaryEntropy(p), p
}

// InkGrid is the raw argument list of the entropy validator: the ink share
// of each cell of a cols × rows grid over the area (0 … 1), row by row.
func InkGrid(img *Observation, r Rect, cols, rows int, tol int) []float64 {
	if img == nil || r.Empty() || cols <= 0 || rows <= 0 {
		return nil
	}
	if tol <= 0 {
		tol = 48
	}
	ground := dominantColor(img, r, 2)
	out := make([]float64, 0, cols*rows)
	for cy := 0; cy < rows; cy++ {
		for cx := 0; cx < cols; cx++ {
			cell := Rect{X0: r.X0 + cx*r.W()/cols, Y0: r.Y0 + cy*r.H()/rows, X1: r.X0 + (cx+1)*r.W()/cols, Y1: r.Y0 + (cy+1)*r.H()/rows}
			_, ink := DualEntropy(img, cell, 1, tol)
			_ = ground
			out = append(out, round(ink, 3))
		}
	}
	return out
}

// GridDistance is how far two ink grids are apart (mean absolute difference
// per cell, 0 = identical, 1 = opposite).
func GridDistance(a, b []float64) float64 {
	if len(a) == 0 || len(a) != len(b) {
		return 1
	}
	sum := 0.0
	for i := range a {
		sum += math.Abs(a[i] - b[i])
	}
	return sum / float64(len(a))
}

// GridEntropy is the entropy (bits) of where the ink is: the grid's cell
// shares read as a distribution over the cells (0 = all ink in one cell,
// log2(cells) = spread evenly). Unlike the dual entropy, which is about 1 bit
// for nearly every glyph, this one tells forms apart by their ink layout.
func GridEntropy(grid []float64) float64 {
	sum := 0.0
	for _, v := range grid {
		sum += v
	}
	if sum <= 0 {
		return 0
	}
	h := 0.0
	for _, v := range grid {
		p := v / sum
		if p > 0 {
			h -= p * math.Log2(p)
		}
	}
	return round(h, 3)
}

// dominantColor is the most common color (quantized) of an area.
func dominantColor(img *Observation, r Rect, step int) rgb {
	if step < 1 {
		step = 1
	}
	type key struct{ r, g, b uint8 }
	hist := map[key]int{}
	var best key
	n := 0
	for y := r.Y0; y < r.Y1; y += step {
		for x := r.X0; x < r.X1; x += step {
			if x < 0 || y < 0 || x >= img.W || y >= img.H {
				continue
			}
			c := img.Pix[y*img.W+x]
			k := key{c.R >> 3 << 3, c.G >> 3 << 3, c.B >> 3 << 3}
			hist[k]++
			if hist[k] > n {
				n, best = hist[k], k
			}
		}
	}
	return rgb{R: best.r, G: best.g, B: best.b}
}

func shannon(hist []int32, n int) float64 {
	if n == 0 {
		return 0
	}
	h := 0.0
	for _, c := range hist {
		if c == 0 {
			continue
		}
		p := float64(c) / float64(n)
		h -= p * math.Log2(p)
	}
	return round(h, 3)
}

// binaryEntropy is the entropy (bits) of an event with probability p.
func binaryEntropy(p float64) float64 {
	if p <= 0 || p >= 1 {
		return 0
	}
	return round(-(p*math.Log2(p) + (1-p)*math.Log2(1-p)), 3)
}

// ---- Glyph entropy ---------------------------------------------------------------

// GlyphEntropy is the entropy inside one letter's bounding box.
type GlyphEntropy struct {
	Rune      rune      `json:"rune"`
	Word      string    `json:"word"`
	X0        int       `json:"x0"`
	Y0        int       `json:"y0"`
	X1        int       `json:"x1"`
	Y1        int       `json:"y1"`
	W         int       `json:"w"`
	H         int       `json:"h"`
	Ink       float64   `json:"ink"`     // share of the box that is ink
	Entropy   float64   `json:"entropy"` // bits, ink against ground
	Color     float64   `json:"colorEntropy"`
	Grid      []float64 `json:"grid,omitempty"`         // the entropy validator's raw arguments (ink per cell, 4×3)
	Dist      float64   `json:"gridDistance,omitempty"` // distance from the read form's reference grid
	Validated bool      `json:"validated,omitempty"`    // the entropy validator confirmed the reading
	Corrected bool      `json:"corrected,omitempty"`    // …or changed it
	FontPx    int       `json:"fontPx"`                 // font size the box height implies (0 = unknown)
}

// GlyphEntropies measures every letter of a text line: its box, ink share,
// dual and color entropy, and the font size the boxes imply. The reading's
// runes are attached where the words were read.
func GlyphEntropies(img *Observation, line Rect, vocab map[string]bool, known []string) []GlyphEntropy {
	if img == nil || line.Empty() {
		return nil
	}
	px := &Pixels{obs: img, prober: "pixel.entropy"}
	rd := readLine(px, line, vocab)
	var out []GlyphEntropy
	maxH := 0
	for wi, word := range rd.Words {
		text := ""
		if wi < len(known) {
			text = known[wi]
		}
		if text == "" && wi < len(strings.Fields(rd.Text)) {
			text = strings.Fields(rd.Text)[wi]
		}
		runes := []rune(text)
		for ii, it := range word {
			r := it.raw.Clamp(img.W, img.H)
			if r.Empty() {
				continue
			}
			h, ink := DualEntropy(img, r, 1, 0)
			g := GlyphEntropy{X0: r.X0, Y0: r.Y0, X1: r.X1, Y1: r.Y1, W: r.W(), H: r.H(), Ink: round(ink, 3), Entropy: h, Color: RegionEntropy(img, r, 1), Word: text,
				Grid: it.s.grid, Dist: round(it.s.dist, 3), Validated: it.s.validated, Corrected: it.s.corrected}
			g.Rune = it.s.best // as read (geometric form, confirmed by the entropy validator)
			if ii < len(runes) {
				g.Word = text
			}
			if g.H > maxH {
				maxH = g.H
			}
			out = append(out, g)
		}
	}
	// A font's tallest letters (capitals, digits, ascenders) are about 0.72
	// of its em: the tallest box tells the font size.
	if maxH > 3 {
		em := int(math.Round(float64(maxH) / 0.72))
		for i := range out {
			out[i].FontPx = em
		}
	}
	return out
}

// ---- The entropy index: entropy as a key to concepts ------------------------------

// EntropyMatch is a concept an entropy value points to.
type EntropyMatch struct {
	ConceptID   string  `json:"conceptId"`
	ConceptName string  `json:"conceptName"`
	Entropy     float64 `json:"entropy"`
	Distance    float64 `json:"distance"`
	InTolerance bool    `json:"inTolerance"`
	Context     float64 `json:"context"` // 1 when the concept is salient (on screen by default)
}

// conceptsByEntropy lists the visual concepts whose approximate entropy is
// nearest to e, within their tolerance (all, sorted, when none is within).
func (s *Space) conceptsByEntropy(e float64, context func(id string) float64) []EntropyMatch {
	var all, near []EntropyMatch
	for _, c := range s.graph.Concepts() {
		if c.Entropy == nil || c.Hidden {
			continue
		}
		d := math.Abs(c.Entropy.Typical - e)
		m := EntropyMatch{ConceptID: c.ID, ConceptName: c.Name, Entropy: c.Entropy.Typical, Distance: round(d, 3)}
		if d <= c.Entropy.Tolerance {
			m.InTolerance = true
			if context != nil {
				m.Context = context(c.ID)
			}
			near = append(near, m)
		}
		all = append(all, m)
	}
	sort.SliceStable(near, func(i, j int) bool {
		if near[i].Context != near[j].Context {
			return near[i].Context > near[j].Context
		}
		return near[i].Distance < near[j].Distance
	})
	if len(near) > 0 {
		return near
	}
	sort.SliceStable(all, func(i, j int) bool { return all[i].Distance < all[j].Distance })
	if len(all) > 8 {
		all = all[:8]
	}
	return all
}

// HighEntropyRegion is an area of the screen whose entropy stands out: it is
// isolated in a bounding box, its entropy measured, and the concepts that
// entropy points to named.
type HighEntropyRegion struct {
	Rect        Rect           `json:"rect"`
	Color       float64        `json:"colorEntropy"`
	Dual        float64        `json:"dualEntropy"`
	Ink         float64        `json:"ink"`
	RowPeak     float64        `json:"rowPeak"` // busiest row's ink over the average row: text lies in lines (≥ 2), a starfield does not
	Granularity int            `json:"granularity"`
	Matches     []EntropyMatch `json:"matches"`
	TextLike    bool           `json:"textLike"`
}

// entropyRegions finds the areas of the frame whose color entropy is high
// (text, glyphs, detailed icons): the frame is tiled, each tile's entropy
// measured at the given sampling step, and neighboring high tiles joined into
// one bounding box. Min entropy (bits) decides what counts as high.
func entropyRegions(img *Observation, tile, step int, minEntropy float64) []HighEntropyRegion {
	if img == nil {
		return nil
	}
	if tile <= 0 {
		tile = 64
	}
	cols := (img.W + tile - 1) / tile
	rows := (img.H + tile - 1) / tile
	high := make([]bool, cols*rows)
	any := false
	for ty := 0; ty < rows; ty++ {
		for tx := 0; tx < cols; tx++ {
			r := Rect{X0: tx * tile, Y0: ty * tile, X1: min(img.W, (tx+1)*tile), Y1: min(img.H, (ty+1)*tile)}
			if RegionEntropy(img, r, step) >= minEntropy {
				high[ty*cols+tx] = true
				any = true
			}
		}
	}
	if !any {
		return nil
	}
	// Join neighboring high tiles (4-neighborhood) into bounding boxes.
	seen := make([]bool, cols*rows)
	var out []HighEntropyRegion
	for i := range high {
		if !high[i] || seen[i] {
			continue
		}
		stack := []int{i}
		seen[i] = true
		box := Rect{X0: img.W, Y0: img.H}
		for len(stack) > 0 {
			j := stack[len(stack)-1]
			stack = stack[:len(stack)-1]
			tx, ty := j%cols, j/cols
			box.X0, box.Y0 = min(box.X0, tx*tile), min(box.Y0, ty*tile)
			box.X1, box.Y1 = max(box.X1, min(img.W, (tx+1)*tile)), max(box.Y1, min(img.H, (ty+1)*tile))
			for _, d := range [][2]int{{1, 0}, {-1, 0}, {0, 1}, {0, -1}} {
				nx, ny := tx+d[0], ty+d[1]
				if nx < 0 || ny < 0 || nx >= cols || ny >= rows {
					continue
				}
				k := ny*cols + nx
				if high[k] && !seen[k] {
					seen[k] = true
					stack = append(stack, k)
				}
			}
		}
		h, ink := DualEntropy(img, box, step, 0)
		out = append(out, HighEntropyRegion{Rect: box, Color: RegionEntropy(img, box, step), Dual: h, Ink: round(ink, 3), Granularity: step})
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i].Rect.Area() > out[j].Rect.Area() })
	return out
}

// EntropySurvey is the entropy map of a frame: its high-entropy areas, each
// with the concepts its entropy points to (closest first, salient concepts
// of this desktop first among equals).
type EntropySurvey struct {
	At        time.Time           `json:"at"`
	Tile      int                 `json:"tile"`
	Step      int                 `json:"step"`
	Threshold float64             `json:"threshold"`
	Screen    float64             `json:"screenEntropy"`
	Regions   []HighEntropyRegion `json:"regions"`
}

// SurveyEntropy measures the latest frame (or a given one): the areas where
// entropy is high, isolated in bounding boxes, and what each one's entropy
// points to in the concept space.
func (s *Space) SurveyEntropy(ctx context.Context, obs *Observation, tile, step int, threshold float64) *EntropySurvey {
	return s.surveyEntropy(ctx, obs, tile, step, threshold, false)
}

// SurveyEntropyAll also lists the areas that are not text-like (debugging).
func (s *Space) SurveyEntropyAll(ctx context.Context, obs *Observation, tile, step int, threshold float64) *EntropySurvey {
	return s.surveyEntropy(ctx, obs, tile, step, threshold, true)
}

func (s *Space) surveyEntropy(ctx context.Context, obs *Observation, tile, step int, threshold float64, all bool) *EntropySurvey {
	if obs == nil {
		obs = s.LatestFrame()
	}
	if obs == nil {
		return nil
	}
	if threshold <= 0 {
		threshold = 2.5
	}
	salient := func(id string) float64 {
		for _, inst := range s.NewEvaluator(obs).Evaluate(ctx, id, 1) {
			if inst.Identified {
				return 1
			}
		}
		return 0
	}
	sv := &EntropySurvey{At: time.Now(), Tile: tile, Step: step, Threshold: threshold, Screen: RegionEntropy(obs, Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}, max(step, 4))}
	regions := entropyRegions(obs, tile, step, threshold)
	textLikeRegions(obs, regions)
	for _, r := range regions {
		if !all && !r.TextLike {
			continue
		}
		r.Matches = s.conceptsByEntropy(r.Color, salient)
		sv.Regions = append(sv.Regions, r)
	}
	return sv
}

// MatchesForEntropy names the concepts the entropy of a rectangle of the
// latest frame points to (salient concepts of the frame first among equals).
func (s *Space) MatchesForEntropy(r Rect) []EntropyMatch {
	obs := s.LatestFrame()
	if obs == nil {
		return nil
	}
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	salient := func(id string) float64 {
		for _, inst := range s.NewEvaluator(obs).Evaluate(ctx, id, 1) {
			if inst.Identified {
				return 1
			}
		}
		return 0
	}
	return s.conceptsByEntropy(RegionEntropy(obs, r, 2), salient)
}

// GlyphLabel is one text label of the frame with every letter's entropy.
type GlyphLabel struct {
	Rect   Rect           `json:"rect"`
	Text   string         `json:"text"`
	FontPx int            `json:"fontPx"`
	Glyphs []GlyphEntropy `json:"glyphs"`
}

// GlyphEntropySurvey reads every text label of the latest frame and measures
// the entropy inside each letter's bounding box.
func (s *Space) GlyphEntropySurvey(ctx context.Context) []GlyphLabel {
	obs := s.LatestFrame()
	if obs == nil {
		return nil
	}
	obs.ReadText = true
	if err := s.ensureEvidence(ctx, obs, "desktop.label", 0); err != nil && ctx.Err() != nil {
		return nil
	}
	vocab := s.words()
	var out []GlyphLabel
	for _, e := range obs.Evidence("desktop.label") {
		r := e.Rect.Clamp(obs.W, obs.H)
		if r.W() < 6 || r.H() < 5 {
			continue
		}
		gs := GlyphEntropies(obs, r, vocab, nil)
		if len(gs) == 0 {
			continue
		}
		l := GlyphLabel{Rect: r, Text: toStr(e.Details["text"]), Glyphs: gs}
		for _, g := range gs {
			if g.FontPx > 0 {
				l.FontPx = g.FontPx
			}
		}
		if l.Text == "" && len(gs) > 0 {
			l.Text = gs[0].Word
		}
		out = append(out, l)
	}
	return out
}

// ObserveLabels runs the label probers of a full observation on obs (tools).
func (s *Space) ObserveLabels(ctx context.Context, obs *Observation) error {
	return s.ensureEvidence(ctx, obs, "desktop.label", 0)
}

// Words is the vocabulary of the concept space (what text is matched against).
func (s *Space) Words() map[string]bool { return s.words() }

// ---- The entropy prober -----------------------------------------------------------
//
// Where the entropy of the screen stands out, the area is isolated in a
// bounding box, its entropy measured, and the concepts that entropy points
// to — closest first, the desktop's salient concepts first among equals —
// get evidence there. A text label appearing anywhere is a high-entropy
// area before anything reads it.

// textByEntropy are the concepts a high-entropy area is evidence for.
var textByEntropy = map[string]bool{"desktop.label": true, "desktop.text-area": true, "desktop.output": true, "desktop.prompt": true, "desktop.display-area": true}

type entropyProber struct{}

func (entropyProber) ID() string   { return "pixel.entropy" }
func (entropyProber) Kind() string { return "pixel" }
func (entropyProber) Desc() string {
	return "Isolates areas of high entropy in bounding boxes, measures their entropy, and names the concepts that entropy points to (closest first, in context)."
}
func (entropyProber) Needs() []string { return nil }

func (p entropyProber) Probe(ctx context.Context, obs *Observation, _ *Pixels, scope Scope) ([]*Evidence, error) {
	if scope.Space == nil {
		return nil, nil
	}
	// (The host marks the run before calling: one run per observation.)
	// What counts as high: above the entropy of a flat surface by a margin,
	// and at most the entropy of a photo (which is not a thing on a desktop).
	const tile, step, minEntropy = 16, 1, 1.5
	regions := entropyRegions(obs, tile, step, minEntropy)
	// Text is small, dual-color (ink over a ground) and not the desktop: a
	// wallpaper full of stars is high-entropy everywhere and is not a label.
	textLikeRegions(obs, regions)
	regions = filterRegions(regions, func(r *HighEntropyRegion) bool { return r.TextLike })
	// The context: a concept that is on screen anyway (salient) ranks first
	// among the candidates its entropy fits equally well.
	// Salience is asked once per concept per observation (a chain evaluation
	// is not cheap, and the same concepts recur across areas).
	salientCache := map[string]float64{}
	salient := func(id string) float64 {
		if v, ok := salientCache[id]; ok {
			return v
		}
		v := 0.0
		for _, inst := range scope.Space.NewEvaluator(obs).Evaluate(ctx, id, 1) {
			if inst.Identified {
				v = 1
				break
			}
		}
		salientCache[id] = v
		return v
	}
	var out []*Evidence
	for ri := range regions {
		r := &regions[ri]
		r.Matches = scope.Space.conceptsByEntropy(r.Color, salient)
		if r.Rect.W() < 8 || r.Rect.H() < 6 {
			continue
		}
		for i, m := range r.Matches {
			if !m.InTolerance || i >= 6 {
				break
			}
			// Entropy alone poses as text and text-like things only: a
			// high-entropy area is a label before anything reads it. It does
			// not make an icon, a panel or a launcher (their entropy ranges
			// overlap with everything detailed); those it merely names.
			if !textByEntropy[m.ConceptID] {
				continue
			}
			conf := round(clamp(0.4+0.5*(1-m.Distance/max(0.05, mDistance(m.ConceptID, scope.Space))), 0, 0.9), 2)
			out = append(out, &Evidence{ConceptID: m.ConceptID, ProberID: p.ID(), Conf: conf, Rect: r.Rect, At: time.Now(),
				Details: map[string]any{"static": true, "entropy": r.Color, "dualEntropy": r.Dual, "ink": r.Ink, "granularity": r.Granularity,
					"shape": "rectangle", "shapeConf": 0.8, "isolated": true, "note": "high-entropy area: " + fmt.Sprint(r.Color) + " bits"}})
		}
	}
	scope.Space.setEntropyAreas(regions)
	return out, nil
}

// textLikeRegions marks the high-entropy areas that can be text: a bounded
// size, a real ink share against a ground, not mostly on the remembered
// desktop, and ink gathered in lines rather than spread like a starfield.
func textLikeRegions(obs *Observation, regions []HighEntropyRegion) {
	for i := range regions {
		r := &regions[i]
		r.RowPeak = round(rowPeak(obs, r.Rect), 2)
		r.TextLike = r.Rect.W() <= 900 && r.Rect.H() <= 130 && r.Rect.W() >= 24 && r.Rect.H() >= 10 && r.Rect.Area() >= 300 &&
			r.Dual >= 0.25 && r.Ink >= 0.05 && r.Ink <= 0.8 &&
			r.RowPeak >= 2.0 && !onRememberedDesktop(obs, r.Rect)
	}
}

func filterRegions(regions []HighEntropyRegion, keep func(*HighEntropyRegion) bool) []HighEntropyRegion {
	out := regions[:0]
	for i := range regions {
		if keep(&regions[i]) {
			out = append(out, regions[i])
		}
	}
	return out
}

// rowPeak is the ink of the busiest sampled row of an area over its average
// row (1 = the same ink in every row; text: 3 and more).
func rowPeak(obs *Observation, r Rect) float64 {
	ground := dominantColor(obs, r, 2)
	var rows []float64
	for y := r.Y0; y < r.Y1; y += 2 {
		ink, n := 0, 0
		for x := r.X0; x < r.X1; x += 2 {
			if x < 0 || y < 0 || x >= obs.W || y >= obs.H {
				continue
			}
			n++
			if dist(obs.Pix[y*obs.W+x], ground) > 48 {
				ink++
			}
		}
		if n > 0 {
			rows = append(rows, float64(ink)/float64(n))
		}
	}
	if len(rows) == 0 {
		return 1
	}
	sum, maxRow := 0.0, 0.0
	for _, v := range rows {
		sum += v
		maxRow = math.Max(maxRow, v)
	}
	mean := sum / float64(len(rows))
	if mean <= 0 {
		return 1
	}
	return maxRow / mean
}

// onRememberedDesktop reports whether most of an area's sample points are
// the remembered desktop (the wallpaper), where no label appeared.
func onRememberedDesktop(obs *Observation, r Rect) bool {
	if obs.space == nil || !obs.space.AnyBackgroundKnown() {
		return false
	}
	known, hits := 0, 0
	for gy := 0; gy < 3; gy++ {
		for gx := 0; gx < 4; gx++ {
			x := min(obs.W-1, max(0, r.X0+(2*gx+1)*max(1, r.W())/8))
			y := min(obs.H-1, max(0, r.Y0+(2*gy+1)*max(1, r.H())/6))
			if f, ok := obs.space.backgroundAt(x, y); ok {
				known++
				if dist(obs.Pix[y*obs.W+x], f) <= bgTolerance {
					hits++
				}
			}
		}
	}
	return known >= 4 && hits*10 >= known*7
}

func mDistance(conceptID string, s *Space) float64 {
	if c, ok := s.graph.Get(conceptID); ok && c.Entropy != nil {
		return c.Entropy.Tolerance
	}
	return 0.3
}
