package conceptspace

import (
	"math"
	"regexp"
	"sort"
	"strings"
)

// VisualHints are approximate visual qualities the user described of a thing
// on screen ("the file system icon, it looks like a little blue rectangle").
// They are hints of a family, never exact requirements: "blue" is any shade
// of blue (light, dark, cyan-ish), "rectangle" may be a rounded square,
// "little" only says a plausible small size. Every hint is therefore treated
// as approximate (Approx is always true for what a person describes); the
// qualifiers ("looks like", "something like", "roughly") lower the confidence
// further and widen the tolerance. Visual hints feed the generic visual prober
// (pixel.synth) and gently re-rank the evidence of the other probers — a
// hint can order candidates and shift a confidence, never propose a thing
// that is not there.
type VisualHints struct {
	Shapes    []VisualShapeHint `json:"shapes,omitempty"`
	Colors    []VisualColorHint `json:"colors,omitempty"`
	Sizes     []VisualSizeHint  `json:"sizes,omitempty"`
	Region    string            `json:"region,omitempty"`    // left | right | top | bottom | center | top-left | ...
	Container string            `json:"container,omitempty"` // desktop | panel | window
	Kind      string            `json:"kind,omitempty"`      // button | icon: what kind of thing the description named
	Approx    bool              `json:"approx,omitempty"`    // descriptions are approximations by nature
	Qualified bool              `json:"qualified,omitempty"` // the user said "looks like", "something like", "roughly"
	Words     string            `json:"words,omitempty"`     // the phrase the hints were read from
}

// VisualShapeHint is an approximate shape ("rectangle", "circle", ...).
type VisualShapeHint struct {
	Shape  string  `json:"shape"`
	Word   string  `json:"word,omitempty"`
	Conf   float64 `json:"conf"`
	Approx bool    `json:"approx,omitempty"`
}

// VisualColorHint is an approximate color: a family ("blue") that any shade
// of the family satisfies, optionally qualified ("light blue", "dark blue").
type VisualColorHint struct {
	Family         string  `json:"family"`
	Modifier       string  `json:"modifier,omitempty"`
	Word           string  `json:"word,omitempty"`
	Representative [3]int  `json:"rgb,omitempty"`
	Conf           float64 `json:"conf"`
	Approx         bool    `json:"approx,omitempty"`
}

// VisualSizeHint is an approximate size ("small", "large", "wide", "thin").
type VisualSizeHint struct {
	Size   string  `json:"size"`
	Word   string  `json:"word,omitempty"`
	Conf   float64 `json:"conf"`
	Approx bool    `json:"approx,omitempty"`
}

// Empty reports whether there is nothing to go on.
func (h *VisualHints) Empty() bool {
	return h == nil || (len(h.Shapes) == 0 && len(h.Colors) == 0 && len(h.Sizes) == 0 && h.Region == "" && h.Container == "")
}

// Summary is a short human-readable form of the hints ("approximate: small
// blue rectangle, on the desktop").
func (h *VisualHints) Summary() string {
	if h == nil || h.Empty() {
		return ""
	}
	var parts []string
	for _, s := range h.Sizes {
		parts = append(parts, s.Size)
	}
	for _, c := range h.Colors {
		parts = append(parts, c.Word)
	}
	for _, s := range h.Shapes {
		parts = append(parts, s.Shape)
	}
	if h.Kind != "" {
		parts = append(parts, h.Kind)
	}
	desc := strings.Join(parts, " ")
	if desc == "" {
		desc = "appearance"
	}
	if h.Qualified || h.Approx {
		desc = "approximate " + desc
	}
	if h.Region != "" {
		desc += " in the " + h.Region
	}
	if h.Container != "" {
		desc += " of the " + h.Container
	}
	return desc
}

// ---- parsing -------------------------------------------------------------------

var (
	reApproxCue = regexp.MustCompile(`(?i)\b(?:looks?\s+like|something\s+like|kind\s+of|kinda|sort\s+of|sorta|approximately|approx\.?|roughly|more\s+or\s+less|similar\s+to|seems?\s+like|appears?\s+(?:like|to\s+be)|resembles?|maybe|perhaps|probably|around|about)\b`)
	reShapeWord = regexp.MustCompile(`(?i)\b(rectangle|rectangular|rect|box|square|circle|circular|round|oval|ellipse|triangle|triangular|line|bar|strip|dot|diamond)\b`)
	reColorWord = regexp.MustCompile(`(?i)(?:^|[^a-z])((?:light|pale|dark|deep|bright|vivid|neon|pastel|faded|dim|sky|navy|royal|hot|cool|warm)[\s-]+)?(blue|red|green|yellow|orange|purple|violet|pink|magenta|cyan|teal|turquoise|brown|black|white|gr[ae]y|silver|gold|beige|maroon|lime|aqua|indigo)(?:$|[^a-z])`)
	reSizeWord  = regexp.MustCompile(`(?i)\b(little|tiny|mini|small|medium|normal|big|large|huge|giant|enormous|wide|broad|narrow|slim|tall|short|thin|long)\b`)
	reKindWord  = regexp.MustCompile(`(?i)\b(button|btn|icon)\b`)
	reXWord     = regexp.MustCompile(`(?i)\b(x|cross)\b`)
	reContainer = regexp.MustCompile(`(?i)\b(?:on|in|at)\s+(?:the\s+|my\s+)?(taskbar|task\s*bar|panel|dock|system\s+tray|systray|desktop|home\s+screen|wallpaper|window|browser|tab|menu)\b|\b(taskbar|task\s*bar|system\s+tray|systray|home\s+screen|wallpaper)\b`)
)

var shapeFamily = map[string]string{
	"rectangle": "rectangle", "rectangular": "rectangle", "rect": "rectangle", "box": "rectangle", "bar": "rectangle", "strip": "rectangle",
	"square": "square", "circle": "circle", "circular": "circle", "round": "circle", "oval": "circle", "ellipse": "circle",
	"triangle": "triangle", "triangular": "triangle", "line": "line", "dot": "circle", "diamond": "diamond",
}

var sizeFamily = map[string]string{
	"little": "small", "tiny": "small", "mini": "small", "small": "small",
	"medium": "medium", "normal": "medium",
	"big": "large", "large": "large", "huge": "large", "giant": "large", "enormous": "large",
	"wide": "wide", "broad": "wide", "narrow": "narrow", "slim": "narrow", "tall": "tall", "short": "tall",
	"thin": "thin", "long": "wide",
}

var colorFamilyOfWord = map[string]string{
	"blue": "blue", "sky": "blue", "navy": "blue", "royal": "blue",
	"red": "red", "maroon": "red", "hot": "red",
	"green": "green", "lime": "green",
	"yellow": "yellow", "gold": "yellow",
	"orange": "orange",
	"purple": "purple", "violet": "purple", "indigo": "purple",
	"pink": "pink", "magenta": "pink",
	"cyan": "cyan", "teal": "cyan", "turquoise": "cyan", "aqua": "cyan",
	"brown": "brown", "beige": "brown",
	"black": "black", "white": "white", "gray": "gray", "grey": "gray", "silver": "gray",
}

var modifierFamily = map[string]string{
	"light": "light", "pale": "light", "pastel": "light", "sky": "light", "faded": "light",
	"dark": "dark", "deep": "dark", "dim": "dark", "navy": "dark",
	"bright": "bright", "vivid": "bright", "neon": "bright", "hot": "bright",
}

// parseVisualHints reads the appearance a message describes: shape, color
// family, approximate size, where it is and in what container. It returns nil
// when the message describes no appearance.
func parseVisualHints(text string) *VisualHints {
	t := strings.TrimSpace(text)
	if t == "" {
		return nil
	}
	low := strings.ToLower(t)
	h := &VisualHints{Approx: true, Qualified: reApproxCue.MatchString(low), Words: t}
	seenShape := map[string]bool{}
	for _, m := range reShapeWord.FindAllStringSubmatch(low, -1) {
		word := strings.ToLower(m[1])
		shape := shapeFamily[word]
		if shape == "" || seenShape[shape] {
			continue
		}
		seenShape[shape] = true
		conf := 0.65
		if h.Qualified {
			conf = 0.55
		}
		h.Shapes = append(h.Shapes, VisualShapeHint{Shape: shape, Word: word, Conf: conf, Approx: true})
	}
	seenColor := map[string]bool{}
	for _, m := range reColorWord.FindAllStringSubmatch(low, -1) {
		mod := strings.ToLower(strings.TrimSpace(m[1]))
		base := strings.ToLower(m[2])
		fam := colorFamilyOfWord[base]
		if fam == "" {
			continue
		}
		if mod != "" {
			if mf, ok := modifierFamily[mod]; ok {
				mod = mf
			} else {
				mod = ""
			}
		}
		key := fam + "|" + mod
		if seenColor[key] {
			continue
		}
		seenColor[key] = true
		word := base
		if mod != "" {
			word = mod + " " + base
		}
		conf := 0.8
		if h.Qualified {
			conf = 0.65
		}
		spec := colorFamilySpec(fam)
		h.Colors = append(h.Colors, VisualColorHint{
			Family: fam, Modifier: mod, Word: word,
			Representative: [3]int{int(spec.rep.R), int(spec.rep.G), int(spec.rep.B)},
			Conf:           conf, Approx: true,
		})
	}
	// "the red X", "the red cross": an X is a shape only when the thing is
	// described by its colour too (a bare "x" is the letter key or the
	// multiply button, not a shape).
	if len(h.Colors) > 0 {
		for _, m := range reXWord.FindAllStringSubmatch(low, -1) {
			word := strings.ToLower(m[1])
			if word == "x" || word == "cross" {
				if !seenShape["x"] {
					seenShape["x"] = true
					h.Shapes = append(h.Shapes, VisualShapeHint{Shape: "x", Word: word, Conf: 0.65, Approx: true})
				}
			}
		}
	}
	// What kind of thing it is ("the orange button", "small yellow icon").
	for _, m := range reKindWord.FindAllStringSubmatch(low, -1) {
		word := strings.ToLower(m[1])
		if word == "btn" {
			word = "button"
		}
		if h.Kind == "" {
			h.Kind = word
		}
	}
	seenSize := map[string]bool{}
	for _, m := range reSizeWord.FindAllStringSubmatch(low, -1) {
		word := strings.ToLower(m[1])
		sz := sizeFamily[word]
		if sz == "" || seenSize[sz] {
			continue
		}
		seenSize[sz] = true
		h.Sizes = append(h.Sizes, VisualSizeHint{Size: sz, Word: word, Conf: 0.6, Approx: true})
	}
	h.Region = visualRegionInText(low)
	if m := reContainer.FindStringSubmatch(low); m != nil {
		word := m[1]
		if word == "" && len(m) > 2 {
			word = m[2]
		}
		switch strings.ToLower(word) {
		case "taskbar", "task bar", "panel", "dock", "system tray", "systray":
			h.Container = "panel"
		case "desktop", "home screen", "wallpaper":
			h.Container = "desktop"
		default:
			h.Container = "window"
		}
	}
	if h.Empty() {
		return nil
	}
	return h
}

// visualRegionInText names where the user said the thing is, using the same
// corner and side words the resolver understands.
var reRegionPlace = regexp.MustCompile(`(?i)\b(?:on|at|in)\s+(?:the\s+)?(top[\s-]?left|top[\s-]?right|bottom[\s-]?left|bottom[\s-]?right|upper[\s-]?left|upper[\s-]?right|lower[\s-]?left|lower[\s-]?right|left|right|top|bottom|middle|center)(?:\s+(?:side|corner|part|edge|half))?\b`)

// visualRegionInText names where the user said the thing is ("the icon on the
// desktop at the top left"): the place has to be said with a preposition ("to
// the top-left" is a destination, not where the thing is).
func visualRegionInText(low string) string {
	if m := reRegionPlace.FindStringSubmatch(low); m != nil {
		place := strings.ToLower(m[1])
		repl := strings.NewReplacer(" ", "-", "_", "-", "upper", "top", "lower", "bottom")
		place = repl.Replace(place)
		switch place {
		case "middle", "center":
			return "center"
		case "top-left", "left-top":
			return "top-left"
		case "top-right", "right-top":
			return "top-right"
		case "bottom-left", "left-bottom":
			return "bottom-left"
		case "bottom-right", "right-bottom":
			return "bottom-right"
		default:
			return place
		}
	}
	if strings.Contains(low, "left side") {
		return "left"
	}
	if strings.Contains(low, "right side") {
		return "right"
	}
	if strings.Contains(low, "centered") || strings.Contains(low, "centred") {
		return "center"
	}
	return ""
}

// ---- colors --------------------------------------------------------------------

type colorSpec struct {
	family     string
	h0, h1     float64 // hue range in degrees; h0 > h1 wraps around 360
	sMin, vMin float64
	vMax       float64 // 0 = no upper bound
	achromatic bool
	aVMin      float64 // achromatic: value range and max saturation
	aVMax      float64
	aSMax      float64
	rep        rgb
}

var colorSpecs = map[string]colorSpec{
	"red":    {family: "red", h0: 340, h1: 16, sMin: 0.30, vMin: 0.22, rep: rgb{220, 45, 45}},
	"orange": {family: "orange", h0: 16, h1: 44, sMin: 0.35, vMin: 0.35, rep: rgb{240, 140, 30}},
	"yellow": {family: "yellow", h0: 44, h1: 68, sMin: 0.30, vMin: 0.45, rep: rgb{240, 220, 50}},
	"green":  {family: "green", h0: 78, h1: 160, sMin: 0.22, vMin: 0.18, rep: rgb{60, 180, 70}},
	"cyan":   {family: "cyan", h0: 160, h1: 198, sMin: 0.18, vMin: 0.25, rep: rgb{40, 190, 200}},
	"blue":   {family: "blue", h0: 200, h1: 258, sMin: 0.16, vMin: 0.12, rep: rgb{50, 110, 220}},
	"purple": {family: "purple", h0: 258, h1: 300, sMin: 0.18, vMin: 0.18, rep: rgb{150, 70, 200}},
	"pink":   {family: "pink", h0: 300, h1: 342, sMin: 0.18, vMin: 0.28, rep: rgb{240, 130, 190}},
	"brown":  {family: "brown", h0: 12, h1: 44, sMin: 0.25, vMin: 0.14, vMax: 0.68, rep: rgb{140, 90, 50}},
	"black":  {family: "black", achromatic: true, aVMin: 0, aVMax: 0.22, aSMax: 0.45, rep: rgb{15, 15, 15}},
	"white":  {family: "white", achromatic: true, aVMin: 0.82, aVMax: 1, aSMax: 0.16, rep: rgb{245, 245, 245}},
	"gray":   {family: "gray", achromatic: true, aVMin: 0.22, aVMax: 0.82, aSMax: 0.16, rep: rgb{128, 128, 128}},
}

func colorFamilySpec(family string) colorSpec {
	if s, ok := colorSpecs[family]; ok {
		return s
	}
	return colorSpecs["gray"]
}

// rgbToHSV converts a color to hue (degrees 0..360), saturation and value
// (0..1).
func rgbToHSV(c rgb) (h, s, v float64) {
	r, g, b := float64(c.R)/255, float64(c.G)/255, float64(c.B)/255
	mx := math.Max(r, math.Max(g, b))
	mn := math.Min(r, math.Min(g, b))
	v = mx
	if mx > 0 {
		s = (mx - mn) / mx
	}
	if mx == mn {
		return 0, s, v
	}
	d := mx - mn
	switch mx {
	case r:
		h = math.Mod((g-b)/d, 6)
	case g:
		h = (b-r)/d + 2
	default:
		h = (r-g)/d + 4
	}
	h *= 60
	if h < 0 {
		h += 360
	}
	return h, s, v
}

// matches reports whether a color is of the hinted family (any shade, with
// the modifier's preference when one was given) and how well it fits (0..1).
func (h VisualColorHint) matches(c rgb) (bool, float64) {
	spec := colorFamilySpec(h.Family)
	hue, sat, val := rgbToHSV(c)
	if spec.achromatic {
		if val < spec.aVMin-specSlack(spec.aVMin, h.Approx) || val > spec.aVMax+specSlack(1-spec.aVMax, h.Approx) || sat > spec.aSMax+0.05 {
			return false, 0
		}
		score := 0.75
		if h.Modifier == "dark" && val <= 0.35 {
			score += 0.2
		}
		if h.Modifier == "light" && val >= 0.65 {
			score += 0.2
		}
		return true, clamp01(score)
	}
	slack := 8.0
	if h.Approx {
		slack = 14
	}
	if !hueInRange(hue, spec.h0, spec.h1, slack) {
		return false, 0
	}
	// A family covers every shade: light and dark, muted and vivid.
	if sat < spec.sMin*0.5 || val < spec.vMin*0.5 || (spec.vMax > 0 && val > spec.vMax*1.15) {
		return false, 0
	}
	score := 0.7
	center, half := hueCenter(spec.h0, spec.h1)
	d := angleDistance(hue, center)
	if half > 0 {
		score += 0.2 * (1 - clamp01(d/(half+slack)))
	} else {
		score += 0.2
	}
	switch h.Modifier {
	case "light":
		if val >= 0.62 {
			score += 0.15
		} else if val < 0.45 {
			score -= 0.15
		}
	case "dark":
		if val <= 0.62 {
			score += 0.15
		} else if val > 0.8 {
			score -= 0.15
		}
	case "bright":
		if sat >= 0.55 {
			score += 0.15
		} else if sat < 0.3 {
			score -= 0.15
		}
	}
	return true, clamp01(score)
}

func specSlack(x float64, approx bool) float64 {
	if approx {
		return 0.12
	}
	return 0.05
}

func hueInRange(h, h0, h1, slack float64) bool {
	if h0 <= h1 {
		return h >= h0-slack && h <= h1+slack
	}
	// Wraps around 360 (red).
	return h >= h0-slack || h <= h1+slack
}

func hueCenter(h0, h1 float64) (center, half float64) {
	if h0 <= h1 {
		return (h0 + h1) / 2, (h1 - h0) / 2
	}
	span := (360 - h0) + h1
	return math.Mod(h0+span/2, 360), span / 2
}

func angleDistance(a, b float64) float64 {
	d := math.Abs(a - b)
	if d > 180 {
		d = 360 - d
	}
	return d
}

// nearestColorFamily names the color family a pixel belongs to ("" when it is
// too neutral to name).
func nearestColorFamily(c rgb) string {
	best, bestScore := "", 0.0
	for fam := range colorSpecs {
		if ok, s := (VisualColorHint{Family: fam, Approx: true}).matches(c); ok && s > bestScore {
			best, bestScore = fam, s
		}
	}
	return best
}

// ---- scoring a rectangle against the hints ------------------------------------

type hintResult struct {
	Adjustment float64 // how much the rectangle's confidence moves
	Score      float64 // fit of the rectangle to the hints (0..1, 0.5 = neutral)
	Notes      []string
}

// hintScoreRect measures a candidate rectangle against the user's visual
// hints: the share of its pixels in the hinted color family (any shade), its
// aspect and corner fill for the hinted shape, and its size. The adjustment
// is a soft prior: matching raises confidence, contradicting lowers it only
// a little (the user's description is an approximation, not a requirement).
func hintScoreRect(obs *Observation, px *Pixels, rect Rect, hints *VisualHints) hintResult {
	res := hintResult{Score: 0.5}
	if obs == nil || px == nil || hints == nil || hints.Empty() {
		return res
	}
	rect = rect.Clamp(obs.W, obs.H)
	if rect.W() < 4 || rect.H() < 4 {
		return res
	}
	const cols, rows = 5, 4
	samples := make([]rgb, 0, cols*rows)
	for gy := 0; gy < rows; gy++ {
		y := rect.Y0 + (gy*2+1)*rect.H()/(rows*2)
		for gx := 0; gx < cols; gx++ {
			x := rect.X0 + (gx*2+1)*rect.W()/(cols*2)
			samples = append(samples, px.At(x, y))
		}
	}
	// The mode color is the background of the rectangle (the desktop, the
	// panel, the window around the thing); the rest is the thing itself.
	mode := samples[0]
	modeCount := -1
	for _, a := range samples {
		cnt := 0
		for _, b := range samples {
			if similar(a, b, 36) {
				cnt++
			}
		}
		if cnt > modeCount {
			modeCount, mode = cnt, a
		}
	}
	var fg []rgb
	for _, c := range samples {
		if !similar(c, mode, 36) {
			fg = append(fg, c)
		}
	}
	pend := func(amount float64, approx bool) float64 {
		if approx {
			return -amount * 0.5
		}
		return -amount
	}
	// Colors: any of the hinted families present is a match. A hint with a
	// modifier prefers the matching shade but still accepts the family.
	if len(hints.Colors) > 0 && len(samples) > 0 {
		matchedAny := false
		bestShare := 0.0
		var matchedWord string
		for _, hc := range hints.Colors {
			all, fgn := 0, 0
			for _, c := range samples {
				if ok, _ := hc.matches(c); ok {
					all++
				}
			}
			for _, c := range fg {
				if ok, _ := hc.matches(c); ok {
					fgn++
				}
			}
			shareAll := float64(all) / float64(len(samples))
			shareFG := 0.0
			if len(fg) >= 2 {
				shareFG = float64(fgn) / float64(len(fg))
			}
			// The family is what has to be there: "light blue" is still
			// satisfied by blue — the modifier prefers a shade in the score.
			match := shareAll >= 0.18 || shareFG >= 0.42
			if match {
				matchedAny = true
				if shareAll > bestShare {
					bestShare = shareAll
				}
				if shareFG > bestShare {
					bestShare = shareFG
				}
				matchedWord = hc.Word
			}
		}
		if matchedAny {
			res.Adjustment += 0.08 + 0.12*bestShare
			res.Notes = append(res.Notes, "color "+matchedWord+" present")
		} else {
			// Color is the strongest hint a person gives: a contradicted color
			// outweighs the generic shape and size fit (and "looks like" only
			// softens the contradiction a little).
			pen := 0.12
			if hints.Qualified {
				pen = 0.09
			}
			res.Adjustment -= pen
			res.Notes = append(res.Notes, "color "+hints.Colors[0].Word+" not seen")
		}
	}
	w, h := rect.W(), rect.H()
	aspect := float64(w) / float64(max(1, h))
	for _, sh := range hints.Shapes {
		approx := hints.Approx || sh.Approx
		switch sh.Shape {
		case "rectangle":
			if aspect >= 0.3 && aspect <= 3.3 {
				res.Adjustment += 0.02
				res.Notes = append(res.Notes, "rectangle-shaped")
			} else {
				res.Adjustment += pend(0.05, approx)
			}
		case "square":
			if aspect >= 0.75 && aspect <= 1.35 {
				res.Adjustment += 0.03
				res.Notes = append(res.Notes, "square-shaped")
			} else {
				res.Adjustment += pend(0.04, approx)
			}
		case "circle":
			if cornerFilled(obs, px, rect, mode) < 0.35 && len(fg) >= 3 {
				res.Adjustment += 0.05
				res.Notes = append(res.Notes, "round shape (corners empty)")
			} else {
				res.Adjustment += pend(0.04, approx)
			}
		case "triangle":
			top := bandFill(obs, px, rect, mode, 0, 20)
			bottom := bandFill(obs, px, rect, mode, 80, 100)
			if bottom > top+0.15 {
				res.Adjustment += 0.05
				res.Notes = append(res.Notes, "wider at the bottom like a triangle")
			} else {
				res.Adjustment += pend(0.04, approx)
			}
		case "line":
			if min(w, h) <= 16 || aspect >= 4 {
				res.Adjustment += 0.03
				res.Notes = append(res.Notes, "line-thin")
			} else {
				res.Adjustment += pend(0.04, approx)
			}
		}
	}
	longest := max(w, h)
	for _, sz := range hints.Sizes {
		approx := hints.Approx || sz.Approx
		switch sz.Size {
		case "small":
			if longest <= 96 {
				res.Adjustment += 0.02
				res.Notes = append(res.Notes, "small-sized")
			} else if longest >= 200 {
				res.Adjustment += pend(0.05, approx)
			}
		case "medium":
			if longest >= 40 && longest <= 220 {
				res.Adjustment += 0.03
			}
		case "large":
			if longest >= 96 {
				res.Adjustment += 0.02
				res.Notes = append(res.Notes, "large-sized")
			} else if longest <= 40 {
				res.Adjustment += pend(0.05, approx)
			}
		case "wide":
			if aspect >= 1.4 {
				res.Adjustment += 0.04
			} else {
				res.Adjustment += pend(0.03, approx)
			}
		case "tall":
			if aspect <= 0.72 {
				res.Adjustment += 0.04
			} else {
				res.Adjustment += pend(0.03, approx)
			}
		case "thin":
			if min(w, h) <= 16 || aspect >= 4 {
				res.Adjustment += 0.04
			} else {
				res.Adjustment += pend(0.03, approx)
			}
		case "narrow":
			if aspect <= 0.8 {
				res.Adjustment += 0.03
			}
		}
	}
	if hints.Region != "" {
		// The region orders candidates in the recognizer already; a rectangle
		// that is at the hinted side of the screen fits a little better.
		cx, cy := rect.Center()
		if regionFits(hints.Region, cx, cy, obs.W, obs.H) {
			res.Adjustment += 0.03
		}
	}
	if res.Adjustment > 0.22 {
		res.Adjustment = 0.22
	}
	if res.Adjustment < -0.18 {
		res.Adjustment = -0.18
	}
	res.Score = clamp01(0.5 + res.Adjustment*2)
	return res
}

// cornerFilled is the share of the rectangle's corners that are not
// background: a circle leaves its corners empty.
func cornerFilled(obs *Observation, px *Pixels, r Rect, bg rgb) float64 {
	pts := [][2]int{
		{r.X0 + r.W()/8, r.Y0 + r.H()/8},
		{r.X1 - 1 - r.W()/8, r.Y0 + r.H()/8},
		{r.X0 + r.W()/8, r.Y1 - 1 - r.H()/8},
		{r.X1 - 1 - r.W()/8, r.Y1 - 1 - r.H()/8},
	}
	filled := 0
	for _, p := range pts {
		x, y := min(obs.W-1, max(0, p[0])), min(obs.H-1, max(0, p[1]))
		if !similar(px.At(x, y), bg, 36) {
			filled++
		}
	}
	return float64(filled) / float64(len(pts))
}

// bandFill is the share of non-background pixels in a horizontal band of the
// rectangle (0..100 per cent of its height).
func bandFill(obs *Observation, px *Pixels, r Rect, bg rgb, fromPct, toPct int) float64 {
	y0 := r.Y0 + r.H()*fromPct/100
	y1 := r.Y0 + r.H()*toPct/100
	if y1 <= y0 {
		y1 = y0 + 1
	}
	total, ink := 0, 0
	for y := y0; y < y1 && y < obs.H; y += max(1, (y1-y0)/3) {
		for gx := 0; gx < 6; gx++ {
			x := r.X0 + (2*gx+1)*r.W()/12
			if x < 0 || x >= obs.W || y < 0 {
				continue
			}
			total++
			if !similar(px.At(x, y), bg, 36) {
				ink++
			}
		}
	}
	if total == 0 {
		return 0
	}
	return float64(ink) / float64(total)
}

func regionFits(region string, x, y, w, h int) bool {
	cx, cy := w/2, h/2
	switch region {
	case "left":
		return x < cx
	case "right":
		return x >= cx
	case "top":
		return y < cy
	case "bottom":
		return y >= cy
	case "center", "middle":
		return abs64(x-cx) < w/4 && abs64(y-cy) < h/4
	case "top-left":
		return x < cx && y < cy
	case "top-right":
		return x >= cx && y < cy
	case "bottom-left":
		return x < cx && y >= cy
	case "bottom-right":
		return x >= cx && y >= cy
	}
	return false
}

// hintsApplyToConcept reports whether visual hints should adjust the
// confidence of evidence for a concept: text, digits and symbols are read by
// their own probers and describe themselves; color concepts are the answer of
// the color prober and must not be steered by a color hint.
func hintsApplyToConcept(conceptID string) bool {
	switch conceptID {
	case "", "desktop.label", "desktop.cursor", "background", "desktop", "display", "screen", "desktop.workspace", "de.panel-clock":
		return false
	}
	for _, p := range []string{"text.", "digit.", "number.", "symbol.", "letter.", "color.", "desktop.button-digit-", "desktop.number-pad", "desktop.display-area"} {
		if strings.HasPrefix(conceptID, p) {
			return false
		}
	}
	return true
}

// applyHintsToEvidence adjusts a piece of evidence by the task's visual hints
// and records what the hints said in its details. It reports whether the
// evidence was adjusted (so a prober that already did it is not adjusted
// twice).
func applyHintsToEvidence(obs *Observation, px *Pixels, e *Evidence, hints *VisualHints) bool {
	if e == nil || hints == nil || hints.Empty() || !hintsApplyToConcept(e.ConceptID) {
		return false
	}
	if e.Details != nil {
		if done, _ := e.Details["hintApplied"].(bool); done {
			return false
		}
	}
	res := hintScoreRect(obs, px, e.Rect, hints)
	if len(res.Notes) == 0 && res.Adjustment == 0 {
		return false
	}
	e.Conf = round(clamp(e.Conf+res.Adjustment, 0.05, 0.97), 2)
	if e.Details == nil {
		e.Details = map[string]any{}
	}
	e.Details["hintApplied"] = true
	e.Details["hintScore"] = round(res.Score, 2)
	e.Details["hintNotes"] = strings.Join(res.Notes, "; ")
	e.Details["hintAdjust"] = round(res.Adjustment, 3)
	return true
}

// applyHintsToHypothesis narrows a generic visual hypothesis by the user's
// hints: the container and region it named, the shape and a plausible size.
// It never makes the hypothesis stricter than the hints: each bound is one a
// family of things satisfies.
func applyHintsToHypothesis(h *visualHypothesis, hints *VisualHints) {
	if h == nil || hints == nil || hints.Empty() {
		return
	}
	switch hints.Container {
	case "panel":
		if h.ContainerID == "" {
			h.ContainerID = CPanel
		}
	case "window":
		if h.ContainerID == "" {
			h.ContainerID = CWindow
		}
	}
	if h.Region == "" && hints.Region != "" {
		switch hints.Region {
		case "top-left", "bottom-left", "left":
			h.Region = "left"
		case "top-right", "bottom-right", "right":
			h.Region = "right"
		case "top":
			h.Region = "top"
		case "bottom":
			h.Region = "bottom"
		case "center", "middle":
			h.Region = "center"
		}
	}
	if h.Shape == "" && len(hints.Shapes) > 0 {
		h.Shape = hints.Shapes[0].Shape
	}
	for _, sz := range hints.Sizes {
		switch sz.Size {
		case "small":
			if h.MaxW > 128 {
				h.MaxW = 128
			}
			if h.MaxH > 128 {
				h.MaxH = 128
			}
		case "large":
			if h.MinW < 64 {
				h.MinW = 64
			}
			if h.MinH < 64 {
				h.MinH = 64
			}
		case "wide":
			if h.MinW < 48 {
				h.MinW = 48
			}
		case "thin":
			if h.MinH < 6 {
				h.MinH = 6
			}
		}
	}
}

// hintOrderBoxes sorts candidate boxes by how well they fit the hints (the
// best first), keeping their order when there are no hints to tell them apart.
func hintOrderBoxes(obs *Observation, px *Pixels, boxes []Rect, hints *VisualHints) []Rect {
	if len(boxes) < 2 || hints == nil || hints.Empty() {
		return boxes
	}
	scores := make([]float64, len(boxes))
	for i, b := range boxes {
		scores[i] = hintScoreRect(obs, px, b, hints).Score
	}
	idx := make([]int, len(boxes))
	for i := range idx {
		idx[i] = i
	}
	sort.SliceStable(idx, func(i, j int) bool { return scores[idx[i]] > scores[idx[j]] })
	out := make([]Rect, len(boxes))
	for i, k := range idx {
		out[i] = boxes[k]
	}
	return out
}
