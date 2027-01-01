package conceptspace

import (
	"context"
	"encoding/json"
	"fmt"
	"math"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"sync"

	"thunderhead/internal/llm"
)

// wordSplit keeps key combinations such as "ctrl+c" in one token.
var wordSplit = regexp.MustCompile(`[a-z0-9]+(?:\+[a-z0-9]+)*`)

var quoted = regexp.MustCompile(`"([^"]*)"|'([^']*)'`)

// stopWords carry no object or goal meaning.
var stopWords = map[string]bool{
	"the": true, "a": true, "an": true, "please": true, "can": true, "you": true, "could": true, "would": true,
	"on": true, "of": true, "to": true, "in": true, "and": true, "it": true, "its": true, "that": true, "is": true,
	"for": true, "with": true, "at": true, "by": true, "this": true, "me": true, "i": true, "want": true, "need": true,
	"now": true, "then": true, "up": false, "out": true,
}

// keyNames maps request words to the key names the host understands.
var keyNames = map[string]string{
	"escape": "esc", "esc": "esc", "enter": "enter", "return": "enter", "tab": "tab", "space": "space",
	"backspace": "backspace", "delete": "delete", "del": "delete", "insert": "insert",
	"up": "up", "down": "down", "left": "left", "right": "right", "home": "home", "end": "end",
	"pageup": "pageup", "pagedown": "pagedown", "printscreen": "printscreen",
	"ctrl": "ctrl", "control": "ctrl", "alt": "alt", "shift": "shift", "super": "cmd", "win": "cmd", "cmd": "cmd", "meta": "cmd",
}

var modifierKeys = map[string]bool{"ctrl": true, "alt": true, "shift": true, "cmd": true}

func init() {
	for i := 1; i <= 12; i++ {
		keyNames[fmt.Sprintf("f%d", i)] = fmt.Sprintf("f%d", i)
	}
}

// normalizeKey turns a token into a key and its modifiers ("ctrl+c" → c with
// ctrl). Single letters and digits are keys themselves.
func normalizeKey(tok string) (key string, mods []string, ok bool) {
	// A way written with no modifiers may carry a bare leading "+"
	// ("+delete"): the key is the word after it.
	tok = strings.TrimPrefix(strings.TrimSpace(tok), "+")
	parts := strings.Split(tok, "+")
	for i, p := range parts {
		k, found := keyNames[p]
		if !found && len(p) == 1 && (p[0] >= 'a' && p[0] <= 'z' || p[0] >= '0' && p[0] <= '9') {
			k, found = p, true
		}
		if !found {
			return "", nil, false
		}
		if i == len(parts)-1 {
			key = k
		} else {
			if !modifierKeys[k] {
				return "", nil, false
			}
			mods = append(mods, k)
		}
	}
	return key, mods, key != ""
}

// vocabulary lists every word the concept space knows (concept names and
// aliases), cached per graph size so ResolveLocal stays <1ms even with 10k+
// concepts.
var vocabCache struct {
	count int
	vocab map[string]bool
}

func vocabulary(g *Graph) map[string]bool {
	n := g.ConceptCount()
	if vocabCache.vocab != nil && vocabCache.count == n {
		return vocabCache.vocab
	}
	vocab := make(map[string]bool, n)
	for _, c := range g.Concepts() {
		if c.Passive || c.Hidden {
			continue
		}
		for _, w := range Tokenize(c.Name) {
			vocab[w] = true
		}
		for _, a := range c.Aliases {
			for _, w := range Tokenize(a) {
				vocab[w] = true
			}
		}
	}
	vocabCache.count = n
	vocabCache.vocab = vocab
	return vocab
}

// irregularLemmas are English words whose lemma is not reached by rules.
var irregularLemmas = map[string]string{
	"mice": "mouse", "men": "man", "women": "woman", "children": "child", "feet": "foot",
	"were": "be", "is": "be", "are": "be", "was": "be", "has": "have", "have": "have", "had": "have",
	"does": "do", "did": "do", "done": "do", "made": "make", "went": "go", "got": "get", "put": "put",
}

// lemmatizeAll lemmatizes every word of a phrase, so an alias written in
// the plural ("applications button") matches the request's lemmatized words.
func lemmatizeAll(words []string, vocab map[string]bool) []string {
	out := make([]string, len(words))
	for i, w := range words {
		out[i] = lemmatize(w, vocab)
	}
	return out
}

// lemmatize reduces a word to its dictionary form, guided by the vocabulary
// of the concept space: the first candidate form that is a known word wins
// ("files" → "file", "opening" → "open", "clicked" → "click", "typing" →
// "type", "directories" → "directory"). Unknown words are kept as they are,
// so names the engine does not know are never mangled into something else.
func lemmatize(w string, vocab map[string]bool) string {
	if vocab[w] {
		// A plural that is a word of some name ("Windows" in "Windows file
		// system") still folds onto its singular when that is a word too.
		if strings.HasSuffix(w, "s") && len(w) > 3 && vocab[w[:len(w)-1]] {
			return w[:len(w)-1]
		}
		// An inflected verb ("scrolling" in "smooth scrolling") still folds
		// onto its base action word ("scroll") so action recognition works.
		if strings.HasSuffix(w, "ing") && len(w) > 4 {
			stem := w[:len(w)-3]
			if actionWords_[stem] {
				return stem
			}
			if actionWords_[stem+"e"] {
				return stem + "e"
			}
			if n := len(stem); n >= 2 && stem[n-1] == stem[n-2] && actionWords_[stem[:n-1]] {
				return stem[:n-1]
			}
		}
		return w
	}
	if base, ok := irregularLemmas[w]; ok && vocab[base] {
		return base
	}
	if len(w) <= 3 {
		return w
	}
	var candidates []string
	add := func(c string) {
		if len(c) >= 2 && c != w {
			candidates = append(candidates, c)
		}
	}
	switch {
	case strings.HasSuffix(w, "ies"):
		add(w[:len(w)-3] + "y")
	case strings.HasSuffix(w, "ches"), strings.HasSuffix(w, "shes"), strings.HasSuffix(w, "xes"), strings.HasSuffix(w, "ses"), strings.HasSuffix(w, "zes"):
		add(w[:len(w)-2])
	case strings.HasSuffix(w, "ing"):
		stem := w[:len(w)-3]
		add(stem)
		add(stem + "e") // typing → type, closing → close
		if n := len(stem); n >= 2 && stem[n-1] == stem[n-2] && !strings.ContainsRune("aeiou", rune(stem[n-1])) {
			add(stem[:n-1]) // running → run, dragging → drag
		}
	case strings.HasSuffix(w, "ed"):
		stem := w[:len(w)-2]
		add(stem)
		add(stem + "e") // typed → type
		if n := len(stem); n >= 2 && stem[n-1] == stem[n-2] && !strings.ContainsRune("aeiou", rune(stem[n-1])) {
			add(stem[:n-1]) // stopped → stop
		}
	case strings.HasSuffix(w, "es"):
		add(w[:len(w)-2])
	case strings.HasSuffix(w, "s"):
		add(w[:len(w)-1])
	}
	// A verb with a third-person ending ("opens") is a plural-looking word.
	if strings.HasSuffix(w, "s") {
		if c := lemmatize(w[:len(w)-1], vocab); vocab[c] {
			candidates = append(candidates, c)
		}
	}
	for _, c := range candidates {
		if vocab[c] {
			return c
		}
	}
	return w
}

// placementAndRe matches a placement of two things joined by "and" ("tile
// the terminal and the file manager side by side", "move the calculator and
// the terminal to the left half"): one task, not two.
var placementAndRe = regexp.MustCompile(`(?i)\b(?:tile|snap|split|arrange|place|put|move)\b[^,;]*?\s+\band\b\s+[^,;]*?\b(?:side by side|left half|right half|top half|bottom half)\b`)

// clauseSplit separates a request into the tasks it names, in order:
// "open a menu and click settings" is two tasks, the second after the first.
var clauseSplit = regexp.MustCompile(`(?i)\s+(?:and\s+then|and|then|afterwards|after\s+that)\s+|\s*[;,]\s*`)

// listLayoutRe matches a layout phrase in a listing request ("arrange them in
// table", "in a table", "as table", "in columns", "formatted as a table"): the
// table (or the columns) says how the listing is laid out, not what is listed.
var listLayoutRe = regexp.MustCompile(`(?i)\b(?:in|into|as|arrange[ds]?|format(?:ted)?|laid\s+out|layout)\b[\w\s]*\b(?:table|grid|columns?|tabular)\b`)

// debugResolve traces the request resolver.
var debugResolve = false

// Clauses splits a request into its tasks while preserving original case
// (important for filenames, paths, and text to type); conjunctions inside a
// name ("drag and drop") are not separations, so a clause must carry a goal
// of its own to count.
var keyJoinRe = regexp.MustCompile(`(?i)\b(ctrl|control|alt|shift|super|win|cmd|meta|escape|esc|enter|return|tab|space|delete|del|backspace|up|down|left|right|home|end|[a-z0-9]|f\d{1,2})\s+\+?\s*(and|plus)\s+\+?\s*(ctrl|control|alt|shift|super|win|cmd|meta|escape|esc|enter|return|tab|space|delete|del|backspace|up|down|left|right|home|end|[a-z0-9]|f\d{1,2})\b`)

// protectKeyJoins keeps a spoken key combination ("ctrl and shift and n",
// "control plus c") in one piece: the joiner becomes "+", so the clause
// splitter does not cut the combination into steps.
func protectKeyJoins(text string) string {
	return keyJoinRe.ReplaceAllStringFunc(text, func(m string) string {
		return keyJoinRe.ReplaceAllString(m, "$1+$3")
	})
}

func Clauses(text string) []string {
	segs := clauseSegments(text)
	if len(segs) == 0 {
		return nil
	}
	out := make([]string, len(segs))
	for i, s := range segs {
		out[i] = s.Text
	}
	return out
}

var sizeRe = regexp.MustCompile(`\b(\d{3,4})\s*[x×]\s*(\d{3,4})\b`)

func atoi(s string) int {
	n := 0
	for _, c := range s {
		n = n*10 + int(c-'0')
	}
	return n
}

var keySequenceRe = regexp.MustCompile(`^(?i)(press|click|hit|push|enter)\s+([0-9+\-*/=().,\s]+?)\s*(on (the )?(calculator|calc|keypad|number pad))?$`)

// keySequence expands "press 4 + 4" into the steps it names, when the text
// after the verb is a sequence of at least two keys (digits and operators).
func keySequence(clause string) ([]string, bool) {
	m := keySequenceRe.FindStringSubmatch(strings.TrimSpace(clause))
	if m == nil {
		return nil, false
	}
	keys := strings.Fields(m[2])
	if len(keys) < 2 {
		return nil, false
	}
	names := map[string]string{"+": "plus", "-": "minus", "*": "multiply", "x": "multiply", "/": "divide", "=": "equals", ".": "point", "(": "left parenthesis", ")": "right parenthesis", ",": "comma"}
	verb := strings.ToLower(m[1])
	out := make([]string, 0, len(keys))
	for _, k := range keys {
		if n, ok := names[strings.ToLower(k)]; ok {
			k = n
		}
		out = append(out, verb+" "+k)
	}
	return out, true
}

// actionWords_ are the words that name a goal in any request.
var actionWords_ = map[string]bool{}

func init() {
	for _, c := range SeedGraph().Concepts() {
		if c.Kind != KindAction {
			continue
		}
		for _, w := range Tokenize(c.Name) {
			actionWords_[w] = true
		}
		for _, a := range c.Aliases {
			for _, w := range Tokenize(a) {
				actionWords_[w] = true
			}
		}
	}
}

// Tokenize splits a request into lower-case words without stop words. It is
// a pure function of its text, and the same aliases and requests are
// tokenized again for every label a screen shows (matchNames walks every
// concept's aliases for every line it reads), so the result is memoized.
func Tokenize(text string) []string {
	tokenizeMemo.mu.Lock()
	out, ok := tokenizeMemo.m[text]
	tokenizeMemo.mu.Unlock()
	if !ok {
		out = tokenizeUncached(text)
		if out == nil {
			out = []string{}
		}
		tokenizeMemo.mu.Lock()
		if tokenizeMemo.m == nil {
			tokenizeMemo.m = make(map[string][]string, 1024)
		}
		if len(tokenizeMemo.m) < tokenizeMemoLimit {
			tokenizeMemo.m[text] = out
		}
		tokenizeMemo.mu.Unlock()
	}
	if len(out) == 0 {
		return nil
	}
	// A fresh slice every call: the resolver lemmatizes the words in place
	// (tokens[i] = lemmatize(...)), so the memoized words must never be
	// handed out mutably.
	cp := make([]string, len(out))
	copy(cp, out)
	return cp
}

const tokenizeMemoLimit = 65536

var tokenizeMemo struct {
	mu sync.Mutex
	m  map[string][]string
}

func tokenizeUncached(text string) []string {
	var words []string
	for _, w := range wordSplit.FindAllString(normalizeMeasures(strings.ToLower(text)), -1) {
		words = append(words, w)
	}
	// Two-word keys ("page up") become one token.
	var out []string
	for i := 0; i < len(words); i++ {
		if i+1 < len(words) && words[i] == "page" && (words[i+1] == "up" || words[i+1] == "down") {
			out = append(out, "page"+words[i+1])
			i++
			continue
		}
		if !stopWords[words[i]] {
			out = append(out, words[i])
		}
	}
	return out
}

// QuotedText returns the first quoted phrase of a request (the text to type).
func QuotedText(text string) string {
	if m := quoted.FindStringSubmatch(text); m != nil {
		if m[1] != "" {
			return m[1]
		}
		return m[2]
	}
	return ""
}

// containsPhrase reports whether the token sequence of phrase appears in
// tokens and where.
// hoverPreposition reports whether a word is a preposition that says where
// the pointer rests ("hover over X", "point at X"), not the thing itself.
func hoverPreposition(w string) bool {
	switch w {
	case "over", "on", "at", "onto", "upon", "into", "to", "above", "under":
		return true
	}
	return false
}

func containsPhrase(tokens, phrase []string) (int, bool) {
	if len(phrase) == 0 || len(phrase) > len(tokens) {
		return -1, false
	}
	for i := 0; i+len(phrase) <= len(tokens); i++ {
		match := true
		for j, w := range phrase {
			if tokens[i+j] != w {
				match = false
				break
			}
		}
		if match {
			return i, true
		}
	}
	return -1, false
}

// pathLiteralRe matches a path written out in a request ("/root/a.txt",
// "~/notes", "./x", "../y").
var pathLiteralRe = regexp.MustCompile(`(?:^|[\s(])((?:~\/|\.\.?\/|\/)[^\s,;)]+)`)

// aliasSurfaceMatch reports whether an alias's own words are exactly the words
// written at at: an alias written plural ("files") that only matches a
// singular word ("file") after lemmatizing is not a surface match.
func aliasSurfaceMatch(rawTokens []string, at int, aliasWords []string) bool {
	if at < 0 || len(aliasWords) == 0 || at+len(aliasWords) > len(rawTokens) {
		return false
	}
	for j, w := range aliasWords {
		if rawTokens[at+j] != w {
			return false
		}
	}
	return true
}

// pathIsKnownFolder reports whether a literal path is one a folder concept
// stands for ("/etc" for dir.etc, "~/Downloads" for place.downloads).
func pathIsKnownFolder(g *Graph, p string) bool {
	p = strings.TrimRight(strings.TrimSpace(p), "/")
	if p == "" {
		return false
	}
	for _, c := range g.Concepts() {
		if c.Attributes == nil {
			continue
		}
		if cp, ok := c.Attributes["path"].(string); ok && cp != "" && strings.TrimRight(cp, "/") == p {
			return true
		}
	}
	return false
}

// maskPaths hides literal paths from concept matching: the path's words are
// not the concepts they spell. A path a folder concept stands for keeps its
// words, so "/etc" still names dir.etc.
func maskPaths(g *Graph, text string) string {
	return pathLiteralRe.ReplaceAllStringFunc(text, func(m string) string {
		trimmed := strings.TrimSpace(m)
		if pathIsKnownFolder(g, trimmed) {
			return m
		}
		return " "
	})
}

// cornerForms are how a corner of the screen is said.
var cornerForms = map[string][]string{
	"top-left":     {"top left", "top-left", "upper left", "upper-left", "left top"},
	"top-right":    {"top right", "top-right", "upper right", "upper-right"},
	"bottom-left":  {"bottom left", "bottom-left", "lower left", "lower-left"},
	"bottom-right": {"bottom right", "bottom-right", "lower right", "lower-right"},
}

// locationOf names the screen region an object is said to be in: a
// corner, a side, or the middle — only when the request is not a move to
// it (that is a destination, parsed elsewhere).
// qualifierSide is the side word that names which window a move/drag acts on
// ("move the left calculator window to the right side": "left" picks the
// window, "to the right side" is the destination). It is "" when no side
// word comes before the destination phrase.
func qualifierSide(tokens []string) string {
	dest := len(tokens)
	for i, t := range tokens {
		if t == "to" || t == "into" || t == "towards" || t == "toward" || t == "onto" || t == "at" {
			dest = i
			break
		}
	}
	for i := 0; i < dest; i++ {
		switch tokens[i] {
		case "left", "right", "top", "bottom":
			if i+1 < dest {
				switch tokens[i+1] {
				case "calculator", "calc", "window", "windows", "terminal", "browser", "file", "manager", "editor", "instance", "app", "application", "player":
					return tokens[i]
				}
			}
		}
	}
	return ""
}

func locationOf(tokens []string) string {
	joined := strings.Join(tokens, " ")
	for corner, forms := range cornerForms {
		for _, f := range forms {
			if strings.Contains(joined, f) {
				return corner
			}
		}
	}
	// A side word, but not as a destination ("to the left", "left by 200").
	for i, w := range tokens {
		if w == "left" || w == "right" || w == "top" || w == "bottom" || w == "middle" || w == "center" {
			if i > 0 && (tokens[i-1] == "to" || tokens[i-1] == "by" || tokens[i-1] == "towards" || tokens[i-1] == "move" || tokens[i-1] == "drag" || tokens[i-1] == "shift") {
				continue
			}
			if i+1 < len(tokens) && (tokens[i+1] == "by" || tokens[i+1] == "to") {
				continue
			}
			return w
		}
	}
	return ""
}

// destination parses where something is moved to: a corner of the screen
// ("top left", "bottom-right", "center"), a point ("to 500 300"), or a
// shift along a direction ("right by 200", "up 50 pixels", "down").
func destination(tokens []string) map[string]any {
	out := map[string]any{}
	joined := strings.Join(tokens, " ")
	// A corner said in two words ("to the bottom right of the screen") is a
	// corner, not the bare side its first word names.
	for corner, forms := range cornerForms {
		for _, f := range forms {
			if strings.Contains(joined, f) {
				out["corner"] = corner
				return out
			}
		}
	}
	if side, ok := towardsSide(joined); ok {
		out["corner"] = side + "-center"
		return out
	}
	for i := 0; i < len(tokens); i++ {
		w := tokens[i]
		switch w {
		case "top", "bottom":
			if i+1 < len(tokens) && (tokens[i+1] == "left" || tokens[i+1] == "right") {
				out["corner"] = w + "-" + tokens[i+1]
				return out
			}
			if i+1 < len(tokens) && (tokens[i+1] == "center" || tokens[i+1] == "side" || tokens[i+1] == "edge" || tokens[i+1] == "half" || tokens[i+1] == "screen") {
				out["corner"] = w + "-center"
				return out
			}
		case "left", "right":
			if i+1 < len(tokens) && (tokens[i+1] == "top" || tokens[i+1] == "bottom") {
				out["corner"] = tokens[i+1] + "-" + w
				return out
			}
			if i+1 < len(tokens) && (tokens[i+1] == "end" || tokens[i+1] == "side" || tokens[i+1] == "edge" || tokens[i+1] == "half" || tokens[i+1] == "screen" || tokens[i+1] == "part") {
				out["corner"] = w + "-center"
				return out
			}
		case "center", "middle":
			out["corner"] = "center"
			return out
		case "top-left", "top-right", "bottom-left", "bottom-right", "top-center", "bottom-center", "left-center", "right-center":
			out["corner"] = w
			return out
		}
		if n, ok := pixelCount(w); ok && i+1 < len(tokens) {
			if n2, ok2 := pixelCount(tokens[i+1]); ok2 && !(i+2 < len(tokens) && (tokens[i+2] == "by" || tokens[i+2] == "x")) {
				out["toX"], out["toY"] = n, n2
				return out
			}
		}
	}
	// A shift: a direction word (with an optional amount) or an amount
	// followed by a direction.
	// "wider"/"taller" and their opposites size a window along the same axes.
	dirs := map[string][2]int{"left": {-1, 0}, "right": {1, 0}, "up": {0, -1}, "down": {0, 1},
		"wider": {1, 0}, "broader": {1, 0}, "narrower": {-1, 0}, "thinner": {-1, 0}, "taller": {0, 1}, "higher": {0, 1}, "shorter": {0, -1}, "lower": {0, -1},
		"smaller": {-1, -1}, "shrink": {-1, -1}, "bigger": {1, 1}, "larger": {1, 1}, "grow": {1, 1}}
	amount, frac, hasFrac := 0, 0.0, false
	for _, w := range tokens {
		if n, ok := pixelCount(w); ok {
			amount = n
		}
		if f, ok := fracTokenValue(w); ok {
			frac, hasFrac = f, true
		}
	}
	byRel, neg := false, false
	for _, w := range tokens {
		if w == "by" {
			byRel = true
		}
		if w == "neg" || w == "minus" {
			neg = true
		}
	}
	for _, w := range tokens {
		if d, ok := dirs[w]; ok {
			if hasFrac {
				// "by a third" moves by a fraction of the screen; "to the left third"
				// places the window at that fraction of it.
				if neg {
					frac = -frac
				}
				for axis, v := range map[string]float64{"x": float64(d[0]) * frac, "y": float64(d[1]) * frac} {
					if v == 0 {
						continue
					}
					if byRel {
						out["f"+axis] = v
					} else {
						out["toF"+axis] = v
					}
				}
				return out
			}
			n := amount
			if n == 0 {
				n = 150
			}
			if neg {
				n = -n
			}
			if d[0] != 0 {
				out["dx"] = d[0] * n
			}
			if d[1] != 0 {
				out["dy"] = d[1] * n
			}
			return out
		}
	}
	return out
}

// pixelCount reads a number of pixels ("200").
var towardsSideRe = regexp.MustCompile(`\b(to|towards|into)\s+(the\s+|a\s+)?(left|right|top|bottom)\b\s*(by|[0-9]+)?`)

// towardsSide matches "to the left" in the raw request: towards a side of the
// screen (a place), unless an amount follows ("to the left by 200").
func towardsSide(raw string) (string, bool) {
	for _, m := range towardsSideRe.FindAllStringSubmatch(strings.ToLower(raw), -1) {
		if m[4] == "" {
			return m[3], true
		}
	}
	return "", false
}

func sideWord(w string) bool {
	switch w {
	case "left", "right", "top", "bottom", "center", "middle", "side", "edge", "corner":
		return true
	}
	return false
}

func isPixelCount(w string) bool { _, ok := pixelCount(w); return ok }

func pixelCount(w string) (int, bool) {
	if len(w) == 0 || len(w) > 5 {
		return 0, false
	}
	n := 0
	for _, c := range w {
		if c < '0' || c > '9' {
			return 0, false
		}
		n = n*10 + int(c-'0')
	}
	return n, true
}

// primaryAffordance returns the most probable action a concept affords
// (through its lineage).
func primaryAffordance(g *Graph, conceptID string) (string, string, bool) {
	best := (*Edge)(nil)
	for _, cid := range g.Lineage(conceptID) {
		for _, e := range g.Out(cid, RelAffords) {
			if best == nil || e.P > best.P {
				best = e
			}
		}
	}
	if best == nil {
		return "", "", false
	}
	if c, ok := g.Get(best.To); ok {
		return best.To, c.Name, true
	}
	return best.To, best.To, true
}

// ResolveLocal maps a request to a target concept (the object) and an action
// (the goal) using only the concept space: aliases name the object, action
// aliases and key names name the goal. Without an object the whole display is
// the target ("press escape").
// ResolveContext is what an ambiguous alias is routed by: the whole request
// (a clause is resolved in the light of the task it belongs to), what is on
// screen, and what the user approved before.
type ResolveContext struct {
	Whole      string                  // the whole request
	OnScreen   func(id string) bool    // the concept is identified on screen now
	History    func(id string) float64 // approved by the user before (0 = never)
	Site       string                  // the site shown in the browser open now (its domain), "" when none
	InTerminal bool                    // a terminal is the context now (an earlier step of the task opened one)
}

// ResolveLocal maps a request to a concept and an action with the local
// tokenizer alone (no context).
func ResolveLocal(g *Graph, text string) *Resolution {
	return ResolveLocalCtx(g, text, ResolveContext{})
}

// ResolveLocalCtx maps a request to a concept and an action, routing ambiguous
// aliases (several concepts share one) by context.
// ResolveLocalCtx resolves a request (or one clause of it) to the target
// concept and action. A request that names no concept of the desktop but is
// an edit in Neovim ("comment this line in neovim", "split the window in
// neovim", "duplicate this line in neovim") resolves to Neovim with the
// action its planned keys mean: the editor step types the sequence.
func ResolveLocalCtx(g *Graph, text string, rc ResolveContext) *Resolution {
	res := resolveLocalCtx(g, text, rc)
	if res == nil {
		if nr := neovimEditResolution(g, text); nr != nil {
			return withSemantics(g, text, nr)
		}
	}
	return res
}

// neovimEditResolution is the target of a Neovim edit whose words name no
// desktop concept: app.neovim with the action the planned key sequence does
// (the keys themselves are typed by the Neovim edit step). Nil when the
// request does not name Neovim or is not a Neovim edit the planner knows.
func neovimEditResolution(g *Graph, text string) *Resolution {
	if !neovimMentioned(text) {
		return nil
	}
	p, ok := neovimPlanFor(text)
	if !ok {
		return nil
	}
	name, actionName := "Neovim", p.Action
	if c, ok := g.Get("app.neovim"); ok {
		name = c.Name
	}
	if c, ok := g.Get(p.Action); ok {
		actionName = c.Name
	}
	return &Resolution{
		ConceptID: "app.neovim", ConceptName: name,
		ActionID: p.Action, ActionName: actionName,
		ActOn: "app.neovim", Confidence: 0.85, Params: map[string]any{},
		By: "local", Reason: "an edit in Neovim: " + p.What,
	}
}

func resolveLocalCtx(g *Graph, text string, rc ResolveContext) *Resolution {
	// A placement condition ("move the calculator to the right side, where
	// entropy is low", "where there is space") is not the object of the
	// request: its words never name the thing acted on ("entropy" is not a
	// "menu entry"). The condition is kept as a flag, and the object is matched
	// from the request without it.
	freePlace := freePlaceRequested(text)
	if freePlace {
		if stripped := strings.Trim(strings.TrimSpace(freePlaceRe.ReplaceAllString(text, " ")), " ,;"); stripped != "" {
			text = stripped
		}
	}
	// Text written after a colon ("type: hello", "write this text: a\nb",
	// "add a new line: three") is the literal text to type: the words in it
	// never name concepts or actions. "go to the end" is the caret going to
	// the end of the document, and "run /root/hello.sh" runs that script.
	if res := editorTextRequest(g, text); res != nil {
		return withSemantics(g, text, res)
	}
	if res := writeTextToFileResolution(g, text); res != nil {
		return withSemantics(g, text, res)
	}
	if res := scriptRunResolution(g, text); res != nil {
		return withSemantics(g, text, res)
	}
	// The official website of a program ("go to VLC's official website") is
	// the program's site, never the program: "open the official website of
	// vlc" must not install VLC.
	if res := officialWebsiteRequest(g, text); res != nil {
		return withSemantics(g, text, res)
	}
	// A word that is no concept of the space but a near miss of one ("worksp"
	// → workspace, "backgrnd" → background, "term" → terminal): the closest
	// known word is read in its place, scaled by how close it is.
	if expanded := fuzzyExpandRequest(g, text); expanded != text {
		logf("fuzzy concept match: %q → %q", text, expanded)
		text = expanded
	}
	// Strip quoted literals and explicit name values ("named photos",
	// "called terminal") before matching objects/actions so user-supplied
	// names never hijack the target concept or action.
	matchText := quoted.ReplaceAllString(text, " ")
	// "close all windows without closing the terminal": the "without ..." part
	// says what not to do, not what to act on. The constraint is kept in the
	// semantic frame of the whole text; the resolver matches without it.
	if m := reWithout.FindStringIndex(matchText); m != nil {
		matchText = strings.TrimSpace(matchText[:m[0]])
	}
	if loc := reNamedPhrase.FindStringIndex(matchText); loc != nil {
		// Keep any trailing path clause ("in /tmp") while hiding the literal name.
		tail := ""
		if pm := reExplicitPath.FindString(matchText[loc[0]:]); pm != "" {
			tail = " " + pm
		}
		matchText = matchText[:loc[0]] + tail
	}
	// A literal path names a place on disk, not the concepts its words happen
	// to spell ("root" in /root/greeting.txt is not the root directory, "notes"
	// not the Notes app, "txt" not a text file): the path's words are hidden
	// from object matching and kept as the path parameter. A path that is a
	// folder the space knows ("/etc", "~/Downloads") still names that folder.
	matchText = maskPaths(g, matchText)
	// A file name written out ("notes.txt", "hello.sh") is a file on disk,
	// not the concepts its words spell ("notes" is not the Notes app).
	matchText = maskFileNames(g, matchText)
	// A website address in a request about a tab ("switch to the tab with
	// python.org", "close the tab with kernel.org", "right click on the tab
	// with example.com") names that tab, not the site: the address is hidden
	// from alias matching ("python" in python.org is not the Python app,
	// "kernel" not the kernel) and read as the tab's selector from the
	// request's own text (browserTabRequest).
	if _, _, ok := siteDomainIn(text); ok && tabDomainRequest(text) {
		for _, re := range []*regexp.Regexp{reSiteIP, reSiteHostPort, reSiteDomain} {
			matchText = re.ReplaceAllString(matchText, " ")
		}
	}
	tokens := Tokenize(matchText)
	if len(tokens) == 0 {
		tokens = Tokenize(text)
	}
	if len(tokens) == 0 {
		return nil
	}
	rawTokens := append([]string(nil), tokens...) // the words as written (before lemmatizing)

	vocab := vocabulary(g)
	for i, w := range tokens {
		tokens[i] = lemmatize(w, vocab)
	}
	// A request to read a file's contents ("show me the contents of
	// /root/greeting.txt", "cat notes.txt") is reading THAT file: the file is
	// the target and its path the parameter, whatever the other words would
	// otherwise resolve to (the file manager's listing of a folder).
	if q := fileAskQuestion(text); q != nil {
		res := &Resolution{ConceptID: "file", ConceptName: "file", ActionID: "act.read", ActionName: "read",
			Confidence: 0.9, Tokens: tokens, Params: map[string]any{}, Reason: "read the file's contents", ActOn: "file", Question: q}
		if p := strings.TrimSpace(q.Query); p != "" {
			res.Params["path"] = p
		}
		return withSemantics(g, text, res)
	}
	// A misspelled word the vocabulary does not know ("mneu", "temirnal") is
	// read as the word it was one slip away from, when that word is
	// unambiguous: a request is not refused for a typo.
	if fixed := correctTypos(tokens, vocab); !sameTokens(fixed, tokens) {
		tokens = fixed
	}

	// A website address in the request names the site ("go to kernel.org",
	// "open example.com", "download from kernel.org"): the words its address
	// is made of are not other concepts ("kernel" in "kernel.org" is not the
	// Linux kernel), so the domain is read before any alias is matched.
	if domain, url, ok := siteDomainIn(text); ok && !tabDomainRequest(text) {
		if res := siteResolution(g, text, domain, url, tokens, rc); res != nil {
			// "show the python.org tab" names a tab of the strip, not a page
			// to open (browserTabRequest); other site requests stay as they
			// are.
			if fixed := browserTabRequest(g, res, text, rc); fixed != nil {
				return withSemantics(g, text, fixed)
			}
			return res
		}
	}
	// A request about what the open page shows ("download latest stable
	// kernel" while kernel.org is open, "click on the button amd64") is read
	// in the page's context: what it asks for is an element of that page — a
	// link, a button, a field, a text block — not the word's concept
	// elsewhere in the world.
	// The page is the context even when its site is not known (a long
	// address whose host the letter reader cannot read from the address
	// bar): a browser page on screen is enough, or "click on the button
	// amd64" fell back to the desktop's button and clicked the first button
	// of any kind on the screen.
	if rc.Site != "" || browserContextOnScreen(g, rc) {
		// The words name a program whose own window is on screen now ("click
		// on vlc media player" with VLC open): it is that window, not a page
		// link whose title happens to have the words.
		onScreenProgram := false
		if rc.OnScreen != nil {
			vocab := vocabulary(g)
			for _, p := range programsInText(g, tokens, vocab) {
				if !g.IsA(p.id, "desktop.web-browser") && !notAProgramWord(tokens, p) && rc.OnScreen(p.id) {
					onScreenProgram = true
					break
				}
			}
		}
		if !onScreenProgram {
			if res := pageElementResolution(g, text, rc.Site, tokens); res != nil {
				// "click the first result", "open the second link" are the
				// page's links by reading order (nth), not a link whose label
				// reads "first result".
				if ord := pageOrdinalAction(g, res, text, rc); ord != nil {
					return withSemantics(g, text, ord)
				}
				return res
			}
		}
	}
	// A request that describes what a thing looks like ("click the little
	// blue rectangle", "press the orange button", "open the green round
	// button", "show me where you see the yellow circle") is about the thing
	// described: a custom look prober built on the fly from the colour,
	// shape and size, scoped by the context (the web page, the window the
	// request names, else the whole screen).
	if res := lookResolution(g, text, tokens, rc); res != nil {
		return withSemantics(g, text, res)
	}

	// Goal first: the longest action alias phrase in the request. Knowing the
	// action span prevents single-word action verbs ("open", "find", "scroll")
	// from accidentally matching unrelated objects whose aliases collapse to
	// that verb.
	actionID, actionName := "", ""
	var actionPhrase []string
	actionAt := -1
	for _, a := range g.Concepts() {
		if a.Kind != KindAction {
			continue
		}
		for _, alias := range a.Aliases {
			phrase := lemmatizeAll(Tokenize(alias), vocab)
			if len(phrase) == 0 {
				continue
			}
			at, ok := containsPhrase(tokens, phrase)
			if !ok {
				continue
			}
			// "click" inside "double click" is the same words: keep the longest
			// alias; of equally long ones the earlier word is the verb ("unpack
			// the downloaded archive" is unpacking, not archiving).
			if len(phrase) > len(actionPhrase) || (len(phrase) == len(actionPhrase) && (actionAt < 0 || at < actionAt)) {
				actionID, actionName, actionPhrase, actionAt = a.ID, a.Name, phrase, at
			}
		}
	}
	inAction := func(i int) bool { return actionAt >= 0 && i >= actionAt && i < actionAt+len(actionPhrase) }

	// "discard the changes and close the editor", "close it without saving",
	// "save and close the editor": the request is a close whose words carry
	// the answer to the editor's "Save changes?" dialog — never "set" because
	// of the word "changes".
	if actionID != "act.close" && containsAnyToken(tokens, "close", "closing", "quit", "exit") &&
		(containsAnyToken(tokens, "discard", "saving", "save") || containsAnyToken(tokens, "discard")) {
		if c, ok := g.Get("act.close"); ok {
			actionID, actionName = "act.close", c.Name
		}
	}
	// "close the other window" closes one window (the other one), not "close
	// all other windows": a singular noun after "the other" names an instance.
	if actionID == "act.close-others" {
		low := strings.ToLower(text)
		if reRefOtherSingular.MatchString(low) && !strings.Contains(low, "all the other") && !strings.Contains(low, "all other") {
			if c, ok := g.Get("act.close"); ok {
				actionID, actionName = c.ID, c.Name
				// The alias matched "close other window" as one phrase; with
				// "the other window" the verb is only "close", so the noun has
				// to be left free to match as the object.
				trimmed := actionPhrase
				for i, w := range actionPhrase {
					if w == "other" || strings.HasPrefix(w, "other") {
						trimmed = actionPhrase[:i]
						break
					}
				}
				if len(trimmed) > 0 {
					actionPhrase = trimmed
				}
			}
		}
	}
	// Directional scroll aliases ("scroll down", "scroll up") map to the
	// primitive act.scroll with a direction parameter so they execute directly.
	switch actionID {
	case "act.scroll-up", "act.scroll-down", "act.scroll-left", "act.scroll-right":
		dir := strings.TrimPrefix(actionID, "act.scroll-")
		if c, ok := g.Get("act.scroll"); ok {
			actionID, actionName = c.ID, c.Name
		}
		_ = dir
	}

	// Object: the longest alias whose words appear as a phrase in the
	// request. Any named concept may match; one that cannot be acted on by
	// itself is resolved to what provides it.
	type match struct {
		c      *Concept
		phrase []string
		at     int
		route  float64 // context score when the alias is shared
		exact  bool    // the alias matched the words as written, not only lemmatized
	}
	var matches []match
	for _, c := range g.Concepts() {
		if !c.IsObject() {
			continue
		}
		for _, alias := range c.Aliases {
			phrase := lemmatizeAll(Tokenize(alias), vocab)
			if len(phrase) == 0 {
				continue
			}
			if at, ok := containsPhrase(tokens, phrase); ok {
				// A single-word object match that sits inside the action phrase
				// (e.g. "find" in "find config.json", "open" in "open blah") is
				// the verb, not the object — except the "tab" of "close tab":
				// the tab closed is the object, routed by context (the browser's
				// tab when a browser is on screen).
				if len(phrase) == 1 && inAction(at) && !(actionID == "act.close-tab" && phrase[0] == "tab") {
					continue
				}
				// "create a new folder": the words of the creation verb ("new
				// folder", "new file") are the verb, not the button sharing the
				// same name.
				if actionID == "act.create" && actionAt >= 0 && at >= actionAt && at+len(phrase) <= actionAt+len(actionPhrase) {
					continue
				}
				// A side word of a destination ("to the right") is where the
				// thing goes, not the thing: "rights" is not the object of "move it
				// to the right".
				if (actionID == "act.move" || actionID == "act.drag" || actionID == "act.resize") && len(phrase) == 1 && sideWord(phrase[0]) {
					continue
				}
				// Words of the text itself ("type hello world": "word" is not the
				// object typed into, it is part of what is typed).
				if (actionID == "act.type" || actionID == "act.print") && (c.ID == "text" || c.ID == "desktop.label" || strings.HasPrefix(c.ID, "text.")) {
					continue
				}
				matches = append(matches, match{c: c, phrase: phrase, at: at, exact: aliasSurfaceMatch(rawTokens, at, Tokenize(alias))})
			}
		}
	}
	// "hover over X", "point at X": the preposition right after the hover
	// verb is not the thing hovered — "over" is also a calculator's divide
	// button alias, and "hover over system" must hover the System entry, not
	// the divide key of a calculator somewhere else.
	if containsAnyToken(tokens, "hover", "hovering", "point") {
		kept := matches[:0]
		for _, m := range matches {
			if len(m.phrase) == 1 && m.at > 0 && hoverPreposition(m.phrase[0]) {
				switch tokens[m.at-1] {
				case "hover", "hovering", "point", "rest", "move":
					continue
				}
			}
			kept = append(kept, m)
		}
		matches = kept
	}
	// "list files but arrange them in table", "list them in columns": the
	// table (or the columns) is how the listing is laid out, not what is
	// listed — the files are the object. "table" names a concrete desktop
	// thing, so without this the later word won over "files".
	if actionID == "act.list" && len(matches) > 1 && listLayoutRe.MatchString(text) {
		kept := matches[:0]
		for _, m := range matches {
			if len(m.phrase) == 1 {
				switch m.phrase[0] {
				case "table", "grid", "tabular", "column", "columns", "rows":
					continue
				}
			}
			kept = append(kept, m)
		}
		if len(kept) > 0 {
			matches = kept
		}
	}
	target := (*Concept)(nil)
	namedPart, namedAt := "", -1 // a generic part named next to its program ("terminal window")
	var objectPhrase []string
	objectAt := -1
	// A key combination names its keys, not objects: in "press Control plus c"
	// the "c" is a key (it is also the alias of a concept — source code).
	withModifier := containsAnyToken(tokens, "ctrl", "control", "alt", "shift", "super", "win", "cmd", "meta")
	pressVerb := len(actionPhrase) > 0 && (actionPhrase[0] == "press" || actionPhrase[0] == "hit" || actionPhrase[0] == "push")
	// "press enter", "press escape": a named key after a press verb is a key,
	// even where some button of the screen shares the word (a calculator's
	// key marked "enter", a dialog's "enter" button).
	if pressVerb && !withModifier && actionID != "act.key" {
		kept := matches[:0]
		for _, m := range matches {
			if len(m.phrase) == 1 {
				if _, isNamed := keyNames[m.phrase[0]]; isNamed {
					continue
				}
			}
			kept = append(kept, m)
		}
		matches = kept
	}
	// A wait has a duration, not an object: "wait for 5 minutes" is five
	// minutes of waiting, not the calculator's 5 key. A number spoken with a
	// time unit is read as the wait time and not offered as an object.
	waitMs, hasWait := 0, false
	if actionID == "act.wait" || actionID == "act.sleep" ||
		(actionID == "" && len(tokens) > 0 && (tokens[0] == "wait" || tokens[0] == "sleep" || tokens[0] == "pause")) {
		if ms, ok := waitDurationMs(tokens); ok {
			waitMs, hasWait = ms, true
			kept := matches[:0]
			for _, m := range matches {
				if len(m.phrase) == 1 && (isNumberToken(m.phrase[0]) || isTimeUnitToken(m.phrase[0])) {
					continue
				}
				kept = append(kept, m)
			}
			matches = kept
			if actionID == "" {
				if c, ok := g.Get("act.wait"); ok {
					actionID, actionName = c.ID, c.Name
				}
			}
		}
	}
	if actionID == "act.key" || (pressVerb && withModifier) || (actionID == "" && withModifier) {
		keyish := func(c *match) bool {
			if len(c.phrase) != 1 {
				return false
			}
			// A letter is a key when a combination is spoken ("control plus c");
			// a lone digit after "press" is a button (a calculator's 5) unless
			// a modifier is spoken too.
			if k, _, ok := normalizeKey(c.phrase[0]); ok && (c.phrase[0][0] < '0' || c.phrase[0][0] > '9' || withModifier) {
				_ = k
				return true
			}
			// "plus" joins a spoken combination ("control plus c"): the plus
			// button is not what is meant.
			return c.phrase[0] == "plus" && containsAnyToken(tokens, "ctrl", "control", "alt", "shift", "super", "win", "cmd", "meta")
		}
		kept := matches[:0]
		for _, m := range matches {
			if !keyish(&m) {
				kept = append(kept, m)
			}
		}
		matches = kept
	}
	if len(matches) > 0 {
		isBackdrop := func(id string) bool { return id == "display" || id == "desktop" || id == "screen" }
		// Aliases shared by several concepts ("calc" is the calculator and
		// LibreOffice Calc) are routed by context: what the whole task is about
		// (pressing digits and summing → the thing with a number pad), what is on
		// screen, the prior, and what the user approved before.
		phrases := make([][]string, 0, len(matches))
		for _, m := range matches {
			phrases = append(phrases, m.phrase)
		}
		// The action verb is not context for choosing what is acted on: "open"
		// matches the neighborhood of almost anything ("a browser opens …"),
		// which would outweigh the prior of the real object (net.browser over
		// desktop.web-browser for "open browser").
		ctxPhrases := append(append([][]string{}, phrases...), actionPhrase)
		ctxTokens := contextTokens(g, rc.Whole, ctxPhrases)
		for i := range matches {
			matches[i].route = routeScore(g, matches[i].c, ctxTokens, rc)
		}
		pressLike := actionID == "act.press" || actionID == "act.click" || actionID == "act.key" || actionID == "act.double-click"
		sort.SliceStable(matches, func(i, j int) bool {
			if len(matches[i].phrase) != len(matches[j].phrase) {
				return len(matches[i].phrase) > len(matches[j].phrase)
			}
			// Of two names found at the same word, the one written as it is
			// beats one only folded onto the word by lemmatizing: "file" names
			// the file, not the file manager (whose alias is "files").
			if matches[i].at == matches[j].at && matches[i].c.ID != matches[j].c.ID && matches[i].exact != matches[j].exact {
				return matches[i].exact
			}
			if matches[i].at == matches[j].at && matches[i].c.ID != matches[j].c.ID && matches[i].route != matches[j].route {
				return matches[i].route > matches[j].route
			}
			// Of equally long names, the one that can be acted on wins
			// ("the window ... of the screen"); concrete UI objects always
			// outrank generic backdrop words ("screen", "display", "desktop");
			// then the later one is the thing itself, the earlier one its modifier.
			// "press percent", "click the sign": a key the pixels can find
			// beats a notion sharing its name ("proportion", "percentage").
			// A number written right after a thing the request names
			// ("workspace 1", "tab 2") is that thing's own number, not a key:
			// "click workspace 1 on the panel" clicks the workspace.
			if pressLike && isPressKey(g, matches[i].c) != isPressKey(g, matches[j].c) {
				keyM, otherM := &matches[i], &matches[j]
				if !isPressKey(g, keyM.c) {
					keyM, otherM = otherM, keyM
				}
				ownsNumber := len(keyM.phrase) == 1 && allDigits(keyM.phrase[0]) && otherM.at+len(otherM.phrase) == keyM.at
				if !ownsNumber {
					return keyM == &matches[i]
				}
			}
			if matches[i].c.Taskable != matches[j].c.Taskable {
				return matches[i].c.Taskable
			}
			if isBackdrop(matches[i].c.ID) != isBackdrop(matches[j].c.ID) {
				return !isBackdrop(matches[i].c.ID)
			}
			return matches[i].at > matches[j].at
		})
		target = matches[0].c
		objectPhrase, objectAt = matches[0].phrase, matches[0].at
		for _, m := range matches {
			if len(m.phrase) == len(objectPhrase) && m.c.ID != target.ID && g.IsA(m.c.ID, target.ID) {
				target = m.c
				objectPhrase, objectAt = m.phrase, m.at
			}
		}
		// "select an icon of the folder": when an icon is explicitly named alongside
		// what it represents (folder/file/program), a click/select acts on the icon.
		if actionID == "act.select" || actionID == "act.click" || actionID == "act.right-click" || actionID == "act.double-click" {
			for _, m := range matches {
				if m.c.ID == CIcon && target.ID != CIcon && m.at < objectAt {
					target = m.c
					objectPhrase, objectAt = m.phrase, m.at
					break
				}
			}
		}
		// "<program> window" ("close the terminal window", "maximize the
		// firefox window"): the program is what the request is about and the
		// window is its part through which it is done. The generic word next
		// to a named program does not replace the program (otherwise "close
		// the right terminal window" is read as "close the right window").
		if target.ID == CWindow || target.ID == "desktop.dialog" {
			for _, m := range matches {
				if m.c.ID == target.ID || !g.IsA(m.c.ID, "program") {
					continue
				}
				if m.at+len(m.phrase) == objectAt || objectAt+len(objectPhrase) == m.at {
					namedPart, namedAt = target.ID, objectAt
					target, objectPhrase, objectAt = m.c, m.phrase, m.at
					break
				}
			}
		}
		// An action alias that stole the start of the object's own name is
		// not the action: "change the desktop background" is not "change
		// desktop" (switch workspace) followed by "background" — the object's
		// name ("desktop background") runs past the action phrase. The action
		// is read again from the aliases that do not overlap the object.
		if len(objectPhrase) > 0 && len(actionPhrase) > 0 &&
			actionAt < objectAt+len(objectPhrase) && objectAt < actionAt+len(actionPhrase) &&
			objectAt+len(objectPhrase) > actionAt+len(actionPhrase) {
			reID, reName, reAt := "", "", -1
			var rePhrase []string
			for _, a := range g.Concepts() {
				if a.Kind != KindAction {
					continue
				}
				for _, al := range a.Aliases {
					phrase := lemmatizeAll(Tokenize(al), vocab)
					if len(phrase) == 0 {
						continue
					}
					at, ok := containsPhrase(tokens, phrase)
					if !ok {
						continue
					}
					if at < objectAt+len(objectPhrase) && objectAt < at+len(phrase) {
						continue // it would take words of the object's name
					}
					if len(phrase) > len(rePhrase) {
						reID, reName, rePhrase, reAt = a.ID, a.Name, phrase, at
					}
				}
			}
			if reID != "" {
				actionID, actionName, actionPhrase, actionAt = reID, reName, rePhrase, reAt
			}
		}
	}

	// "<name> submenu" ("settings submenu", "open the settings submenu"): the
	// word "submenu" names the kind of surface, the name next to it the entry
	// that opens it inside the open menu. The entry is the target (never the
	// generic "submenu"), and a submenu with no verb said is opened — the
	// affordance of a menu to close must not turn it into closing the menu.
	submenuEntry := false
	reasonOverride := ""
	if si := indexToken(tokens, "submenu"); si >= 0 {
		var qual []string
		for i, w := range tokens {
			if i == si || inAction(i) {
				continue
			}
			qual = append(qual, w)
		}
		if actionID == "" || actionID == "act.open" || actionID == "act.click" {
			if actionID == "" {
				if c, ok := g.Get("act.open"); ok {
					actionID, actionName = c.ID, c.Name
				}
			}
			submenuEntry = true
			if entry := entryNamed(g, qual, rc, vocab); entry != nil {
				target = entry
				reasonOverride = fmt.Sprintf("the %s entry of the open menu", entry.Name)
			}
		}
	}

	// A tab in a browser's context is the browser's tab ("close the tab"
	// with a browser open), and closing a browser tab is act.close-tab
	// (Ctrl+W / its close button) — never closing the browser window.
	tabCtx := browserContextOnScreen(g, rc)
	if target != nil && (target.ID == "desktop.tab" || target.ID == "ui.tab" || target.ID == "net.browser-tab") && tabCtx {
		if c, ok := g.Get("browser.tab"); ok {
			target = c
			reasonOverride = "the tab of the browser open now (browser tab)"
		}
	}
	if actionID == "act.close" && target != nil && (target.ID == "browser.tab" || g.IsA(target.ID, "browser.tab") || (target.ID == "desktop.tab" && tabCtx)) {
		if c, ok := g.Get("act.close-tab"); ok {
			actionID, actionName = c.ID, c.Name
		}
	}
	// "close three tabs", "close the previous three tabs": several tabs of the
	// browser's strip — the count is read from the strip and that many tabs are
	// closed (the active one, or the ones before it for "previous"); the
	// browser's state is not a window count to close.
	tabCount, tabPrevious := 0, false
	if actionID == "act.close" && target != nil && (target.ID == "browser.state" || g.IsA(target.ID, "browser.state")) && containsAnyToken(tokens, "tab", "tabs") {
		if tc, ok := g.Get("browser.tab"); ok {
			target = tc
			reasonOverride = "the tabs on the browser's tab strip"
			if c, ok := g.Get("act.close-tab"); ok {
				actionID, actionName = c.ID, c.Name
			}
			if n := extractCount(tokens); n > 0 {
				tabCount = n
			}
			if containsAnyToken(tokens, "previous", "preceding", "earlier", "first", "left", "before") {
				tabPrevious = true
			}
		}
	}
	// "switch to the terminal window", "focus the file manager": going to
	// another open window is the window switcher's act.switch-window on the
	// thing named (its window), not "enabling" it — "switch on" folds to the
	// same word "switch".
	if target != nil && containsAnyToken(tokens, "switch", "focus", "activate", "bring") &&
		(actionID == "act.enable" || actionID == "act.select" || actionID == "act.click" || actionID == "") &&
		(g.IsA(target.ID, "program") || target.ID == CWindow || target.ID == "desktop.window" || namedPart == CWindow) {
		if c, ok := g.Get("act.switch-window"); ok {
			actionID, actionName = c.ID, c.Name
			reasonOverride = fmt.Sprintf("switch to the %s window", target.Name)
		}
	}

	// Keys are named by the request only for key goals, for a bare key
	// ("press escape") or when "press" has no object to press.
	var key string
	var mods []string
	keyAt := -1
	keyWanted := actionID == "act.key" || actionID == "" || containsAnyToken(tokens, "ctrl", "control", "alt", "shift", "super", "win", "cmd", "meta")
	if !keyWanted && target == nil && actionPhrase != nil && (actionPhrase[0] == "press" || actionPhrase[0] == "hit" || actionPhrase[0] == "push") {
		keyWanted = true
	}
	if keyWanted {
		// Spoken combinations: "control plus c", "ctrl and shift and n", "alt + f4":
		// a modifier word is collected, "plus"/"and"/"+" only joins, the next
		// key token completes the combination.
		var spoken []string
		for i, tok := range tokens {
			if target != nil && i >= objectAt && i < objectAt+len(objectPhrase) {
				continue
			}
			if actionID == "act.key" && inAction(i) {
				continue
			}
			if tok == "plus" || tok == "and" {
				if len(spoken) > 0 {
					continue
				}
				continue
			}
			if m, isMod := keyNames[tok]; isMod && modifierKeys[m] {
				spoken = append(spoken, m)
				continue
			}
			if k, m, ok := normalizeKey(tok); ok {
				key, mods, keyAt = k, append(append([]string{}, spoken...), m...), i
				break
			}
		}
		if key == "" && len(spoken) > 0 {
			// "press the win key": the modifier itself is the key.
			key, mods, keyAt = spoken[len(spoken)-1], spoken[:len(spoken)-1], -1
		}
		mods = uniq(mods)
	}
	if key != "" && (actionID == "" || (actionID == "act.move" && len(actionPhrase) > 0 && actionPhrase[0] == "shift")) {
		// A combination is a key action even where a joiner word doubles as
		// an action word ("ctrl and shift and n": "shift" moves nothing here).
		if c, ok := g.Get("act.key"); ok {
			actionID, actionName = c.ID, c.Name
		}
	} else if key != "" && actionID == "act.click" && target == nil {
		if c, ok := g.Get("act.key"); ok {
			actionID, actionName = c.ID, c.Name
		}
	}

	params := map[string]any{}
	// "<action> the <key> button on the <program>" ("click the 4 button
	// on the calculator", "press the sqrt button on the calculator"): the
	// key is what is acted on and the program is where it is — the
	// program's name at the end of the request must not take it (nor the
	// generic "button"). Only a key named as a key ("the 4 button", "the
	// sqrt key") counts: a count ("open two instances of calc") is not
	// the 2 key, and nothing is opened by a key.
	if actionID != "" && actionID != "act.open" && target != nil && (g.IsA(target.ID, "program") || target.ID == "desktop.button" || target.ID == "desktop.press-button") {
		genericAt := -1
		if target.ID == "desktop.button" || target.ID == "desktop.press-button" {
			genericAt = objectAt
		}
		isKeyWord := func(i int) bool {
			return i < len(tokens) && (tokens[i] == "button" || tokens[i] == "key" || tokens[i] == "keys")
		}
		var key, prog *match
		for i := range matches {
			m := &matches[i]
			if m.c.ID == "desktop.button" || m.c.ID == "desktop.press-button" || m.at == genericAt {
				continue
			}
			if isPressKey(g, m.c) {
				if isKeyWord(m.at+len(m.phrase)) && (key == nil || m.at > key.at) {
					key = m
				}
			} else if prog == nil && g.IsA(m.c.ID, "program") {
				prog = m
			}
		}
		if key != nil {
			if prog == nil && g.IsA(target.ID, "program") {
				prog = &match{c: target, at: objectAt, phrase: objectPhrase}
			}
			if prog != nil {
				params["in"] = prog.c.ID
			}
			var pc *Concept
			if prog != nil {
				pc = prog.c
			}
			reasonOverride = fmt.Sprintf("the %s of the %s (named on it)", key.c.Name, progName(pc))
			target, objectPhrase, objectAt = key.c, key.phrase, key.at
		}
	}
	if tabCount > 0 {
		params["count"] = tabCount
	}
	if tabPrevious {
		params["previous"] = true
	}
	if hasWait && waitMs > 0 {
		params["ms"] = waitMs
	}
	if namedPart != "" {
		params["part"] = namedPart
	}
	if submenuEntry {
		params["menuEntry"] = true
		params["submenu"] = true
	}
	if actionID == "act.move" && containsAnyToken(tokens, "hover", "hovering", "point") {
		params["hover"] = true
	}
	if actionID == "act.scroll" {
		for _, w := range tokens {
			if w == "up" || w == "down" || w == "left" || w == "right" {
				params["direction"] = w
				break
			}
		}
		// The speed words come from the request as written: the typo fixer
		// has no use for "very" and may fold it onto a word it knows.
		if sp := scrollSpeed(Tokenize(strings.ToLower(text))); sp != "" {
			params["speed"] = sp
		}
	}
	if key != "" {
		params["key"] = key
		if len(mods) > 0 {
			params["mods"] = mods
		}
	}
	// "make the background black" is setting, not creating: when the thing
	// cannot be made but can be set, the goal is set.
	if actionID == "act.create" && target != nil && !affords(g, target.ID, "act.create") && affords(g, target.ID, "act.set") {
		if c, ok := g.Get("act.set"); ok {
			actionID, actionName = c.ID, c.Name
		}
	}
	// "change the desktop background to red": the words name a property of
	// the background, not a switch to another workspace — the action alias
	// "change desktop" must not hijack a request whose object is the
	// background/wallpaper and whose value is a color or a state.
	if actionID == "act.switch-workspace" && target != nil && (target.ID == "background" || target.ID == "desktop.wallpaper") && namedProperty(g, tokens, vocab, target) != nil {
		if c, ok := g.Get("act.set"); ok {
			actionID, actionName = c.ID, c.Name
		}
	}
	// A property request ("change the background to orange", "change
	// background to random color"): the value is a property concept named
	// in the request (a color, a state), or "random" — a colour picked when
	// the command runs. The property is the value's kind in the graph
	// (color, state).
	if actionID == "act.set" {
		if value := namedProperty(g, tokens, vocab, target); value != nil {
			property := "state"
			if i := strings.Index(value.ID, "."); i >= 0 {
				property = value.ID[:i]
			}
			params["property"] = property
			params["value"] = value.ID
		} else if randomColorRequested(tokens, g, target) {
			params["property"] = "color"
			params["value"] = "random"
		}
	}

	// Where the thing to act on is ("the window at the top left corner",
	// "the menu on the left", "close all windows at the left side"): skip for
	// drag/move where "left side" names the destination, not which instance.
	if actionID != "act.drag" && actionID != "act.move" {
		if where := locationOf(tokens); where != "" {
			params["where"] = where
		}
	} else if side := qualifierSide(tokens); side != "" {
		// "move the left calculator window to the right side": "the left
		// calculator window" picks which window; "to the right side" is where
		// it goes.
		params["where"] = side
	}

	// A destination for moving ("to the top-left corner", "to 500 300",
	// "right by 200", "up"): the window's corner goes there.
	if actionID == "act.drag" || actionID == "act.move" || actionID == "act.resize" {
		for k, v := range destination(tokens) {
			if _, size := params["width"]; size && (k == "toX" || k == "toY") {
				continue // "to 717 by 407" is a size, not a point
			}
			params[k] = v
		}
		// A bare side ("to the right") is the middle of that side — unless the
		// destination names a corner ("to the bottom right") or an amount ("to
		// the left on 300 pixels", "to the right by 1/4 of the screen"),
		// which is a shift, not a place.
		_, named := params["corner"]
		amount := false
		for _, w := range tokens {
			if _, ok := pixelCount(w); ok {
				amount = true
			}
			if _, ok := fracTokenValue(w); ok {
				amount = true
			}
		}
		if !named && !amount {
			if side, ok := towardsSide(text); ok {
				params["corner"] = side + "-center"
				delete(params, "dx")
				delete(params, "dy")
			}
		}
		// "where there is space", "where it's empty", "where entropy is low":
		// the window is placed in the free, quiet part of the named side, not
		// on top of another window.
		if freePlace || freePlaceRequested(text) {
			params["free"] = true
		}
	}
	// "to 717 by 407", "to 717 407", "717x407": two numbers are a size for
	// resizing and a point for moving.
	if actionID == "act.resize" {
		if x, ok := params["toX"].(int); ok {
			if y, ok2 := params["toY"].(int); ok2 && x > 0 && y > 0 {
				params["width"], params["height"] = x, y
				delete(params, "toX")
				delete(params, "toY")
			}
		}
		if m := sizeRe.FindStringSubmatch(text); m != nil {
			params["width"], params["height"] = atoi(m[1]), atoi(m[2])
			delete(params, "toX")
			delete(params, "toY")
		}
	}

	// Text to type: the quoted phrase, or the words that are neither object
	// nor action nor key.
	var leftovers []string
	for i, tok := range tokens {
		if target != nil && i >= objectAt && i < objectAt+len(objectPhrase) {
			continue
		}
		if i >= namedAt && i < namedAt+1 && namedAt >= 0 {
			continue // the part word ("window") belongs to the object
		}
		if inAction(i) || i == keyAt {
			continue
		}
		// What is typed is kept as written ("world" is not folded to "word").
		if len(rawTokens) == len(tokens) {
			tok = rawTokens[i]
		}
		leftovers = append(leftovers, tok)
	}
	if actionID == "act.type" {
		if q := QuotedText(text); q != "" {
			params["text"] = q
		} else if m := reTypeColon.FindStringSubmatch(text); m != nil {
			// "type: buy milk and eggs": what follows the colon is the text.
			params["text"] = strings.TrimSpace(m[1])
			params["typed"] = true
		} else if len(leftovers) > 0 {
			params["text"] = strings.Join(leftovers, " ")
		}
	}
	if actionID == "act.create" {
		// The name of the thing to make: preserve original case and filename
		// characters (hyphens, underscores, dots) from the raw request.
		if name := extractCreateName(text); name != "" {
			params["name"] = name
		}
		if path := extractPath(text); path != "" {
			params["path"] = path
		}
		// "create a new folder" should not treat "new" as an unknown leftover.
		if target == nil && containsAnyToken(tokens, "folder", "dir", "directory", "mkdir") {
			if c, ok := g.Get("folder"); ok {
				target = c
			}
		}
		if target == nil && containsAnyToken(tokens, "file", "mkfile", "touch") {
			if c, ok := g.Get("file"); ok {
				target = c
			}
		}
	}
	// A path written out in the request ("delete the file /root/junk.txt",
	// "open /root/shopping.txt in a text editor", "copy /root/a.txt to
	// /root/backup/") names what the action is about, not a concept.
	if p, _ := params["path"].(string); p == "" && fileObjectAction(actionID) {
		if lit := literalPath(text); lit != "" {
			params["path"] = lit
		} else if ep := extractPath(text); ep != "" {
			params["path"] = ep
		}
	}
	// A file named in the request ("delete the file junk.txt", "save the
	// file notes.txt"): its name is the thing the action is about when no
	// path was written.
	if _, hasName := params["name"]; !hasName && actionID != "" && actionID != "act.type" {
		p, _ := params["path"].(string)
		if (p == "" || pathLooksLikeDir(p)) && containsAnyToken(tokens, "file", "files", "document", "documents") {
			if name := fileNameIn(text); name != "" {
				params["name"] = name
			}
		}
	}
	// Where a file is put ("rename /root/a.txt to /root/b.txt", "copy
	// /root/a.txt to /root/backup/"): the path after to/into/as.
	if actionID == "act.rename" || actionID == "act.move" || actionID == "act.copy" || actionID == "act.save" || actionID == "act.save-as" {
		if m := reToPath.FindStringSubmatch(text); m != nil {
			params["to"] = strings.TrimRight(m[1], ".,;:")
		}
	}
	// A path literal with a file action names the thing when no other object
	// was named ("copy /root/keep.txt to /root/backup/", "go to /tmp/tht123"):
	// the file it names, or the folder it names when it has no extension.
	if target == nil && actionID != "" && actionID != "act.type" {
		if p, _ := params["path"].(string); p != "" {
			targetID := "file"
			if pathLooksLikeDir(p) {
				targetID = "folder"
			}
			if c, ok := g.Get(targetID); ok {
				target = c
			}
		}
	}
	// Count for actions that can apply to N instances ("close 3 windows",
	// "close two tabs", "minimize 2 windows", "open 3 calculators").
	if actionID == "act.close" || actionID == "act.minimize" || actionID == "act.open" {
		if n := extractCount(tokens); n > 0 {
			params["count"] = n
		}
	}
	// "print hello world" is typing when there is text to print; "print" alone
	// is the program's print command (Ctrl+P).
	if actionID == "act.print" {
		if q := QuotedText(text); q != "" {
			leftovers = []string{q}
		}
		if len(leftovers) > 0 {
			if c, ok := g.Get("act.type"); ok {
				actionID, actionName = c.ID, c.Name
				params["text"] = strings.Join(leftovers, " ")
				params["typed"] = true
			}
		}
	}
	// Search / find requests ("find config.json in file system", "locate *.go in /tmp").
	if actionID == "act.find" || actionID == "act.search" {
		if q := extractSearchQuery(text); q != "" {
			params["query"] = q
		}
		if path := extractPath(text); path != "" {
			params["path"] = path
		}
		// A question or a search "on the web" ("search what is vlc", "google
		// X", "search online for ...") is looked up in the browser on the web,
		// not on this computer's disk: only a file or folder name is a disk
		// search. The search engine's page is what the browser is shown.
		q, _ := params["query"].(string)
		if q == "" || carriesWebWords(q) {
			// "google what is thunar", "search the web for vlc": the words
			// after the verb are the query — never the "web for" that the
			// generic query extraction keeps ("web for vlc").
			rest := strings.TrimSpace(text)
			for _, lead := range []string{"google", "search the web for", "search the web", "search online for", "search online", "look up", "search for", "search", "look for"} {
				if len(rest) >= len(lead) && strings.EqualFold(rest[:len(lead)], lead) {
					rest = strings.TrimSpace(strings.TrimLeft(strings.TrimSpace(rest[len(lead):]), " :,.-"))
					break
				}
			}
			if rest != "" && (q == "" || webSearchWanted(text, rest, params["path"])) {
				q = rest
				params["query"] = q
			}
		}
		// A request whose other clause names a website ("search for linux
		// kernel and open the official website") is a web search: the
		// results are where that website is found.
		webWhole := rc.Whole != "" && rc.Whole != text && mentionsWebsite(rc.Whole) && params["path"] == nil
		if q != "" && (webSearchWanted(text, q, params["path"]) || webWhole) {
			params["web"] = true
			if c, ok := g.Get("desktop.web-browser"); ok {
				target = c
				reasonOverride = fmt.Sprintf("a web search for %q in the browser (not a search of this computer's disk)", q)
			}
		}
	}
	// Launching/opening a program that is not in the concept graph yet
	// ("launch spotify", "open nonexistentapp", "start app foobar"): keep the
	// raw program name so the thinking loop can check if it is installed.
	if (actionID == "act.open" || actionID == "act.run") && (target == nil || target.ID == "program") {
		if prog := extractUnknownProgram(text, actionPhrase); prog != "" {
			params["name"] = prog
			params["unknownProgram"] = true
		}
	}

	// A named thing on the web page a browser shows ("click on About" while
	// a site is open): the words pick something in the page's content — a
	// link, a button, a line of text — never a tab of the browser's own
	// strip (the tab bar is chrome, the page is what the person is looking
	// at). The page-text prober reads the page and finds the words' box.
	// A program the request names ("click on vlc media player") that is not
	// on screen while a browser shows a page is words on the page, not the
	// program: the page is what the person is looking at.
	programOffScreen := target != nil && g.IsA(target.ID, "program") && (rc.OnScreen == nil || !rc.OnScreen(target.ID))
	// A request that says "tab" means the browser's tab strip, not the page:
	// "click on the tab with wikipedia" is the strip's tab (browserTabRequest
	// keeps the selector), never a "Wikipedia" link of the page.
	if (actionID == "act.click" || actionID == "act.double-click") && browserContextOnScreen(g, rc) && !containsAnyToken(tokens, "tab", "tabs") &&
		(target == nil || pageChromeTarget(g, target.ID) || pageContentTarget(g, target.ID) || programOffScreen) {
		if linkC, ok := g.Get("web.page.link"); ok {
			var sel []string
			for _, tok := range tokens {
				if actionWords_[tok] || chromeWord(tok) || pageWord(tok) {
					continue
				}
				sel = append(sel, tok)
			}
			if len(sel) > 0 {
				if params == nil {
					params = map[string]any{}
				}
				params["select"] = strings.Join(sel, " ")
				params["query"] = strings.Join(sel, " ")
				if rc.Site != "" {
					params["site"] = rc.Site
				}
				target = linkC
				reasonOverride = fmt.Sprintf("the text %q on the page the browser shows (page content, not the browser's tabs)", strings.Join(sel, " "))
			}
		}
	}

	// No object: the whole display is what the action is about. Typing into
	// nothing in particular without a quoted text is not a task.
	if target == nil && actionID == "act.set" {
		if c, ok := g.Get("desktop"); ok { // "make it orange": the desktop is what is on screen
			target = c
		}
	}
	if target == nil {
		if actionID == "" && key == "" {
			return nil
		}
		if actionID == "act.type" {
			if _, typed := params["typed"]; !typed {
				if _, quoted := params["text"]; !quoted || QuotedText(text) == "" {
					return nil
				}
			}
		}
		if c, ok := g.Get("display"); ok {
			target = c
		} else {
			return nil
		}
	}

	conf := 0.9
	if actionID == "" {
		if id, name, ok := primaryAffordance(g, target.ID); ok {
			actionID, actionName, conf = id, name, 0.7
		} else {
			return nil
		}
	}
	if actionID == "act.type" {
		if _, ok := params["text"]; !ok && len(actionPhrase) > 0 {
			// Nothing to type: "enter" alone means pressing the Enter key.
			if k, ok := keyNames[actionPhrase[0]]; ok && actionPhrase[0] == "enter" {
				actionID, actionName = "act.key", "key"
				params["key"] = k
			}
		}
	}
	reason := "whole display"
	if reasonOverride != "" {
		reason = reasonOverride
	}
	actOn := target.ID
	// Something that cannot be acted on by itself is reached through what
	// provides it: its kind, or the program that shows it ("open my files"
	// → the file manager shows files).
	// Something that cannot be acted on by itself is reached through what
	// provides it ("open my files" → the file manager shows files) or, when
	// nothing provides it, through the nearest kind that can be acted on.
	// A named, actionable concept is kept as named even when no way for the
	// goal is known yet ("set the wallpaper to blue" stays the wallpaper).
	// A filesystem search ("find config.json in file system") or selecting an
	// icon/folder on screen stays on that target rather than opening a provider.
	isFindQuery := (actionID == "act.find" || actionID == "act.search") && params["query"] != nil
	if !isFindQuery && actionID != "act.select" && (!target.Taskable || (actionID != "" && actionID != "act.set" && !affords(g, target.ID, actionID) && providerOf(g, target, actionID) != nil)) {
		if provider := providerOf(g, target, actionID); provider != nil {
			reason = fmt.Sprintf("%s is provided by %s", target.Name, provider.Name)
			target = provider
			// Saving (or typing into) a file goes through the program that
			// shows it: "save the file" is Ctrl+S in the text editor's window,
			// not an action on the word "file" on screen.
			if actionID == "act.save" || actionID == "act.save-as" || actionID == "act.type" {
				actOn = target.ID
			}
		} else if !target.Taskable {
			for _, cid := range g.Ancestors(target.ID) {
				if c, ok := g.Get(cid); ok && c.Taskable {
					reason = fmt.Sprintf("%s is a kind of %s", target.Name, c.Name)
					target = c
					break
				}
			}
			// The kind itself may be shown by a program (a folder by the file
			// manager): the request is about that program.
			if provider := providerOf(g, target, actionID); provider != nil {
				reason += fmt.Sprintf(", which is shown by %s", provider.Name)
				target = provider
			}
		}
	}
	// The named concept may be what the action should produce rather than
	// what it is done to ("right click context menu"): the concept it is
	// expected from becomes what is acted on.
	if actionID != "" && (!IsPrimitive(actionID) || len(g.In(target.ID, RelExpect)) > 0) {
		var sources []string
		for _, m := range matches {
			if m.c.ID == target.ID {
				continue
			}
			if expectsAfter(g, m.c.ID, target.ID, actionID) {
				sources = append(sources, m.c.ID)
			}
		}
		// With no other distinct object named, the named concept is the
		// result the action should produce somewhere it is expected from.
		// Another object named elsewhere in the request makes the named
		// concept the object, not the result ("open the menu and click the
		// icon"); words inside its own name ("app" in "app menu") do not.
		distinct := 0
		for _, m := range matches {
			if m.c.ID == target.ID || g.IsA(m.c.ID, target.ID) || g.IsA(target.ID, m.c.ID) {
				continue
			}
			if m.at >= objectAt && m.at < objectAt+len(objectPhrase) {
				continue
			}
			// Only something a request can be about counts as another
			// object; notions met on the way ("context", "rights") do not.
			if !m.c.Taskable {
				continue
			}
			distinct++
		}
		if len(sources) == 0 && distinct == 0 {
			// Anything that expects a menu after an open produces "a menu":
			// the applications button expects the applications menu.
			for _, e := range g.Edges() {
				if e.Relation != RelExpect || e.From == target.ID || (e.To != target.ID && !g.IsA(e.To, target.ID)) {
					continue
				}
				for _, a := range e.MetaStrings("after") {
					if a == actionID && !containsString(sources, e.From) {
						sources = append(sources, e.From)
					}
				}
			}
		}
		if debugResolve {
			var ids []string
			for _, m := range matches {
				ids = append(ids, fmt.Sprintf("%s@%d[%s]", m.c.ID, m.at, m.c.Kind))
			}
			logf("inversion: target=%s action=%s distinct=%d sources=%v matches=%v objectAt=%d objectPhrase=%v", target.ID, actionID, distinct, sources, ids, objectAt, objectPhrase)
		}
		if len(sources) > 0 {
			actOn = sources[0]
			if c, ok := g.Get("desktop"); ok && containsString(sources, c.ID) {
				actOn = c.ID // nothing else was named: the desktop itself is where it is done
			}
			if c, ok := g.Get(actOn); ok {
				reason += fmt.Sprintf("; %s is what the %s should produce", target.Name, actionName)
				_ = c
			}
		}
	}
	if objectPhrase != nil && reasonOverride == "" && !strings.Contains(reason, "provided by") && !strings.Contains(reason, "kind of") {
		reason = fmt.Sprintf("object %q via alias %q", target.Name, strings.Join(objectPhrase, " "))
	}
	res := &Resolution{ConceptID: target.ID, ConceptName: target.Name, ActionID: actionID, ActionName: actionName, Confidence: conf, Tokens: tokens, Reason: reason, Params: params, ActOn: actOn}
	res.Question = parseQuestion(text, target.ID, target.Name)
	// A request to read a file's contents ("show me the contents of
	// /root/greeting.txt", "cat notes.txt") is reading THAT file: the file is
	// the target and its path the parameter, whatever the words would
	// otherwise resolve to (the file manager's listing).
	if res.Question != nil && res.Question.Kind == "file" {
		if c, ok := g.Get("file"); ok {
			res.ConceptID, res.ConceptName = c.ID, c.Name
		}
		res.ActionID, res.ActionName = "act.read", "read"
		res.ActOn = res.ConceptID
		res.Reason = "read the file's contents"
		if res.Params == nil {
			res.Params = map[string]any{}
		}
		if p := strings.TrimSpace(res.Question.Query); p != "" {
			res.Params["path"] = p
		}
	}
	if fixed := activeWindowAction(g, res, text); fixed != nil {
		return withSemantics(g, text, fixed)
	}
	if fixed := resizeAdjective(g, res, text); fixed != nil {
		return withSemantics(g, text, fixed)
	}
	if fixed := workspaceAction(g, res, text); fixed != nil {
		return withSemantics(g, text, fixed)
	}
	if fixed := filesystemResolution(g, text, tokens, res, rc); fixed != nil {
		res = fixed
	}
	if fixed := pageOrdinalAction(g, res, text, rc); fixed != nil {
		res = fixed
	}
	if fixed := browserTabAction(g, res, text, rc); fixed != nil {
		res = fixed
	}
	if fixed := workspaceDestinationAction(g, res, text); fixed != nil {
		return withSemantics(g, text, fixed)
	}
	if fixed := browserTabRequest(g, res, text, rc); fixed != nil {
		return withSemantics(g, text, fixed)
	}
	if fixed := geometryAction(g, res, text); fixed != nil {
		return withSemantics(g, text, fixed)
	}
	return withSemantics(g, text, res)
}

// progName is the program's name for a reason, or "the program" when none.
func progName(c *Concept) string {
	if c != nil && c.Name != "" {
		return c.Name
	}
	return "the program"
}

// isPressKey reports whether a concept is a key or button the pixels find on
// screen (a calculator's key, a dialog's button) — the thing "press" or
// "click" acts on when a notion shares its name.
func isPressKey(g *Graph, c *Concept) bool {
	if c == nil || g == nil {
		return false
	}
	return c.ID == "desktop.button" || c.ID == "desktop.press-button" || g.IsA(c.ID, "desktop.press-button") || g.IsA(c.ID, "desktop.button")
}

// pageOrdinalAction routes "open the first result", "click the second
// result", "open the 3rd link" to the links of the page the browser shows:
// the ordinal picks the row in reading order. "result" alone is the
// terminal's output concept — with a page open, the results of a search are
// the links on that page.
func pageOrdinalAction(g *Graph, res *Resolution, text string, rc ResolveContext) *Resolution {
	if res == nil || res.Question != nil {
		return nil
	}
	if !browserContextOnScreen(g, rc) {
		return nil
	}
	if res.ActionID != "act.open" && res.ActionID != "act.click" && res.ActionID != "act.follow" && res.ActionID != "" {
		return nil
	}
	// The words as written: the tokenizer folds some ordinals into measure
	// words ("third" -> "f333"), so the ordinal is read from the plain words.
	words := strings.Fields(strings.ToLower(text))
	for i, w := range words {
		words[i] = strings.Trim(w, ".,;:!?()")
	}
	has := func(want ...string) bool {
		for _, t := range words {
			for _, w := range want {
				if t == w {
					return true
				}
			}
		}
		return false
	}
	// A tab, a window or a workspace has its own place: those ordinals are
	// not page rows.
	if has("tab", "tabs", "window", "windows", "workspace", "desktop", "menu", "icon", "icons", "button", "field") {
		return nil
	}
	names := has("result", "results", "hit", "hits", "entry", "entries", "link", "links", "match", "matches", "one")
	if !names {
		return nil
	}
	nth := 0
	ordinals := map[string]int{"first": 1, "1st": 1, "second": 2, "2nd": 2, "third": 3, "3rd": 3, "fourth": 4, "4th": 4, "fifth": 5, "5th": 5, "last": -1}
	for _, t := range words {
		if n, ok := ordinals[t]; ok && nth == 0 {
			nth = n
		}
	}
	if nth == 0 {
		// "result 2", "link 3": a number right after the word.
		for i, t := range words {
			if (t == "result" || t == "results" || t == "link" || t == "links" || t == "hit" || t == "entry") && i+1 < len(words) {
				if n, err := strconv.Atoi(words[i+1]); err == nil && n >= 1 && n <= 12 {
					nth = n
				}
			}
		}
	}
	if nth == 0 {
		return nil
	}
	a, ok := g.Get("act.click")
	c, ok2 := g.Get("web.page.link")
	if !ok || !ok2 {
		return nil
	}
	if res.Params == nil {
		res.Params = map[string]any{}
	}
	res.ActionID, res.ActionName = a.ID, a.Name
	res.ConceptID, res.ConceptName = c.ID, c.Name
	res.ActOn = c.ID
	res.Params["nth"] = nth
	res.Params["select"] = ""
	res.Params["query"] = ""
	res.Reason = fmt.Sprintf("the %s result link of the page the browser shows (its links in reading order)", ordinalName(nth))
	return res
}

// ordinalName names a 1-based (or last, -1) row.
func ordinalName(n int) string {
	if n < 0 {
		return "last"
	}
	names := []string{"", "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth"}
	if n < len(names) {
		return names[n]
	}
	return fmt.Sprintf("%dth", n)
}

// browserTabAction routes the browser's own tab strip and navigation to the
// browser open now: "open a new tab" (Ctrl+T), "go back" / "go back a page"
// (Alt+Left), "go forward" (Alt+Right) and "reload the page" (F5). The bulk
// vocabulary's "open in new tab" and the word "back" on a menu have no way of
// their own; what a person means with a browser on screen is that browser's
// tab and history.
func browserTabAction(g *Graph, res *Resolution, text string, rc ResolveContext) *Resolution {
	if res == nil || res.Question != nil {
		return nil
	}
	tokens := Tokenize(strings.ToLower(text))
	has := func(want ...string) bool {
		for _, t := range tokens {
			for _, w := range want {
				if t == w {
					return true
				}
			}
		}
		return false
	}
	browser := browserContextOnScreen(g, rc)
	asBrowser := func(actID, reason string) *Resolution {
		a, ok := g.Get(actID)
		b, ok2 := g.Get("desktop.web-browser")
		if !ok || !ok2 {
			return nil
		}
		if res.Params == nil {
			res.Params = map[string]any{}
		}
		res.ActionID, res.ActionName = a.ID, a.Name
		res.ConceptID, res.ConceptName = b.ID, b.Name
		res.ActOn = b.ID
		res.Reason = reason
		return res
	}
	// A new tab ("open a new tab", "new tab", "open 2 new tabs", "open
	// another tab"): a tab of the browser open now — unless the request names
	// a site to open in it or closes the new-tab pages ("close new tabs").
	wantsNewTab := has("new", "another", "fresh") && has("tab", "tabs") &&
		res.Params["domain"] == nil && res.Params["url"] == nil &&
		!has("close", "closing", "closed", "shut", "kill", "delete", "move", "drag") &&
		(res.ActionID == "act.open-in-new-tab" || res.ActionID == "act.new-tab" || res.ActionID == "act.open" || res.ActionID == "")
	if wantsNewTab {
		if !browser {
			// No browser on screen: a new tab is a browser's, so the browser is
			// opened (it starts on a new tab).
			if a, ok := g.Get("act.open"); ok {
				res.ActionID, res.ActionName = a.ID, a.Name
				res.ConceptID, res.ConceptName = "desktop.web-browser", "web browser"
				res.ActOn = "desktop.web-browser"
				res.Reason = "a new tab is a browser's: the browser is opened on a new tab"
				return res
			}
			return nil
		}
		res = asBrowser("act.new-tab", "a new tab of the browser open now (Ctrl+T)")
		if res != nil {
			// "open 2 new tabs", "open three new tabs": how many new tabs to
			// add to the strip (the count that opens several windows is not
			// read for a browser's tab, so it is read here).
			if n := extractCount(tokens); n > 0 {
				if res.Params == nil {
					res.Params = map[string]any{}
				}
				res.Params["count"] = n
				res.Reason = fmt.Sprintf("%d new tabs of the browser open now (Ctrl+T %d times)", n, n)
			}
		}
		return res
	}
	// Navigation the browser's history knows: back, forward, reload.
	if browser {
		navElsewhere := has("folder", "directory", "directorys", "file", "window", "terminal", "desktop", "workspace", "home", "downloads")
		if !navElsewhere && has("back") &&
			(res.ActionID == "act.back" || res.ActionID == "act.open" || res.ActionID == "act.click" || res.ActionID == "") {
			return asBrowser("act.back", "back to the previous page in the browser open now (Alt+Left)")
		}
		if !navElsewhere && has("forward") &&
			(res.ActionID == "act.forward" || res.ActionID == "act.open" || res.ActionID == "act.click" || res.ActionID == "") {
			return asBrowser("act.forward", "forward to the next page in the browser open now (Alt+Right)")
		}
		if has("reload", "refresh") && (has("page", "site", "website", "tab", "browser", "web") || res.ActionID == "act.refresh" || res.ActionID == "act.reload") {
			return asBrowser("act.refresh", "reload the page the browser shows now (F5)")
		}
		// Bookmarking the page shown ("add to favorite", "bookmark this
		// page"): the browser's own star (Ctrl+D).
		if has("bookmark", "bookmarks", "favorite", "favorites", "favourite", "favourites", "star") &&
			(has("add", "save", "bookmark", "bookmarks", "favorite", "favorites", "favourite", "favourites", "star", "this", "page", "current") || res.ConceptID == "web.bookmark") &&
			!has("bar", "show", "list", "open", "manage", "delete", "remove", "folder") {
			return asBrowser("act.bookmark", "bookmark the page the browser shows now (Ctrl+D)")
		}
		// The browser's developer tools ("open devtools", "open developer
		// tools", "inspect element"): Ctrl+Shift+I (F12 toggles the same).
		if has("devtools", "inspector") || (has("developer") && has("tools")) || (has("dev") && has("tools")) || (has("inspect") && has("element", "page")) {
			return asBrowser("act.devtools", "open the developer tools of the browser open now (Ctrl+Shift+I / F12)")
		}
	}
	return nil
}

// withSemantics attaches the semantic reading of the request to a resolution:
// what kind of message it is, the roles its words play, what it refers to and
// what is worth remembering. The frame never re-resolves the request, so the
// resolver stays linear.
func withSemantics(g *Graph, text string, res *Resolution) *Resolution {
	if res != nil && res.Semantics == nil {
		res.Semantics = semanticsForResolution(g, text, res)
	}
	return res
}

// namedProperty returns the property concept (a color, a state) the request
// names: the value of a "change X to Y" request. The words that name the
// thing being changed ("background" in "change background to ...") are that
// thing, not a value: a state whose alias is "in background" tokenizes to
// just "background" and must not be taken as the value of the request.
func namedProperty(g *Graph, tokens []string, vocab map[string]bool, target *Concept) *Concept {
	objWords := map[string]bool{}
	if target != nil {
		for _, w := range Tokenize(target.Name) {
			objWords[w] = true
		}
		for _, a := range target.Aliases {
			for _, w := range Tokenize(a) {
				objWords[w] = true
			}
		}
	}
	var best *Concept
	bestLen := 0
	for _, c := range g.Concepts() {
		// A property is a color or a state; the menu entries and notions that
		// mention a color in passing ("change background to orange") are not.
		if c.Kind != KindColor && !strings.HasPrefix(c.ID, "state.") {
			continue
		}
		for _, alias := range c.Aliases {
			phrase := lemmatizeAll(Tokenize(alias), vocab)
			if len(phrase) == 0 || len(phrase) <= bestLen {
				continue
			}
			if _, ok := containsPhrase(tokens, phrase); !ok {
				continue
			}
			onlyTheThing := true
			for _, w := range phrase {
				if !objWords[w] {
					onlyTheThing = false
					break
				}
			}
			if onlyTheThing {
				continue
			}
			best, bestLen = c, len(phrase)
		}
	}
	return best
}

// randomColorRequested reports whether the request asks for a colour chosen
// at random ("change background to random color", "set the wallpaper to a
// random colour"): the value is a colour picked when the command runs.
func randomColorRequested(tokens []string, g *Graph, target *Concept) bool {
	random, color := false, false
	for _, w := range tokens {
		switch w {
		case "random", "rand", "arbitrary", "surprise", "surprising":
			random = true
		case "color", "colors", "colour", "colours":
			color = true
		}
	}
	if !random {
		return false
	}
	if color {
		return true
	}
	// "change the background to random": the thing being changed is a
	// surface whose colour is what can be chosen at random.
	if target == nil {
		return false
	}
	for _, cid := range append([]string{target.ID}, g.Lineage(target.ID)...) {
		switch cid {
		case "background", "desktop.wallpaper", "desktop", "image":
			return true
		}
	}
	return false
}

// reWorkspaceDest names a virtual desktop as a destination: "to workspace
// 2", "to the next workspace", "to another desktop".
var reWorkspaceDest = regexp.MustCompile(`(?i)\b(?:to|onto|into|on|towards)\s+(?:the\s+|a\s+|an\s+|another\s+|next\s+|previous\s+|other\s+|second\s+|third\s+|fourth\s+)?(?:virtual\s+)?(?:workspace|desktop)\b`)

// workspaceDestinationAction routes "move the file manager to workspace 2",
// "send the calculator to the next workspace" to switching workspaces with
// the named window moving along: the destination is a virtual desktop, not
// a spot on screen (nor a folder for the file manager's move). The window
// manager moves the window and shows that workspace (switchWorkspace).
func workspaceDestinationAction(g *Graph, res *Resolution, text string) *Resolution {
	if res == nil || res.Question != nil {
		return nil
	}
	t := strings.ToLower(strings.TrimSpace(text))
	if !reWorkspaceDest.MatchString(t) || (!strings.Contains(t, "workspace") && !strings.Contains(t, "desktop")) {
		return nil
	}
	moving := false
	for _, w := range []string{"move", "send", "put", "take", "bring", "shift"} {
		if strings.Contains(" "+t+" ", " "+w+" ") {
			moving = true
			break
		}
	}
	if !moving {
		return nil
	}
	switch res.ActionID {
	case "", "act.move", "act.send", "act.drag", "act.move-to-workspace", "act.switch-workspace":
	default:
		return nil
	}
	id := res.ActOn
	if id == "" {
		id = res.ConceptID
	}
	if id == "" || id == "workspace" || id == "desktop" || id == "display" || id == "background" {
		return nil
	}
	// Only a window moves to a workspace: a program (its window) or the
	// window itself, never a folder or a file.
	if !(id == CWindow || id == "desktop.window" || g.IsA(id, "program")) {
		return nil
	}
	if a, ok := g.Get("act.switch-workspace"); ok {
		res.ActionID, res.ActionName = a.ID, a.Name
	}
	res.Confidence = max(res.Confidence, 0.85)
	res.Reason += "; the window is moved to that workspace by the window manager"
	return res
}

// workspaceAction reads "switch/go/change/select … workspace" as switching
// workspaces whatever action word won the alias vote ("switch" alone is
// also "switch on"): the object names the action here.
func workspaceAction(g *Graph, res *Resolution, text string) *Resolution {
	if res.ConceptID != "workspace" && res.ActOn != "workspace" {
		return nil
	}
	if res.ActionID == "act.switch-workspace" {
		return nil
	}
	t := strings.ToLower(text)
	verb := false
	for _, w := range []string{"switch", "change", "go", "select", "next", "previous", "another", "first", "second", "third", "fourth", "workspace"} {
		if strings.Contains(t, w) {
			verb = true
			break
		}
	}
	if !verb || !strings.Contains(t, "workspace") && !strings.Contains(t, "desktop") {
		return nil
	}
	if a, ok := g.Get("act.switch-workspace"); ok {
		res.ActionID, res.ActionName = a.ID, a.Name
		res.Reason += "; switching workspaces is what one does to a workspace"
	}
	return res
}

// providerOf returns the concept that shows the given one and affords the goal.
func providerOf(g *Graph, c *Concept, actionID string) *Concept {
	var best *Concept
	bestP := 0.0
	bestAffords := false
	for _, e := range g.In(c.ID, RelShows) {
		p, ok := g.Get(e.From)
		if !ok || !p.Taskable {
			continue
		}
		clickFamily := actionID == "act.click" || actionID == "act.double-click" || actionID == "act.right-click"
		own := affords(g, p.ID, actionID)
		if actionID != "" && !g.IsA(p.ID, c.ID) && !own && !hasMeans(g, actionID, p.ID) && !(clickFamily && (affords(g, p.ID, "act.click") || affords(g, p.ID, "act.open"))) {
			continue
		}
		// A program that affords the action itself is the provider over one
		// that only reaches it through a generic means (a file manager shows
		// files best, but the text editor is what affords saving them).
		if best == nil || (own && !bestAffords) || (own == bestAffords && e.P > bestP) {
			best, bestP, bestAffords = p, e.P, own
		}
	}
	return best
}

func affords(g *Graph, conceptID, actionID string) bool {
	for _, cid := range g.Lineage(conceptID) {
		for _, e := range g.Out(cid, RelAffords) {
			if e.To == actionID {
				return true
			}
		}
	}
	return false
}

func hasMeans(g *Graph, goal, target string) bool {
	for _, e := range g.Out(goal, RelMeans) {
		if scope := e.MetaString("scope"); scope != "" && !g.IsA(target, scope) && !g.HasPartTo(target, scope) {
			continue
		}
		return true
	}
	return false
}

func expectsAfter(g *Graph, from, to, actionID string) bool {
	for _, e := range g.Out(from, RelExpect) {
		// What is expected may be a kind of the named thing: the button
		// expects the applications menu, which is a menu.
		if e.To != to && !g.IsA(e.To, to) {
			continue
		}
		for _, a := range e.MetaStrings("after") {
			if a == actionID {
				return true
			}
		}
	}
	return false
}

func containsString(list []string, v string) bool {
	for _, x := range list {
		if x == v {
			return true
		}
	}
	return false
}

// ResolveWithLLM asks a model to pick the concept and action when the local
// tokenizer finds none. It is the engine's single, minimal LLM request.
func ResolveWithLLM(ctx context.Context, llmAccess interface {
	Client(provider, model string) (llm.Client, string, error)
}, provider, model, thinking string, g *Graph, text string) *Resolution {
	return ResolveWithLLMContext(ctx, llmAccess, provider, model, thinking, g, text, "")
}

// ResolveWithLLMContext is ResolveWithLLM with what the user asked to keep
// (goals, preferences, constraints) included in the prompt, so a request that
// needs outside knowledge is read in the light of what the user wants.
func ResolveWithLLMContext(ctx context.Context, llmAccess interface {
	Client(provider, model string) (llm.Client, string, error)
}, provider, model, thinking string, g *Graph, text, memoryContext string) *Resolution {
	if llmAccess == nil {
		return nil
	}
	client, resolvedModel, err := llmAccess.Client(provider, model)
	if err != nil || client == nil {
		logf("llm resolver unavailable: %v", err)
		return nil
	}
	var options []string
	for _, c := range g.Concepts() {
		if c.Taskable {
			options = append(options, fmt.Sprintf("%q: %s (aliases: %s)", c.ID, c.Description, strings.Join(c.Aliases, ", ")))
		}
	}
	var actions []string
	for _, a := range g.Concepts() {
		if a.Kind == KindAction {
			actions = append(actions, a.ID)
		}
	}
	prompt := fmt.Sprintf("You map a desktop task to one target concept and one action (goal).\nConcepts:\n%s\nActions: %s\nTask: %q\nReply with JSON only: {\"concept\":\"<concept id>\",\"action\":\"<action id>\",\"key\":\"<optional key>\",\"text\":\"<optional text to type>\"}. Use concept \"none\" when nothing fits.",
		strings.Join(options, "\n"), strings.Join(actions, ", "), text)
	if memoryContext != "" {
		prompt = "What the user wants remembered (goals, preferences, constraints):\n" + memoryContext + "\n" + prompt
	}
	req := &llm.ChatCompletionRequest{Model: resolvedModel, Messages: []llm.Message{
		{Role: llm.RoleSystem, Content: "You answer with JSON only."},
		{Role: llm.RoleUser, Content: prompt},
	}, JSONMode: true, MaxTokens: 200, ThinkingLevel: thinking}
	resp, err := client.CreateChatCompletion(ctx, req)
	if err != nil || resp == nil || len(resp.Choices) == 0 {
		logf("llm resolver failed: %v", err)
		return nil
	}
	var out struct {
		Concept string `json:"concept"`
		Action  string `json:"action"`
		Key     string `json:"key"`
		Text    string `json:"text"`
	}
	content := resp.Choices[0].Message.Content
	if i, j := strings.Index(content, "{"), strings.LastIndex(content, "}"); i >= 0 && j > i {
		content = content[i : j+1]
	}
	if err := json.Unmarshal([]byte(content), &out); err != nil {
		return nil
	}
	c, ok := g.Get(out.Concept)
	if !ok || out.Concept == "none" {
		return nil
	}
	actionID := out.Action
	if a, ok := g.Get(actionID); !ok || a.Kind != KindAction {
		if id, _, ok := primaryAffordance(g, c.ID); ok {
			actionID = id
		} else {
			return nil
		}
	}
	a, _ := g.Get(actionID)
	params := map[string]any{}
	if out.Key != "" {
		params["key"] = out.Key
	}
	if out.Text != "" {
		params["text"] = out.Text
	}
	res := &Resolution{ConceptID: c.ID, ConceptName: c.Name, ActionID: actionID, ActionName: a.Name, Confidence: 0.6, Tokens: Tokenize(text), Reason: "chosen by llm", Params: params}
	return withSemantics(g, text, res)
}

var (
	reNamedPhrase  = regexp.MustCompile(`(?i)\b(?:with\s+(?:the\s+)?name|named|called|name)\s+(.+)`)
	reTrailingPath = regexp.MustCompile(`(?i)\s+\b(?:in|inside|into|under|at|on)\s+(?:(?:the|my|your|our|a|an)\s+)?(?:file\s*system|filesystem|root|home|desktop|downloads|documents|pictures|music|videos|[~/\.][^\s]*|(?:[a-z0-9_-]+\s+){0,2}(?:folder|directory|dir))\b.*$`)
	reDirectCreate = regexp.MustCompile(`(?i)\b(?:folder|directory|dir|mkdir|file|mkfile|touch)\s+(?:(?:called|named)\s+)?([A-Za-z0-9_.\-\/]+)`)
	reExplicitPath = regexp.MustCompile(`(?i)\b(?:in|inside|into|under|at|on|from|off)\s+(?:(?:the|my|your|our|a|an)\s+)?((?:~\/|\/|\.\.?\/)[^\s,;]+|file\s*system|filesystem|root|home(?:\s+folder|\s+dir(?:ectory)?)?|desktop|downloads|documents|pictures|music|videos)\b`)
	reFindPrefix   = regexp.MustCompile(`(?i)^.*?\b(?:find|search\s+for|search|locate|look\s+for|where\s+is)\s+`)
	reToPath       = regexp.MustCompile(`(?i)\b(?:to|into|onto|as)\s+((?:~\/|\.\.?\/|\/)[^\s,;]+)`)
	reTypeColon    = regexp.MustCompile(`(?i)^\s*type\s*:\s*(.+)$`)
)

var numberWords = map[string]int{
	"one": 1, "two": 2, "couple": 2, "both": 2, "three": 3, "four": 4, "five": 5,
	"six": 6, "seven": 7, "eight": 8, "nine": 9, "ten": 10,
}

func containsAnyToken(tokens []string, words ...string) bool {
	for _, t := range tokens {
		for _, w := range words {
			if t == w {
				return true
			}
		}
	}
	return false
}

// extractCount parses a cardinal count from tokens ("close 3 windows" → 3,
// "close two windows" → 2). Returns 0 when no count is present.
func extractCount(tokens []string) int {
	for i, w := range tokens {
		if n, ok := numberWords[w]; ok {
			return n
		}
		if n, ok := pixelCount(w); ok && n > 0 && n <= 50 {
			// Skip numbers that look like coordinates ("to 500 300") or pixel shifts ("by 200").
			if i > 0 && (tokens[i-1] == "by" || tokens[i-1] == "x" || tokens[i-1] == "y") {
				continue
			}
			return n
		}
	}
	return 0
}

// extractCreateName extracts the raw, case-preserving name of a folder or file
// to create from the original request text.
func extractCreateName(text string) string {
	if q := QuotedText(text); q != "" {
		return strings.TrimSpace(q)
	}
	if m := reNamedPhrase.FindStringSubmatch(text); m != nil {
		raw := reTrailingPath.ReplaceAllString(m[1], "")
		raw = strings.TrimSpace(strings.Trim(raw, `"'.,;:`))
		if raw != "" {
			return raw
		}
	}
	if m := reDirectCreate.FindStringSubmatch(text); m != nil {
		cand := strings.TrimSpace(strings.Trim(m[1], `"'.,;:`))
		low := strings.ToLower(cand)
		skip := map[string]bool{
			"in": true, "inside": true, "on": true, "at": true, "under": true,
			"with": true, "named": true, "called": true, "name": true, "the": true,
			"a": true, "an": true, "new": true, "here": true, "please": true,
			"for": true, "to": true, "of": true, "and": true, "then": true,
		}
		if cand != "" && !skip[low] {
			return cand
		}
	}
	return ""
}

// pathLooksLikeDir reports whether a written path names a folder: it ends in
// a slash or its last part has no extension ("/tmp/tht123", "/root/backup/").
func pathLooksLikeDir(p string) bool {
	p = strings.TrimSpace(p)
	if strings.HasSuffix(p, "/") {
		return true
	}
	base := p
	if i := strings.LastIndex(p, "/"); i >= 0 {
		base = p[i+1:]
	}
	return base == "" || !strings.Contains(base, ".")
}

// fileObjectAction reports whether a verb acts on a file or a folder, so a
// path written in the request is that thing's path: opening, creating,
// deleting, renaming, copying, searching, saving, reading.
func fileObjectAction(actionID string) bool {
	switch actionID {
	case "act.open", "act.create", "act.delete", "act.rename", "act.copy", "act.move",
		"act.save", "act.save-as", "act.find", "act.search", "act.list", "act.cd", "act.extract", "act.compress":
		return true
	case "act.type", "act.run":
		return false
	}
	return false
}

// reFileName matches a file name written out ("junk.txt", "notes_v2.md").
var reFileName = regexp.MustCompile(`(?i)\b([A-Za-z0-9_-]+\.[A-Za-z0-9]{1,6})\b`)

// fileNameIn returns the file name written in the request ("junk.txt"),
// ignoring website addresses ("example.com").
func fileNameIn(text string) string {
	if _, _, ok := siteDomainIn(text); ok {
		return ""
	}
	m := reFileName.FindStringSubmatch(text)
	if m == nil {
		return ""
	}
	switch strings.ToLower(filepathExt(m[1])) {
	case "com", "org", "net", "io", "dev", "edu", "gov", "co":
		return ""
	}
	return m[1]
}

func filepathExt(name string) string {
	if i := strings.LastIndex(name, "."); i >= 0 {
		return name[i+1:]
	}
	return ""
}

// extractPath extracts a filesystem path or standard directory mentioned after
// in/inside/under/at/on.
func extractPath(text string) string {
	m := reExplicitPath.FindStringSubmatch(text)
	if m == nil {
		return ""
	}
	raw := strings.TrimSpace(strings.TrimRight(m[1], ".,;:"))
	low := strings.ToLower(raw)
	switch {
	case low == "file system" || low == "filesystem" || low == "root":
		return "/"
	case strings.HasPrefix(low, "home"):
		return "~"
	case low == "desktop":
		return "~/Desktop"
	case low == "downloads":
		return "~/Downloads"
	case low == "documents":
		return "~/Documents"
	case low == "pictures":
		return "~/Pictures"
	case low == "music":
		return "~/Music"
	case low == "videos":
		return "~/Videos"
	default:
		return raw
	}
}

// extractSearchQuery extracts the filename or pattern to search for in a
// find/search request, preserving case and glob/filename characters.
func extractSearchQuery(text string) string {
	if q := QuotedText(text); q != "" {
		return strings.TrimSpace(q)
	}
	rest := reFindPrefix.ReplaceAllString(text, "")
	if rest == text {
		return ""
	}
	rest = reTrailingPath.ReplaceAllString(rest, "")
	rest = strings.TrimSpace(rest)
	// Strip leading filler words ("a file named", "the folder called", "something called").
	fillers := map[string]bool{
		"a": true, "an": true, "the": true, "for": true, "file": true, "files": true,
		"folder": true, "folders": true, "dir": true, "directory": true, "directories": true,
		"something": true, "anything": true, "named": true, "called": true, "with": true, "name": true, "my": true,
		"all": true, "every": true, "any": true,
	}
	fields := strings.Fields(rest)
	start := 0
	for start < len(fields) && fillers[strings.ToLower(strings.Trim(fields[start], `"'.,;:`))] {
		start++
	}
	if start >= len(fields) {
		return ""
	}
	query := strings.TrimSpace(strings.Trim(strings.Join(fields[start:], " "), `"'.,;:`))
	// "all .txt files", "*.txt files", "plain text files": what is searched
	// for is the pattern, not the phrase around it.
	low := strings.ToLower(query)
	namedFiles := strings.HasSuffix(low, " files") || strings.HasSuffix(low, " file")
	for _, suffix := range []string{" files", " file"} {
		low = strings.TrimSuffix(low, suffix)
	}
	switch {
	case strings.HasPrefix(low, ".") && !strings.ContainsAny(low[1:], "/. "):
		query = "*" + low
	case low == "text" || low == "plain text" || low == "txt":
		query = "*.txt"
	case namedFiles && !strings.ContainsAny(low, " *?"):
		query = low
	}
	return query
}

// extractUnknownProgram extracts the raw name of an app/program when the user
// asks to launch/open something not yet in the concept graph.
func extractUnknownProgram(text string, actionPhrase []string) string {
	if q := QuotedText(text); q != "" {
		return strings.TrimSpace(q)
	}
	skip := map[string]bool{
		"the": true, "a": true, "an": true, "please": true, "can": true, "you": true,
		"app": true, "application": true, "program": true, "software": true, "tool": true,
		"named": true, "called": true, "me": true, "my": true, "up": true,
	}
	for _, w := range actionPhrase {
		skip[w] = true
	}
	for _, w := range []string{"open", "launch", "start", "run", "show", "opening", "launching", "starting", "running"} {
		skip[w] = true
	}
	var out []string
	for _, raw := range strings.Fields(text) {
		clean := strings.Trim(raw, `"'.,;:!?`)
		if clean == "" || skip[strings.ToLower(clean)] {
			continue
		}
		out = append(out, clean)
	}
	return strings.Join(out, " ")
}

// ---- measures -----------------------------------------------------------------

var (
	reMeasurePx   = regexp.MustCompile(`(\d+)\s*(?:px|pixels?|points?)\b`)
	reMeasureFrac = regexp.MustCompile(`\b(\d+)\s*/\s*(\d+)\b`)
	reMeasurePct  = regexp.MustCompile(`(\d+(?:\.\d+)?)\s*(?:%|percent\b)`)
	reMeasureWord = regexp.MustCompile(`\b(?:(one|two|three|an?|1|2|3)\s+)?(halves|half|thirds?|quarters?|fourths?)\b`)
)

// hyphenCorners are the hyphenated corner and side names, folded to their two
// words before hyphens become negation words.
var hyphenCorners = [][2]string{
	{"top-left", "top left"}, {"top-right", "top right"}, {"bottom-left", "bottom left"}, {"bottom-right", "bottom right"},
	{"upper-left", "upper left"}, {"upper-right", "upper right"}, {"lower-left", "lower left"}, {"lower-right", "lower right"},
	{"top-center", "top center"}, {"bottom-center", "bottom center"}, {"left-center", "left center"}, {"right-center", "right center"},
}

// fracToken is a fraction of a whole as a word (f500 = half), so it survives
// tokenizing like any other word.
func fracToken(f float64) string { return fmt.Sprintf(" f%03d ", int(math.Round(f*1000))) }

func fracTokenValue(w string) (float64, bool) {
	if len(w) != 4 || w[0] != 'f' {
		return 0, false
	}
	n, err := strconv.Atoi(w[1:])
	if err != nil || n <= 0 || n >= 1000 {
		return 0, false
	}
	return float64(n) / 1000, true
}

// normalizeMeasures rewrites the quantities of a request into fractions every
// command understands: "300px", "300 pixels" stay a count of pixels, and
// "1/3", "a third", "half", "20 percent" become a fraction of the whole
// (the screen for a move, the window for a resize).
func normalizeMeasures(text string) string {
	text = reMeasurePx.ReplaceAllString(text, " $1 ")
	text = reMeasureFrac.ReplaceAllStringFunc(text, func(m string) string {
		parts := strings.Split(strings.TrimSpace(m), "/")
		a, _ := strconv.Atoi(strings.TrimSpace(parts[0]))
		b, _ := strconv.Atoi(strings.TrimSpace(parts[1]))
		if a == 0 || b == 0 {
			return m
		}
		return fracToken(float64(a) / float64(b))
	})
	text = reMeasurePct.ReplaceAllStringFunc(text, func(m string) string {
		v, _ := strconv.ParseFloat(reMeasurePct.FindStringSubmatch(m)[1], 64)
		return fracToken(v / 100)
	})
	// A hyphenated corner ("top-left", "bottom-right") is one corner, not a
	// minus sign: fold it to its two words before hyphens become "neg". The
	// table is precomputed: Tokenize calls this on every word of every alias.
	for _, c := range hyphenCorners {
		if strings.Contains(text, c[0]) {
			text = strings.ReplaceAll(text, c[0], c[1])
		}
	}
	text = strings.ReplaceAll(text, "-", " neg ") // a minus before a value flips it: "-80%" shrinks
	text = reMeasureWord.ReplaceAllStringFunc(text, func(m string) string {
		parts := reMeasureWord.FindStringSubmatch(m)
		mult := map[string]float64{"one": 1, "a": 1, "an": 1, "1": 1, "two": 2, "2": 2, "three": 3, "3": 3}[parts[1]]
		if mult == 0 {
			mult = 1
		}
		var base float64
		switch strings.TrimSuffix(parts[2], "s") {
		case "half", "halve":
			base = 0.5
		case "third":
			base = 1.0 / 3
		case "quarter", "fourth":
			base = 0.25
		}
		if base == 0 {
			return m
		}
		return fracToken(mult * base)
	})
	return text
}

// resizeAdjective turns a request that sizes something ("make the window
// wider", "make it a third taller") into a resize: "make" must not read as
// creating a window when a sizing word follows it.
func resizeAdjective(g *Graph, res *Resolution, text string) *Resolution {
	if res.ActionID == "act.resize" {
		return nil
	}
	// "close the bigger terminal window", "minimize the larger one": the
	// size word picks WHICH window is meant, it does not ask to resize one —
	// the action is still closing (minimizing) the window of that size.
	if res.ActionID == "act.close" || res.ActionID == "act.minimize" || res.ActionID == "act.close-all" {
		if size := windowSizeWord(text); size != "" {
			if res.Params == nil {
				res.Params = map[string]any{}
			}
			res.Params["size"] = size
			return res
		}
	}
	sizing := false
	for _, w := range []string{"wider", "broader", "narrower", "thinner", "taller", "shorter", "bigger", "larger", "smaller", "resize"} {
		if strings.Contains(" "+text+" ", " "+w+" ") {
			sizing = true
			break
		}
	}
	if !sizing {
		return nil
	}
	if a, ok := g.Get("act.resize"); ok {
		res.ActionID, res.ActionName = "act.resize", a.Name
		for k, v := range destination(Tokenize(text)) {
			if _, have := res.Params[k]; !have || k == "dx" || k == "dy" {
				res.Params[k] = v
			}
		}
		if x, ok := res.Params["toX"].(int); ok {
			if y, ok2 := res.Params["toY"].(int); ok2 && x > 0 && y > 0 {
				res.Params["width"], res.Params["height"] = x, y
				delete(res.Params, "toX")
				delete(res.Params, "toY")
			}
		}
		lower := strings.ToLower(text)
		for _, w := range []string{"smaller", "shrink", "narrower", "shorter", "lower"} {
			if strings.Contains(" "+lower+" ", " "+w+" ") {
				res.Params["direction"] = "smaller"
			}
		}
		for _, w := range []string{"bigger", "larger", "wider", "taller", "grow"} {
			if strings.Contains(" "+lower+" ", " "+w+" ") {
				res.Params["direction"] = "larger"
			}
		}
		res.Reason = "sized by a resize: " + res.Reason
		return res
	}
	return nil
}

// windowSizeWord reads the size word that picks which window is meant ("the
// bigger one", "the smallest window", "the maximized one"): "bigger" by
// area, "smaller" by area, "" when no size is named.
func windowSizeWord(text string) string {
	for _, w := range Tokenize(strings.ToLower(text)) {
		switch w {
		case "small", "smaller", "smallest", "narrow", "thinner", "shorter", "tiny", "minimized":
			return "smaller"
		case "big", "bigger", "biggest", "large", "larger", "largest", "maximized", "wide", "widest", "tall", "tallest":
			return "bigger"
		}
	}
	return ""
}

// contextTokens are the content words of the whole request that lie outside
// the matched alias phrases: what the task is about beyond the name.
func contextTokens(g *Graph, whole string, phrases [][]string) map[string]bool {
	if strings.TrimSpace(whole) == "" {
		return nil
	}
	vocab := vocabulary(g)
	tokens := Tokenize(whole)
	for i, w := range tokens {
		tokens[i] = lemmatize(w, vocab)
	}
	inPhrase := map[string]bool{}
	for _, ph := range phrases {
		for _, w := range ph {
			inPhrase[w] = true
		}
	}
	out := map[string]bool{}
	for _, w := range tokens {
		if stopWords[w] || inPhrase[w] || len(w) < 2 {
			continue
		}
		out[w] = true
	}
	return out
}

// routeScore grades a candidate for a shared alias by context: the task's
// words met in the concept's neighborhood (its parts, kinds, what it affords,
// what it shows — two levels), the concept being on screen, its prior, and
// the user's approvals of it before.
func routeScore(g *Graph, c *Concept, ctx map[string]bool, rc ResolveContext) float64 {
	if len(ctx) == 0 && rc.OnScreen == nil && rc.History == nil && rc.Site == "" {
		return 0
	}
	neigh := map[string]bool{}
	addTokens := func(id string) {
		if n, ok := g.Get(id); ok {
			for _, w := range Tokenize(n.Name) {
				neigh[w] = true
			}
			for _, a := range n.Aliases {
				for _, w := range Tokenize(a) {
					neigh[w] = true
				}
			}
		}
	}
	addTokens(c.ID)
	// What the concept is made of and what it can do (one level), then what
	// those are made of and can do (two levels). Subkinds count only under a
	// part (the digit buttons of a number pad), never under the concept's own
	// kind: every program is a subkind of "program", and that says nothing.
	neighTokens := func(id string, withSubkinds bool) {
		addTokens(id)
		if len(g.In(id, RelIsA)) > 8 {
			// A generic hub reached as a part ("program", "file", "window"):
			// its own relations belong to every program alike — not context.
			return
		}
		for _, rel := range []string{RelHasPart, RelAffords, RelShows, RelRequires, RelExpect, RelLocated, RelMeans, RelDoneBy, RelValidatedBy, RelProbedBy, RelIsA} {
			for _, e := range g.Out(id, rel) {
				addTokens(e.To)
			}
		}
		// Subkinds of a part only when the part is a thing with a few kinds (a
		// number pad's digit buttons), not a generic hub ("program", "file",
		// "process": their subkinds are every program, every file).
		if withSubkinds && len(g.In(id, RelIsA)) <= 8 {
			for _, e := range g.In(id, RelIsA) {
				addTokens(e.From)
			}
		}
	}
	for _, rel := range []string{RelHasPart, RelAffords, RelShows, RelRequires, RelExpect, RelLocated, RelMeans, RelDoneBy, RelValidatedBy, RelProbedBy} {
		for _, e := range g.Out(c.ID, rel) {
			neighTokens(e.To, rel == RelHasPart)
			if len(g.In(e.To, RelIsA)) <= 8 && len(g.In(e.To, RelIsA)) >= 0 {
				for _, rel2 := range []string{RelHasPart, RelAffords, RelShows, RelMeans, RelIsA} {
					for _, e2 := range g.Out(e.To, rel2) {
						addTokens(e2.To)
					}
				}
			}
		}
	}
	if len(g.In(c.ID, RelIsA)) <= 8 {
		for _, e := range g.In(c.ID, RelIsA) {
			addTokens(e.From) // the concept's own subkinds (a calculator's kinds)
		}
	}
	hits := 0
	for w := range ctx {
		if neigh[w] {
			hits++
		}
	}
	score := 2.0 * float64(hits) / float64(max(1, len(ctx)))
	// Being on screen and having been chosen before count for a thing, never
	// for a kind that everything is ("program" is on screen whenever any
	// window is; a request that once resolved to it must not make every
	// later request resolve to it too).
	generic := len(g.In(c.ID, RelIsA)) > 8 || c.ID == "program" || c.ID == "window" || c.ID == "desktop.window" || c.ID == "icon"
	if rc.OnScreen != nil && !generic && rc.OnScreen(c.ID) {
		score += 3
	}
	// A browser open now is the context of a request about a tab: its tab
	// strip (or the site in its address bar) makes the tab the browser's tab
	// even when this particular tab's label did not read.
	if !generic && (c.ID == "browser.tab" || g.IsA(c.ID, "browser.tab")) {
		ownOnScreen := rc.OnScreen != nil && rc.OnScreen(c.ID)
		if !ownOnScreen && (rc.Site != "" || (rc.OnScreen != nil && (rc.OnScreen("browser.tab-bar") || rc.OnScreen("desktop.web-browser") || rc.OnScreen("browser.window") || rc.OnScreen("web.page") || rc.OnScreen("web.site")))) {
			score += 2.5
		}
	}
	score += c.Prior * 0.5
	if rc.History != nil && !generic {
		score += min(2, rc.History(c.ID))
	}
	return round(score, 3)
}

// mentionsWebsite reports whether a request names a website ("open the
// official website", "the web site of ..."): a search in the same request is
// then looked up on the web, not on this computer's disk.
func mentionsWebsite(text string) bool {
	low := strings.ToLower(text)
	for _, w := range []string{"official website", "official site", "official web site", "website", "web site", "homepage", "home page", "online", "the web", "on the internet", "google "} {
		if strings.Contains(low, w) {
			return true
		}
	}
	return false
}

// carriesWebWords reports whether a search query still carries the words
// that said WHERE to search ("web for vlc" from "search the web for vlc"):
// they are not what is searched for.
func carriesWebWords(query string) bool {
	for _, w := range strings.Fields(strings.ToLower(query)) {
		switch w {
		case "web", "online", "internet":
			return true
		}
	}
	return false
}

// webSearchWanted reports whether a search is looked up on the web: the
// request says so ("search the web", "online", "google"), or its query is a
// question about something ("what is vlc", "how to ...") rather than a file
// or folder name on this computer.
func webSearchWanted(text, query string, path any) bool {
	if p, _ := path.(string); p != "" {
		return false
	}
	low := strings.ToLower(text)
	for _, w := range []string{"web", "online", "internet", "google", "duckduckgo", "wikipedia"} {
		if strings.Contains(low, w) {
			return true
		}
	}
	q := strings.ToLower(strings.TrimSpace(query))
	for _, pre := range []string{"what is", "what are", "what's", "who is", "who was", "how to", "how do", "how does",
		"why ", "where can", "when was", "when is", "meaning of", "definition of", "which "} {
		if strings.HasPrefix(q, pre) {
			return true
		}
	}
	return false
}

// indexToken returns the first position of a token in a token list (-1 when
// absent).
func indexToken(tokens []string, want string) int {
	for i, w := range tokens {
		if w == want {
			return i
		}
	}
	return -1
}

// pageChromeTarget reports whether a concept is part of the browser's own
// interface (its tabs, toolbar, menus) rather than the page it shows: a
// named text ("About") is looked for in the page content before it is taken
// for a tab.
func pageChromeTarget(g *Graph, id string) bool {
	if id == "browser.chrome" || g.HasPartTo(id, "browser.chrome") {
		return true
	}
	for _, p := range []string{"browser.tab", "browser.entry", "browser.menu", "net.scheme"} {
		if id == p || strings.HasPrefix(id, p+".") || g.IsA(id, p) {
			return true
		}
	}
	return false
}

// pageContentTarget reports whether a concept is the page content itself (the
// web page or the site shown) rather than a piece of the browser's own
// interface: a click the request says is on page words ("click on About
// website", after the previous request "go to freebsd.org") picks the words
// in the page, never a tab.
func pageContentTarget(g *Graph, id string) bool {
	switch id {
	case "web.page", "web-page", "web.site", "web.page.content", "web.page.text", "web.page.nav", "web.page.header":
		return true
	}
	return false
}

// pageWord reports whether a word names a page or a site in general ("about
// website" — the website is where the words are, not the words themselves).
func pageWord(w string) bool {
	switch w {
	case "website", "webpage", "site", "page", "web", "internet", "html", "content":
		return true
	}
	return false
}

// chromeWord reports whether a word names part of the browser's own
// interface (a tab, the address bar, a navigation button), not the page.
func chromeWord(w string) bool {
	switch w {
	case "tab", "tabs", "address", "url", "reload", "refresh", "back", "forward", "stop", "home",
		"bookmark", "bookmarks", "star", "menu", "downloads", "history", "extension", "profile",
		"close", "minimize", "maximize", "window", "title", "bar", "toolbar", "button", "browser":
		return true
	}
	return false
}

// browserContextOnScreen reports whether a browser is part of the current
// context: a site is shown in its address bar, or its window, tab strip or
// page is on screen.
func browserContextOnScreen(g *Graph, rc ResolveContext) bool {
	if rc.Site != "" {
		return true
	}
	if rc.OnScreen == nil {
		return false
	}
	for _, id := range []string{"browser.tab", "browser.tab-bar", "desktop.web-browser", "browser.window", "web.site", "web.page", "browser.viewport"} {
		if rc.OnScreen(id) {
			return true
		}
	}
	return false
}

// entryNamed finds the concept a menu entry name refers to ("settings" in
// "settings submenu"): the best alias phrase met in the qualifier words,
// routed by the context of the whole request.
func entryNamed(g *Graph, qual []string, rc ResolveContext, vocab map[string]bool) *Concept {
	if len(qual) == 0 {
		return nil
	}
	var ctx map[string]bool
	if rc.Whole != "" {
		ctx = contextTokens(g, rc.Whole, [][]string{qual})
	}
	type cand struct {
		c      *Concept
		phrase []string
		route  float64
	}
	var cands []cand
	for _, c := range g.Concepts() {
		if !c.IsObject() || c.Passive || c.Hidden {
			continue
		}
		for _, a := range c.Aliases {
			ph := lemmatizeAll(Tokenize(a), vocab)
			if len(ph) == 0 {
				continue
			}
			if _, ok := containsPhrase(qual, ph); !ok {
				continue
			}
			cands = append(cands, cand{c: c, phrase: ph, route: routeScore(g, c, ctx, rc)})
			break
		}
	}
	if len(cands) == 0 {
		return nil
	}
	sort.SliceStable(cands, func(i, j int) bool {
		if len(cands[i].phrase) != len(cands[j].phrase) {
			return len(cands[i].phrase) > len(cands[j].phrase)
		}
		if cands[i].route != cands[j].route {
			return cands[i].route > cands[j].route
		}
		if cands[i].c.Taskable != cands[j].c.Taskable {
			return cands[i].c.Taskable
		}
		if cands[i].c.Prior != cands[j].c.Prior {
			return cands[i].c.Prior > cands[j].c.Prior
		}
		return cands[i].c.ID < cands[j].c.ID
	})
	return cands[0].c
}

func uniq(in []string) []string {
	seen := map[string]bool{}
	var out []string
	for _, v := range in {
		if !seen[v] {
			seen[v] = true
			out = append(out, v)
		}
	}
	return out
}

// isNumberToken reports whether a token is a plain or word number.
func isNumberToken(w string) bool {
	if _, ok := pixelCount(w); ok {
		return true
	}
	_, ok := wordNumbers[w]
	return ok
}

func isTimeUnitToken(w string) bool {
	switch w {
	case "second", "seconds", "sec", "minute", "minutes", "min", "hour", "hours", "hr", "millisecond", "milliseconds", "ms":
		return true
	}
	return false
}

var wordNumbers = map[string]int{
	"one": 1, "two": 2, "three": 3, "four": 4, "five": 5, "six": 6, "seven": 7,
	"eight": 8, "nine": 9, "ten": 10, "fifteen": 15, "twenty": 20, "thirty": 30,
	"forty": 40, "fifty": 50, "sixty": 60, "a": 1, "an": 1,
}

// waitDurationMs reads a wait duration from the tokens ("wait for 5 minutes",
// "wait 30 seconds", "wait a minute"): a time unit, with the number before
// it when one was spoken (the article of "a minute" is dropped by the
// tokenizer, so a unit with no number before it counts as one).
func waitDurationMs(tokens []string) (int, bool) {
	for i, t := range tokens {
		var mult int
		switch t {
		case "millisecond", "milliseconds", "ms":
			mult = 1
		case "second", "seconds", "sec":
			mult = 1000
		case "minute", "minutes", "min":
			mult = 60 * 1000
		case "hour", "hours", "hr":
			mult = 60 * 60 * 1000
		default:
			continue
		}
		n := 1
		if i > 0 {
			if v, ok := pixelCount(tokens[i-1]); ok {
				n = v
			} else if v, ok := wordNumbers[tokens[i-1]]; ok {
				n = v
			}
		}
		if n <= 0 {
			continue
		}
		ms := n * mult
		if ms > 24*60*60*1000 {
			ms = 24 * 60 * 60 * 1000
		}
		return ms, true
	}
	return 0, false
}

// sameTokens reports whether two token lists are identical.
func sameTokens(a, b []string) bool {
	if len(a) != len(b) {
		return false
	}
	for i := range a {
		if a[i] != b[i] {
			return false
		}
	}
	return true
}

// correctTypos reads a misspelled word as the nearest word the concept space
// knows, when it is one small slip away (a transposition, a missing or extra
// letter: "mneu" → menu, "temirnal" → terminal, "chnage" → change) and the
// nearest word is unambiguous. Words that are already known, numbers, paths,
// URLs and names carrying symbols are never touched, and a word with two
// equally near candidates is left as typed.
func correctTypos(tokens []string, vocab map[string]bool) []string {
	out := append([]string(nil), tokens...)
	for i, w := range tokens {
		if vocab[w] || len(w) < 4 || !isAlphaWord(w) {
			continue
		}
		// Short words get one edit only (a four-letter word must be a
		// transposition of another four-letter word: "mneu" → menu); long
		// words may be two slips away.
		maxD := 2
		if len(w) <= 6 {
			maxD = 1
		}
		best, bestD, tie := "", maxD+1, false
		for v := range vocab {
			if len(v) < 4 || abs64(len(v)-len(w)) > maxD {
				continue
			}
			if len(w) == 4 && len(v) != 4 {
				continue
			}
			d := osaDistance(w, v)
			switch {
			case d < bestD:
				best, bestD, tie = v, d, false
			case d == bestD && v != best:
				tie = true
			}
		}
		if best != "" && bestD <= maxD && !tie {
			out[i] = best
		}
	}
	return out
}

// osaDistance is the optimal string alignment distance (Levenshtein with an
// adjacent transposition counted as one edit) — the slips a typed word makes.
func osaDistance(a, b string) int {
	la, lb := len(a), len(b)
	if la == 0 {
		return lb
	}
	if lb == 0 {
		return la
	}
	prev := make([]int, lb+1)
	cur := make([]int, lb+1)
	prev2 := make([]int, lb+1)
	for j := 0; j <= lb; j++ {
		prev[j] = j
	}
	for i := 1; i <= la; i++ {
		cur[0] = i
		for j := 1; j <= lb; j++ {
			cost := 1
			if a[i-1] == b[j-1] {
				cost = 0
			}
			d := min(prev[j]+1, cur[j-1]+1)
			if v := prev[j-1] + cost; v < d {
				d = v
			}
			if i > 1 && j > 1 && a[i-1] == b[j-2] && a[i-2] == b[j-1] {
				if v := prev2[j-2] + 1; v < d {
					d = v
				}
			}
			cur[j] = d
		}
		prev2, prev, cur = prev, cur, prev2
	}
	return prev[lb]
}

// isAlphaWord reports whether a token is a plain word of letters: only those
// are typo-corrected (a key combination "ctrl+c", a path, a number or a name
// with symbols is something the request means literally).
func isAlphaWord(w string) bool {
	if w == "" {
		return false
	}
	for _, r := range w {
		if r < 'a' || r > 'z' {
			return false
		}
	}
	return true
}

// ---- Websites: domains as values --------------------------------------------

// reSiteDomain matches a website address written in a request: a host name
// with a top-level domain ("kernel.org", "www.example.com/path",
// "https://example.com").
var reSiteDomain = regexp.MustCompile(`(?i)(?:https?://)?(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,24}(?:/[^\s,;]*)?`)

// reSiteIP matches a website address whose host is an IP address: a local
// test page or a device on the network ("http://127.0.0.1:8001/",
// "192.168.1.10:8080/x", "10.0.0.5"). Four dotted numbers are no domain name
// (the domain pattern needs a letter top-level domain), so an address of an
// IP host is read on its own.
var reSiteIP = regexp.MustCompile(`(?i)(?:https?://)?\d{1,3}(?:\.\d{1,3}){3}(?::\d{1,5})?(?:/[^\s,;]*)?`)

// reSiteHostPort matches a website address with an explicit port: a host
// name or "localhost" followed by ":port" ("localhost:8000",
// "r4a.test:8001/", "http://example.com:8080/x"). The bare host and port are
// the site ("localhost:8001"); a time ("10:30") has no dotted host and is no
// address.
var reSiteHostPort = regexp.MustCompile(`(?i)(?:https?://)?(?:localhost|(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?):\d{1,5}(?:/[^\s,;]*)?`)

// siteAddressRes are the patterns a website address is written in, in the
// order an address is read: an IP host or a host with a port before a plain
// domain (a domain with a port is the host and its port, never the bare
// domain with the port dropped).
var siteAddressRes = []*regexp.Regexp{reSiteIP, reSiteHostPort, reSiteDomain}

// siteAddressHost is the host of a written address: no scheme, no path, no
// trailing dot. "127.0.0.1:8001" stays "127.0.0.1:8001" (the port names the
// site as much as the host does).
func siteAddressHost(raw string) string {
	host := raw
	if i := strings.Index(host, "://"); i >= 0 {
		host = host[i+3:]
	}
	if i := strings.IndexAny(host, "/?#"); i >= 0 {
		host = host[:i]
	}
	return strings.ToLower(strings.TrimSuffix(host, "."))
}

// isIPv4Host reports whether s is four decimal numbers separated by dots
// ("127.0.0.1", "192.168.1.10"): an IP host, not a domain name.
func isIPv4Host(s string) bool {
	parts := strings.Split(s, ".")
	if len(parts) != 4 {
		return false
	}
	for _, p := range parts {
		if p == "" || len(p) > 3 {
			return false
		}
		n := 0
		for _, r := range p {
			if r < '0' || r > '9' {
				return false
			}
			n = n*10 + int(r-'0')
		}
		if n > 255 {
			return false
		}
	}
	return true
}

// domainFileExt are endings that look like a top-level domain but name a
// file ("notes.md", "config.json", "image.png"): the word before them is a
// file name, not a website address.
var domainFileExt = map[string]bool{
	"txt": true, "md": true, "json": true, "xml": true, "yaml": true, "yml": true, "toml": true, "ini": true, "cfg": true, "conf": true, "log": true,
	"html": true, "htm": true, "css": true, "js": true, "ts": true, "jsx": true, "tsx": true, "go": true, "py": true, "rb": true, "rs": true,
	"c": true, "h": true, "cpp": true, "hpp": true, "java": true, "php": true, "sh": true, "bash": true, "zsh": true,
	"png": true, "jpg": true, "jpeg": true, "gif": true, "svg": true, "webp": true, "bmp": true, "ico": true,
	"pdf": true, "doc": true, "docx": true, "xls": true, "xlsx": true, "ppt": true, "pptx": true, "odt": true, "ods": true, "odp": true, "csv": true,
	"zip": true, "tar": true, "gz": true, "bz2": true, "xz": true, "7z": true, "rar": true, "iso": true, "deb": true, "rpm": true, "apk": true, "dmg": true, "exe": true, "msi": true,
	"mp3": true, "wav": true, "ogg": true, "flac": true, "mp4": true, "mkv": true, "avi": true, "mov": true, "webm": true,
}

// siteDomainIn returns the first website address in the text: its host (the
// domain "kernel.org", or an IP or host with a port "127.0.0.1:8001") and
// the address as written ("https://kernel.org/x"). A word before a file
// ending ("notes.md") is a file name, not a site.
func siteDomainIn(text string) (domain, url string, ok bool) {
	// An address whose host is an IP address or that carries a port comes
	// first: the domain pattern would read "example.com:8080/x" as the bare
	// "example.com" and loses the port, and reads no IP host at all.
	for _, re := range []*regexp.Regexp{reSiteIP, reSiteHostPort} {
		for _, loc := range re.FindAllStringIndex(text, -1) {
			raw := text[loc[0]:loc[1]]
			host := siteAddressHost(raw)
			if host == "" {
				continue
			}
			if re == reSiteIP {
				h := host
				if i := strings.IndexByte(h, ':'); i >= 0 {
					h = h[:i]
				}
				if !isIPv4Host(h) {
					continue // not an IP address (a version number: 1.2.3.4.5 read as 1.2.3.4)
				}
			}
			return host, raw, true
		}
	}
	for _, loc := range reSiteDomain.FindAllStringIndex(text, -1) {
		raw := text[loc[0]:loc[1]]
		host := siteAddressHost(raw)
		labels := strings.Split(host, ".")
		if len(labels) < 2 {
			continue
		}
		tld := labels[len(labels)-1]
		if len(tld) < 2 || domainFileExt[tld] {
			continue
		}
		return host, raw, true
	}
	return "", "", false
}

// pageElementResolution reads a request in the context of the page the open
// browser shows: the elements a page can have are known (a link, a button, a
// text block, a field, an image). A request that names one of them ("click on
// the button amd64", "press the orange button amd64", "type in the field")
// targets that element of the page — the page's own element, found where it
// is on the page and clicked there. A request that names the site's own
// content ("download latest stable kernel" while kernel.org is open) is
// about a link on that page, not about the word elsewhere in the world.
//
// A page has its own "Download" button and its own "Downloads" link, beside
// the browser's own downloads button: what the request says is clicked on the
// page is the page's element ("click on the downloads button", "open the
// download page") — the word "download" names the element, not the browser's
// download panel.
func pageElementResolution(g *Graph, text, site string, tokens []string) *Resolution {
	if len(tokens) == 0 {
		return nil
	}
	// A request about a tab of the browser's strip ("right click on the tab
	// with wikipedia", "close the tab with kernel") names the strip, not an
	// element inside the page, even when the page has a link with that word.
	if containsAnyToken(tokens, "tab", "tabs") {
		return nil
	}
	hasClick := containsAnyToken(tokens, "click", "press", "select", "follow", "tap", "hit", "push", "choose")
	hasDownload := containsAnyToken(tokens, "download", "downloading", "fetch")
	hasOpen := containsAnyToken(tokens, "open", "visit", "browse")
	pageKind := containsAnyToken(tokens, "page", "pages", "webpage", "webpages")
	// The kind of element the request names.
	elemID := ""
	kindWords := map[string]bool{}
	pick := func(id string, words ...string) {
		if elemID != "" {
			return
		}
		for _, w := range words {
			if containsAnyToken(tokens, w) {
				elemID = id
				for _, ww := range words {
					kindWords[ww] = true
				}
				return
			}
		}
	}
	pick("web.page.button", "button", "buttons", "btn", "tab-button")
	pick("web.page.input", "field", "input", "textbox", "text-field", "entry", "search-box")
	pick("web.page.link", "link", "links", "hyperlink")
	pick("web.page.text-block", "text", "paragraph", "heading", "block")
	pick("web.page.image", "image", "picture", "logo", "thumbnail")
	kindNamed := elemID != ""
	// "open the download page", "the docs page": a page named by its own
	// words is one of the page's links.
	if elemID == "" && pageKind && (hasOpen || hasClick) {
		elemID = "web.page.link"
	}
	actionID := ""
	switch {
	case hasClick:
		// "click on the downloads button": the click is what is asked, and
		// "downloads" labels the page's element.
		actionID = "act.click"
	case hasDownload && elemID == "web.page.button":
		actionID = "act.click"
	case hasDownload && hasOpen && (pageKind || elemID == "web.page.link"):
		// "open the download page" opens the page's link; it does not
		// download from the site.
		actionID = "act.click"
	case hasOpen && elemID == "" && containsAnyToken(tokens, "download", "downloads"):
		// "open downloads": the page's own downloads link, not the file
		// manager's Downloads folder — a browser page is shown.
		actionID = "act.click"
	case hasDownload:
		actionID = "act.download"
	case hasOpen && (pageKind || containsAnyToken(tokens, "downloads")):
		actionID = "act.click"
	case elemID != "":
		// "the sha512 link" with the page shown: the link is clicked.
		actionID = "act.click"
	}
	if actionID == "" {
		return nil
	}
	a, ok := g.Get(actionID)
	if !ok {
		return nil
	}
	host := site
	// Without a known site the page itself is the context (a browser page is
	// on screen): the request must name a kind of page element by its own
	// words, and must not be about another program's interface ("click the
	// button in the terminal" is the terminal's button).
	// A literal the request writes out — a file / archive name
	// ("download-me.txt", "hello-2.12.tar.gz"), a name after "named"/
	// "called", quoted text — is hidden from the concept matching (its
	// words name nothing of the space: "tar" there is not the tar program),
	// but it is the text of the page's element: the selector reads it from
	// the request as written.
	litWords := pageLiteralWords(text)
	litSet := map[string]bool{}
	for _, w := range litWords {
		litSet[w] = true
	}
	if site == "" {
		vocab := vocabulary(g)
		progToks := make([]string, 0, len(tokens))
		for _, t := range tokens {
			if litSet[t] {
				continue
			}
			progToks = append(progToks, t)
		}
		for _, p := range programsInText(g, progToks, vocab) {
			if !g.IsA(p.id, "desktop.web-browser") && !notAProgramWord(progToks, p) {
				return nil
			}
		}
		if elemID == "" && !hasClick && !hasDownload {
			return nil
		}
	}
	if i := strings.IndexAny(host, "/?#"); i >= 0 {
		host = host[:i]
	}
	name := ""
	if host != "" {
		labels := strings.Split(strings.Trim(strings.ToLower(host), "."), ".")
		if len(labels) < 2 {
			return nil
		}
		name = labels[0]
	}
	named := false
	if name != "" {
		for _, tok := range tokens {
			if sameSiteName(tok, name) {
				named = true
				break
			}
		}
	}
	// The words that pick what on the page: all of them but the action's,
	// the element kind's, the site's own name, the filler words and the look
	// the request described (a colour, a size, a shape is not the label).
	lookWords := map[string]bool{}
	if vh := parseVisualHints(text); vh != nil {
		for _, c := range vh.Colors {
			if c.Word != "" {
				lookWords[strings.ToLower(c.Word)] = true
			}
			lookWords[c.Family] = true
		}
		for _, sz := range vh.Sizes {
			lookWords[sz.Size] = true
			if sz.Word != "" {
				lookWords[strings.ToLower(sz.Word)] = true
			}
		}
		for _, sh := range vh.Shapes {
			lookWords[sh.Shape] = true
			if sh.Word != "" {
				lookWords[strings.ToLower(sh.Word)] = true
			}
			// A round or X thing on the page is no rectangle-shaped button
			// (the button concept requires a rectangular shape): the
			// described look finds it as a page element.
			if sh.Shape == "circle" || sh.Shape == "x" {
				return nil
			}
		}
		if vh.Kind != "" {
			lookWords[vh.Kind] = true
		}
	}
	// "download"/"downloads" is the label of the element the request
	// clicks on the page ("the download button", "open the download page");
	// it is the action only when the request asks to download something.
	downloadLabel := hasClick || kindNamed || pageKind || hasOpen
	var selectors []string
	verbSeen := false
	for _, tok := range tokens {
		if kindWords[tok] || pageFiller[tok] || lookWords[tok] {
			continue
		}
		if tok == "neg" || tok == "minus" {
			// A hyphen in a name ("hello-2.12.tar.gz") tokenizes to "neg":
			// it is no word of the page's text.
			continue
		}
		if tok == "download" || tok == "downloads" || tok == "downloading" || tok == "fetch" {
			if !downloadLabel {
				verbSeen = true
				continue
			}
			// "downloads" is the page's own label here, not the browser's.
			selectors = append(selectors, tok)
			continue
		}
		if chromeWord(tok) {
			// A word of the browser's own interface is not the label of a
			// page element ("click the browser's menu button" is chrome).
			continue
		}
		if pageWord(tok) {
			// "page" names the kind of thing the element is ("the download
			// page"), not its label.
			continue
		}
		if actionWords_[tok] {
			// The first action word is the verb ("click ..."); an action
			// word after it names the element ("click Dismiss for 7 days":
			// "dismiss" is the word on the page's button, not the goal).
			if !verbSeen {
				verbSeen = true
				continue
			}
			if hasClick || kindNamed || pageKind {
				selectors = append(selectors, tok)
			}
			continue
		}
		if sameSiteName(tok, name) && !downloadLabel {
			continue
		}
		if strings.Contains(elemID, "text-block") && tok == "text" {
			continue
		}
		if len([]rune(tok)) < 2 && !hasDigit(tok) {
			// The possessive's "s" is no label; a digit ("7") is.
			continue
		}
		selectors = append(selectors, tok)
	}
	// A quoted phrase is the name of the thing on the page ("click 'Dismiss
	// for 7 days'"), stripped from the action's tokens before matching: its
	// words are the selector, quoted or not ("click Dismiss for 7 days").
	if q := QuotedText(text); q != "" {
		var qs []string
		for _, w := range Tokenize(strings.ToLower(q)) {
			if pageFiller[w] || w == "neg" || w == "minus" || len([]rune(w)) < 2 && !hasDigit(w) {
				continue
			}
			qs = append(qs, w)
		}
		if len(qs) > 0 {
			selectors = qs
		}
	}
	// A literal the concept matching hid (a file name masked out of the
	// request, a name after "named", quoted text read another way) is still
	// the text of the element on the page: when its words are not all in the
	// selector yet, they lead it, in the order written ("hello-2.12.tar.gz"
	// is "hello 2 12 tar gz").
	if len(litWords) > 0 && !allWordsIn(litWords, selectors) {
		var lits []string
		for _, w := range litWords {
			// An action word inside the literal is part of the text written
			// out ("click 'Dismiss for 7 days'", "download-me.txt"), not the
			// request's verb.
			if kindWords[w] || pageFiller[w] || chromeWord(w) || pageWord(w) || lookWords[w] || sameSiteName(w, name) || w == "neg" || w == "minus" {
				continue
			}
			if !containsString(lits, w) {
				lits = append(lits, w)
			}
		}
		if len(lits) > 0 {
			var rest []string
			for _, w := range selectors {
				if containsString(litWords, w) || containsString(lits, w) || actionWords_[w] {
					continue
				}
				rest = append(rest, w)
			}
			selectors = append(lits, rest...)
		}
	}
	if elemID == "" {
		switch {
		case named:
			// The page's own content is named by the site's name ("download
			// latest stable kernel" on kernel.org): a link of that page.
			elemID = "web.page.link"
		case hasDownload && containsPageAnchor(selectors):
			// "download version 6.1.197": the version written in the link's
			// text names the link on the page.
			elemID = "web.page.link"
		case hasOpen && containsAnyToken(tokens, "download", "downloads"):
			elemID = "web.page.link"
		case hasClick && len(selectors) > 0 && !allChromeWords(selectors):
			if QuotedText(text) != "" || containsPageAnchor(selectors) {
				// "click 'Dismiss for 7 days'", "click Dismiss for 7 days":
				// an element of the page whose text names it — a button, a
				// link, a row of text (the banner). The digit is the reliable
				// anchor its words are matched around.
				elemID = "web.page.element"
			} else {
				// "click About": the page's link that names the words.
				elemID = "web.page.link"
			}
		default:
			return nil
		}
	}
	if len(selectors) == 0 && (site == "" || !kindNamed) {
		return nil
	}
	c, ok := g.Get(elemID)
	if !ok {
		return nil
	}
	where := "the page shown in the browser"
	if site != "" {
		where = "the " + site + " page shown in the browser"
	}
	res := &Resolution{ConceptID: c.ID, ConceptName: c.Name, ActionID: a.ID, ActionName: a.Name, Confidence: 0.85,
		Tokens: tokens, ActOn: c.ID,
		Params: map[string]any{"site": site, "select": strings.Join(selectors, " "), "query": strings.Join(selectors, " ")},
		Reason: fmt.Sprintf("on %s: the %s is an element of that page", where, c.Name)}
	if elemID == "web.page.link" {
		res.Reason = fmt.Sprintf("on %s: the request names the site's own content, so it is a link on that page", where)
	}
	return res
}

// containsPageAnchor reports whether selector words name a specific item of
// the page by a reliable anchor: a version number, a digit ("6.1.197",
// "sha512"), which the letter reader reads where it may misread letters.
func containsPageAnchor(sel []string) bool {
	for _, w := range sel {
		if hasDigit(w) {
			return true
		}
	}
	return false
}

func hasDigit(s string) bool {
	for _, r := range s {
		if r >= '0' && r <= '9' {
			return true
		}
	}
	return false
}

// allChromeWords reports whether every word names the browser's own interface
// ("address", "toolbar", "menu"): such words are never a page element's label.
func allChromeWords(words []string) bool {
	if len(words) == 0 {
		return true
	}
	for _, w := range words {
		if !chromeWord(w) && !pageWord(w) && !actionWords_[w] {
			return false
		}
	}
	return true
}

// A literal name written out in a request about a page element: quoted or
// backticked text, a name after "named"/"called", and a file-like name
// ("download-me.txt", "hello-2.12.tar.gz").
var (
	reLitQuoted  = regexp.MustCompile("[\"`]([^\"`]{1,80})[\"`]")
	reLitSQuoted = regexp.MustCompile("(?:^|\\s)'([^']{1,80})'(?:\\s|$|[.,;:])")
	reLitNamed   = regexp.MustCompile("(?i)\\b(?:named|called)\\s+[\"'`]?([^\\s,;]+)[\"'`]?")
	reLitFile    = regexp.MustCompile(`[A-Za-z0-9][A-Za-z0-9_-]*(?:\.[A-Za-z0-9]{1,8})+`)
)

// pageLiteralWords returns the words of the literal names a request about a
// page's element writes out, as the page would read them (lower case, split
// on punctuation: "hello-2.12.tar.gz" is "hello 2 12 tar gz").
func pageLiteralWords(text string) []string {
	var lits []string
	for _, m := range reLitQuoted.FindAllStringSubmatch(text, -1) {
		lits = append(lits, m[1])
	}
	for _, m := range reLitSQuoted.FindAllStringSubmatch(text, -1) {
		lits = append(lits, m[1])
	}
	for _, m := range reLitNamed.FindAllStringSubmatch(text, -1) {
		lits = append(lits, m[1])
	}
	for _, m := range reLitFile.FindAllString(text, -1) {
		if _, _, ok := siteDomainIn(m); ok {
			continue // a website address is the site, not the text of an element
		}
		// A dotted number ("6.1.197") is a version in the page's words, not a
		// literal name: the request's own words order it (the selector keeps
		// "version 6 1 197").
		if !strings.ContainsAny(strings.ToLower(m), "abcdefghijklmnopqrstuvwxyz") {
			continue
		}
		lits = append(lits, m)
	}
	var out []string
	seen := map[string]bool{}
	for _, l := range lits {
		low := strings.ToLower(l)
		for _, w := range strings.FieldsFunc(low, func(r rune) bool {
			return !(r >= 'a' && r <= 'z' || r >= '0' && r <= '9')
		}) {
			if w == "" || seen[w] {
				continue
			}
			seen[w] = true
			out = append(out, w)
		}
	}
	return out
}

// allWordsIn reports whether every word of words is in list.
func allWordsIn(words, list []string) bool {
	for _, w := range words {
		if !containsString(list, w) {
			return false
		}
	}
	return true
}

// pageFiller are the words of a request about a page's element that do not
// name it ("on", "the", "please").
var pageFiller = map[string]bool{"on": true, "in": true, "at": true, "the": true, "a": true, "an": true, "this": true, "that": true,
	"of": true, "to": true, "please": true, "named": true, "called": true, "with": true, "its": true, "it": true,
	"one": true, "ones": true, "no": true, "nope": true, "not": true, "mean": true, "meant": true, "said": true}

// scrollSpeed reads how fast the request asks to scroll: "very slowly" and
// "slowly" are small steps (a smooth, slow scroll), "fast"/"quickly" big
// ones. "" when the request names no speed.
func scrollSpeed(tokens []string) string {
	verySlow, slow, fast := false, false, false
	for i, w := range tokens {
		switch w {
		case "slowly", "slow", "gently", "slowly-way":
			slow = true
		case "very", "really", "extremely", "super":
			if i+1 < len(tokens) {
				switch tokens[i+1] {
				case "slowly", "slow", "gentle", "gently":
					verySlow = true
				}
			}
		case "fast", "quickly", "quick", "rapidly", "fastly":
			fast = true
		}
	}
	switch {
	case verySlow:
		return "very slowly"
	case slow:
		return "slowly"
	case fast:
		return "fast"
	}
	return ""
}

// sameSiteName reports whether a word is the host's name allowing for the
// letter reader's classic misreads: "rn" read as "m" and a bare bar (l/I)
// read as the other ("kernel" ~ "kemeI").
func sameSiteName(word, name string) bool {
	if word == "" || name == "" {
		return false
	}
	norm := func(s string) string {
		s = strings.ToLower(s)
		s = strings.ReplaceAll(s, "rn", "m")
		s = strings.NewReplacer("l", "i", "1", "i").Replace(s)
		return s
	}
	w, n := norm(word), norm(name)
	if len(w) < 3 || len(n) < 3 {
		return false
	}
	return w == n || strings.HasPrefix(w, n) || strings.HasPrefix(n, w)
}

// siteResolution maps a request that names a website address to the site:
// the domain is the object (web.site) and the action is what the request asks
// of it — open it in the browser ("go to", "visit", "open", "browse to"), or
// download from it. When a browser is open now the request is bound to that
// browser (the current context): the site is opened in the browser that is
// already there instead of starting another one.
func siteResolution(g *Graph, text, domain, url string, tokens []string, rc ResolveContext) *Resolution {
	c, ok := g.Get("web.site")
	if !ok {
		return nil
	}
	// The clause that names the address decides what is asked of the site:
	// "go to kernel.org and download ..." opens the site; "download from
	// kernel.org" downloads from it. The address itself is no request: the
	// word "download" inside it (download.freebsd.org) does not ask for a
	// download — only the words around the address do.
	wordPart := text
	for _, c := range Clauses(text) {
		if d, raw, ok := siteDomainIn(c); ok && d == domain {
			wordPart = strings.Replace(c, raw, " ", 1)
			break
		}
	}
	actionID, actionName, conf := "act.open", "open", 0.9
	reason := fmt.Sprintf("website address %q", domain)
	if a, ok := g.Get("act.download"); ok && containsAnyToken(Tokenize(wordPart), "download", "downloading", "fetch") {
		actionID, actionName, conf = a.ID, a.Name, 0.85
		reason += "; the site is where the download comes from"
	}
	params := map[string]any{"domain": domain, "url": url}
	if rc.OnScreen != nil && rc.OnScreen("desktop.web-browser") {
		params["context"] = "desktop.web-browser"
		reason += "; in the browser open now (current context)"
	}
	return &Resolution{ConceptID: c.ID, ConceptName: c.Name, ActionID: actionID, ActionName: actionName, Confidence: conf,
		Tokens: tokens, Reason: reason, Params: params, ActOn: c.ID}
}

// ---- Window placement requests ------------------------------------------------
//
// The word-level alias match reads a single verb and a single object; where
// two windows are placed relative to each other ("tile windows side by
// side", "move terminal to the left half and calculator to the right half",
// "put the calculator next to the terminal", "cover half of the calculator",
// "put its window over the calculator") or one axis of a window is maximized
// ("maximize vertically"), the request is read here into the action and the
// roles the engine needs.

var (
	reCoverVerb = regexp.MustCompile(`(?i)\bcover\b`)
	rePutOver   = regexp.MustCompile(`(?i)\b(?:put|place|move|set)\b.*\b(?:over|above|on top of)\b`)
	reTileVerb  = regexp.MustCompile(`(?i)\b(?:tile|tiling|snap|split screen|split the screen|side[- ]by[- ]side)\b`)
	// "takes exactly half of the screen", "half the screen", "fills half of it"
	reHalfScreen = regexp.MustCompile(`(?i)\bhalf\b(?:\s+of)?(?:\s+(?:the|this|my))?\s+(?:screen|display|desktop)\b`)
	reNextTo     = regexp.MustCompile(`(?i)\b(?:next to|beside|alongside)\b`)
)

// textProgram is a program named in a request and where its name sits in
// the request's words.
type textProgram struct {
	id      string
	at, end int
}

// notAProgramWord reports whether a program "named" in a request is really a
// common word whose alias is a single short token ("so" is also the shared
// object of code.library, "box" a container).
func notAProgramWord(tokens []string, p textProgram) bool {
	if p.end-p.at != 1 || p.at < 0 || p.at >= len(tokens) {
		return false
	}
	switch tokens[p.at] {
	case "so", "it", "in", "on", "to", "a", "an", "the", "is", "be", "as", "or", "and", "do",
		"go", "no", "up", "my", "we", "he", "she", "they", "you", "i", "one", "new", "all", "any",
		"box", "app", "run", "set", "use", "get", "add", "top", "bar", "map", "key", "pad", "tab",
		"log", "cpu", "ram", "gpu", "io", "os", "vm", "db", "ui", "id", "ip", "us", "ok", "if",
		"of", "for", "with", "not", "there", "here", "that", "this", "these", "those":
		return true
	}
	return false
}

// programsInText returns the programs the request names (its words matched
// against each program's names and aliases), in the order written.
func programsInText(g *Graph, tokens []string, vocab map[string]bool) []textProgram {
	type hit struct {
		id      string
		at, end int
	}
	var hits []hit
	for _, c := range g.Concepts() {
		if !g.IsA(c.ID, "program") {
			continue
		}
		bestAt, bestEnd := -1, -1
		for _, alias := range append([]string{c.Name}, c.Aliases...) {
			phrase := lemmatizeAll(Tokenize(alias), vocab)
			if len(phrase) == 0 || len(phrase) == 1 && !containsPhraseWords(tokens, phrase) {
				continue
			}
			if at, ok := containsPhrase(tokens, phrase); ok {
				if bestAt < 0 || at < bestAt || (at == bestAt && len(phrase) > bestEnd-bestAt) {
					bestAt, bestEnd = at, at+len(phrase)
				}
			}
		}
		if bestAt >= 0 {
			hits = append(hits, hit{id: c.ID, at: bestAt, end: bestEnd})
		}
	}
	// The same words may name programs under several ids: the longer phrase
	// wins ("file manager" is the generic file manager, never GNOME Files via
	// its one-word alias "files"→"file"), and of two names of the same length
	// at the same place the more specific one (the one that is a kind of the
	// other: app.calculator over desktop.calculator) is the program the
	// request names.
	var dedup []hit
	for _, h := range hits {
		drop := false
		for _, o := range hits {
			if o.id == h.id {
				continue
			}
			if o.at <= h.at && o.end >= h.end && (o.end-o.at) > (h.end-h.at) {
				drop = true // h is only part of the longer name of o
				break
			}
			if o.at == h.at && o.end == h.end && g.IsA(o.id, h.id) {
				drop = true // o is a kind of h: the more specific one is named
				break
			}
		}
		if !drop {
			dedup = append(dedup, h)
		}
	}
	sort.SliceStable(dedup, func(i, j int) bool { return dedup[i].at < dedup[j].at })
	out := make([]textProgram, 0, len(dedup))
	for _, h := range dedup {
		out = append(out, textProgram{id: h.id, at: h.at, end: h.end})
	}
	return out
}

func containsPhraseWords(tokens, phrase []string) bool {
	_, ok := containsPhrase(tokens, phrase)
	return ok
}

// tokenIndex returns the first index of a word in the tokens, -1 when absent.
func tokenIndex(tokens []string, w string) int {
	for i, t := range tokens {
		if t == w {
			return i
		}
	}
	return -1
}

// geometryAction reads the window-placement parts of a request that the
// plain word match cannot express. It returns nil when the request is not
// one of them.
func geometryAction(g *Graph, res *Resolution, text string) *Resolution {
	if res == nil {
		return nil
	}
	low := strings.ToLower(text)
	tokens := Tokenize(text)
	vocab := vocabulary(g)
	for i, w := range tokens {
		tokens[i] = lemmatize(w, vocab)
	}
	progs := programsInText(g, tokens, vocab)
	mentionsWindow := containsAnyToken(tokens, "window", "windows")
	// "snap it to the left": "snap" is the verb (an alias of act.tile), not
	// the snap package tool the word also names — a program whose word is
	// the placement verb itself is not what the request names as a window.
	if reTileVerb.MatchString(low) {
		kept := progs[:0]
		for _, p := range progs {
			if p.end-p.at == 1 && (tokens[p.at] == "snap" || tokens[p.at] == "snapping" || tokens[p.at] == "tile" || tokens[p.at] == "tiling") {
				continue
			}
			kept = append(kept, p)
		}
		progs = kept
	}

	// ---- Maximizing one axis ---------------------------------------------
	if res.ActionID == "act.maximize" {
		axis := ""
		for _, w := range tokens {
			switch w {
			case "vertical", "vertically":
				axis = "vertical"
			case "horizontal", "horizontally":
				axis = "horizontal"
			}
		}
		// "the vertical size of the screen" / "full height"
		if axis == "" {
			if strings.Contains(low, "vertical") || strings.Contains(low, "full height") || strings.Contains(low, "full-height") || strings.Contains(low, "screen height") {
				axis = "vertical"
			} else if strings.Contains(low, "horizontal") || strings.Contains(low, "full width") || strings.Contains(low, "full-width") || strings.Contains(low, "screen width") {
				axis = "horizontal"
			}
		}
		if axis != "" {
			if res.Params == nil {
				res.Params = map[string]any{}
			}
			res.Params["axis"] = axis
			res.Reason += "; maximized along the " + axis + " axis only (the other axis stays as it is)"
			// No window named ("maximize horizontally"): the window in front
			// of the person, not the display.
			if res.ConceptID == "display" || res.ConceptID == "desktop" || res.ActOn == "display" || res.ActOn == "desktop" {
				if c, ok := g.Get(CWindow); ok {
					res.ConceptID, res.ConceptName, res.ActOn = c.ID, c.Name, c.ID
				}
			}
			return res
		}
	}

	// ---- Covering another window -----------------------------------------
	// "cover half of the calculator", "using its window cover half of the
	// calculator", "put the terminal window over the calculator".
	if (reCoverVerb.MatchString(low) || rePutOver.MatchString(low)) && (mentionsWindow || len(progs) > 0 || containsAnyToken(tokens, "its", "it") || strings.Contains(low, "its window")) {
		// The window covered is the thing the resolver already picked as the
		// object (the last named thing); another program named is the window
		// that covers it.
		targetID := res.ConceptID
		if res.ActOn != "" && res.ActOn != CWindow && res.ActOn != "display" && res.ActOn != "desktop" {
			targetID = res.ActOn
		}
		if targetID == CWindow || targetID == "display" || targetID == "desktop" {
			// a window named generically: the target is the window named
			// after "over"/"of"; the resolver's object is what it picked.
			targetID = res.ConceptID
		}
		if res.Params == nil {
			res.Params = map[string]any{}
		}
		// The covering window: another program named in the request, or the
		// one the step before just opened ("its window").
		if len(progs) > 0 {
			for _, p := range progs {
				if p.id == targetID || g.IsA(p.id, targetID) || g.IsA(targetID, p.id) {
					continue
				}
				res.Params["with"] = p.id
				break
			}
		}
		if containsAnyToken(tokens, "its", "it") || strings.Contains(" "+low+" ", " its ") {
			res.Params["source"] = "previous"
		}
		if _, have := res.Params["fraction"]; !have {
			switch {
			case strings.Contains(low, "quarter"):
				res.Params["fraction"] = 0.25
			case strings.Contains(low, "third"):
				res.Params["fraction"] = 0.333
			case strings.Contains(low, "half"):
				res.Params["fraction"] = 0.5
			default:
				// "cover the calculator": most of it, or half if a side is named
				res.Params["fraction"] = 0.5
			}
		}
		for _, side := range []string{"left", "right", "top", "bottom"} {
			if tokenIndex(tokens, side) >= 0 {
				res.Params["side"] = side
				break
			}
		}
		if a, ok := g.Get("act.cover"); ok {
			res.ActionID, res.ActionName = a.ID, a.Name
			res.Confidence = max(res.Confidence, 0.85)
			res.Reason += "; one window is put over another and covers half of it"
			return res
		}
	}

	// ---- One window taking half of the screen -----------------------------
	// "make so the window takes exactly half of the screen", "the terminal
	// fills half the screen": the window fills the half of the screen it is
	// mostly on (left when it sits on the left, right when it sits on the
	// right) — the side is chosen from where the window is, never guessed
	// from the screen's background or snapping settings (no side word names
	// the destination: "half of the screen" is not a wallpaper setting).
	halfScreen := reHalfScreen.MatchString(low)
	if halfScreen {
		// A program named here is a desktop program, not a common English
		// word that happens to be an alias ("so" is code.library's shared
		// object).
		kept := progs[:0]
		for _, p := range progs {
			if !notAProgramWord(tokens, p) {
				kept = append(kept, p)
			}
		}
		progs = kept
	}
	if halfScreen && (mentionsWindow || len(progs) > 0) && !reTileVerb.MatchString(low) {
		side := "auto"
		switch {
		case strings.Contains(low, "left half") || containsAnyToken(tokens, "left", "leftmost"):
			side = "left"
		case strings.Contains(low, "right half") || containsAnyToken(tokens, "right", "rightmost"):
			side = "right"
		case containsAnyToken(tokens, "top"):
			side = "top"
		case containsAnyToken(tokens, "bottom"):
			side = "bottom"
		}
		if res.Params == nil {
			res.Params = map[string]any{}
		}
		res.Params["side"] = side
		if len(progs) == 1 {
			if c, ok := g.Get(progs[0].id); ok {
				res.ConceptID, res.ConceptName = c.ID, c.Name
			}
			res.ActOn = progs[0].id
		} else if c, ok := g.Get(CWindow); ok {
			res.ConceptID, res.ConceptName, res.ActOn = c.ID, c.Name, c.ID
		}
		res.ActionID, res.ActionName = "act.tile", "tile"
		res.Confidence = max(res.Confidence, 0.85)
		if side == "auto" {
			res.Reason = "the window takes half of the screen, on the side it is mostly on"
		} else {
			res.Reason = "the window takes the " + side + " half of the screen"
		}
		return res
	}

	// ---- Tiling windows side by side ---------------------------------------
	// "tile windows side by side", "place the two windows side by side",
	// "move terminal to the left half and calculator to the right half",
	// "put the calculator next to the terminal".
	leftHalf := strings.Contains(low, "left half")
	rightHalf := strings.Contains(low, "right half")
	// "snap it to the left": "it" is the window in front (the window manager
	// knows it), so a placement verb with "it" is a window placement too.
	// "it"/"its" are dropped as stop words from the tokens: the request's
	// own words are what says the window is the one in front.
	words := " " + strings.Join(strings.Fields(low), " ") + " "
	mentionsIt := strings.Contains(words, " it ") || strings.Contains(words, " its ")
	sideBySide := (reTileVerb.MatchString(low) && (mentionsWindow || len(progs) > 0 || mentionsIt || containsAnyToken(tokens, "side", "split", "screen", "tile", "tiling"))) ||
		(reNextTo.MatchString(low) && (len(progs) > 0 || mentionsWindow)) ||
		((leftHalf || rightHalf) && (len(progs) > 0 || mentionsWindow || mentionsIt))
	if sideBySide {
		if res.Params == nil {
			res.Params = map[string]any{}
		}
		for _, k := range []string{"corner", "toX", "toY", "dx", "dy", "fx", "fy", "toFx", "toFy", "width", "height", "direction", "part"} {
			delete(res.Params, k)
		}
		// Two named programs: one takes the left half, the other the right.
		if len(progs) >= 2 {
			leftID, rightID := progs[0].id, progs[1].id
			leftAt, rightAt := -1, -1
			for i, t := range tokens {
				if (t == "left" || t == "leftmost") && leftAt < 0 {
					leftAt = i
				}
				if (t == "right" || t == "rightmost") && rightAt < 0 {
					rightAt = i
				}
			}
			if leftAt >= 0 && rightAt >= 0 {
				// The program nearest the side word takes that side.
				a, b := progs[0], progs[1]
				da := abs64(a.at-leftAt) + abs64(a.end-leftAt)
				db := abs64(b.at-leftAt) + abs64(b.end-leftAt)
				if db < da {
					leftID, rightID = b.id, a.id
				}
			} else if reNextTo.MatchString(low) {
				// "put the calculator next to the terminal": the first-named
				// window is put beside the second (the anchor stays on the left).
				res.Params["next-to"] = progs[1].id
				if c, ok := g.Get(progs[0].id); ok {
					res.ConceptID, res.ConceptName = c.ID, c.Name
				}
				res.ActOn = progs[0].id
				res.ActionID, res.ActionName = "act.tile", "tile"
				res.Confidence = max(res.Confidence, 0.85)
				res.Reason += "; the window is placed beside the other, each taking half the screen"
				return res
			}
			res.Params["left"] = leftID
			res.Params["right"] = rightID
			if c, ok := g.Get(CWindow); ok {
				res.ConceptID, res.ConceptName, res.ActOn = c.ID, c.Name, c.ID
			}
			res.ActionID, res.ActionName = "act.tile", "tile"
			res.Confidence = max(res.Confidence, 0.85)
			res.Reason += "; the two windows take the left and right halves of the screen"
			return res
		}
		// One named program: it takes the half named (left by default). With
		// no program named but a side named ("snap it to the left", "snap
		// the window to the right half"), the window in front takes that
		// half; with no side named either, the windows on screen are tiled
		// side by side.
		side := ""
		switch {
		case tokenIndex(tokens, "right") >= 0 || tokenIndex(tokens, "rightmost") >= 0 || rightHalf && !leftHalf:
			side = "right"
		case tokenIndex(tokens, "top") >= 0:
			side = "top"
		case tokenIndex(tokens, "bottom") >= 0:
			side = "bottom"
		case leftHalf || tokenIndex(tokens, "left") >= 0 || tokenIndex(tokens, "leftmost") >= 0:
			side = "left"
		}
		if len(progs) == 1 {
			if side == "" {
				side = "left"
			}
			res.Params["side"] = side
			if c, ok := g.Get(progs[0].id); ok {
				res.ConceptID, res.ConceptName = c.ID, c.Name
			}
			res.ActOn = progs[0].id
		} else if c, ok := g.Get(CWindow); ok {
			res.ConceptID, res.ConceptName, res.ActOn = c.ID, c.Name, c.ID
			if side != "" {
				res.Params["side"] = side
				res.Params["window"] = "active"
			} else {
				delete(res.Params, "side")
			}
		}
		res.ActionID, res.ActionName = "act.tile", "tile"
		res.Confidence = max(res.Confidence, 0.85)
		res.Reason += "; windows are placed side by side, each taking half the screen"
		return res
	}
	return nil
}

// activeWindowAction routes "maximize the active window", "close the current
// window", "minimize the focused window" to the window on screen
// (desktop.window): the qualifier names the window in use, which the window
// manager knows — not the input-focus state (ui.focus, whose alias is also
// "active window") and not the desktop's background settings, which share the
// word "background" with "in the background".
func activeWindowAction(g *Graph, res *Resolution, text string) *Resolution {
	if res == nil || res.Question != nil || res.ActionID == "" {
		return nil
	}
	low := " " + strings.ToLower(strings.Join(strings.Fields(text), " ")) + " "
	qualified := false
	for _, phrase := range []string{"active window", "current window", "focused window", "foreground window", "front window", "window in focus", "window in use", "the window in front"} {
		if strings.Contains(low, phrase) {
			qualified = true
			break
		}
	}
	if !qualified {
		return nil
	}
	switch res.ActionID {
	case "act.maximize", "act.restore", "act.minimize", "act.close", "act.move", "act.resize", "act.tile",
		"act.cover", "act.drag", "act.shade", "act.switch-window", "act.focus":
	default:
		return nil
	}
	w, ok := g.Get(CWindow)
	if !ok {
		return nil
	}
	res.ConceptID, res.ConceptName = w.ID, w.Name
	res.ActOn = CWindow
	if res.Params == nil {
		res.Params = map[string]any{}
	}
	res.Params["window"] = "active"
	res.Reason = fmt.Sprintf("the window on screen (active window) is what the %s acts on", res.ActionName)
	return res
}

// ---- Fuzzy concept words -----------------------------------------------------

var fuzzyWordRe = regexp.MustCompile(`[A-Za-z]{4,}`)

// fuzzyStopWords are common English words that are never corrected to a
// concept ("with" is not "width", "that" is not "chat").
var fuzzyStopWords = map[string]bool{
	"please": true, "could": true, "would": true, "should": true, "about": true,
	"there": true, "where": true, "which": true, "what": true, "when": true,
	"with": true, "into": true, "onto": true, "over": true, "under": true,
	"inside": true, "within": true, "after": true, "before": true, "again": true,
	"still": true, "using": true, "named": true, "called": true, "have": true,
	"does": true, "then": true, "just": true, "only": true, "some": true,
	"more": true, "most": true, "very": true, "this": true, "that": true,
	"these": true, "those": true, "from": true, "your": true, "mine": true,
	"want": true, "need": true, "like": true, "here": true,
	"everything": true, "something": true, "anything": true, "nothing": true,
	"everyone": true, "somewhere": true, "anywhere": true,
	// Prepositions, conjunctions and quantifiers: never fuzzy-expanded to a
	// concept alias ("except" must not become "exception" — "close all tabs
	// except the active one" — and "between" must not become "betweenness").
	"except": true, "excepting": true, "excluding": true, "including": true,
	"besides": true, "instead": true, "apart": true, "between": true,
	"against": true, "across": true, "along": true, "around": true,
	"behind": true, "below": true, "beneath": true, "beside": true, "beyond": true,
	"toward": true, "towards": true, "during": true, "until": true, "unless": true,
	"while": true, "whether": true, "though": true, "although": true,
	"because": true, "since": true, "through": true, "among": true, "despite": true,
	"every": true, "each": true, "other": true, "another": true, "either": true,
	"neither": true, "both": true, "same": true, "such": true, "also": true,
	"already": true, "even": true, "too": true, "enough": true, "almost": true,
	"nearly": true, "once": true, "twice": true, "never": true, "always": true,
	"often": true, "sometimes": true, "usually": true, "really": true, "quite": true,
	// Pronouns: never fuzzy-expanded ("them" must not become "theme").
	"them": true, "they": true, "their": true, "theirs": true, "itself": true,
	"him": true, "her": true, "his": true, "hers": true, "its": true, "us": true,
	"we": true, "you": true, "me": true, "my": true, "our": true, "ours": true,
	"yours": true, "myself": true, "yourself": true, "themselves": true,
	"ourselves": true, "himself": true, "herself": true,
}

// wordEditDistance is the Levenshtein distance between two short words.
func wordEditDistance(a, b string) int {
	la, lb := len(a), len(b)
	if la == 0 {
		return lb
	}
	if lb == 0 {
		return la
	}
	prev := make([]int, lb+1)
	cur := make([]int, lb+1)
	for j := 0; j <= lb; j++ {
		prev[j] = j
	}
	for i := 1; i <= la; i++ {
		cur[0] = i
		for j := 1; j <= lb; j++ {
			cost := 1
			if a[i-1] == b[j-1] {
				cost = 0
			}
			m := prev[j] + 1
			if v := cur[j-1] + 1; v < m {
				m = v
			}
			if v := prev[j-1] + cost; v < m {
				m = v
			}
			cur[j] = m
		}
		prev, cur = cur, prev
	}
	return prev[lb]
}

// fuzzyWordScore grades how close a word is to a known concept word: a prefix
// of it ("worksp" → workspace, "term" → terminal) or a small edit distance
// ("backgrnd" → background). 0 when it is not close enough.
func fuzzyWordScore(t, a string) float64 {
	if t == a {
		return 1
	}
	if len(t) >= 4 && len(a) > len(t) && strings.HasPrefix(a, t) && len(a)-len(t) <= 4 {
		return 0.85 + 0.14*float64(len(t))/float64(len(a))
	}
	if len(a) >= 4 && len(t) > len(a) && strings.HasPrefix(t, a) && len(t)-len(a) <= 2 {
		return 0.70 + 0.20*float64(len(a))/float64(len(t))
	}
	maxl := len(t)
	if len(a) > maxl {
		maxl = len(a)
	}
	// Two edits on a long word ("backgrnd" → background): a single edit is
	// too often a different word of its own ("finals" is not "final").
	d := wordEditDistance(t, a)
	if maxl >= 8 && d >= 2 && d <= 2 {
		if s := 1 - float64(d)/float64(maxl); s >= 0.72 {
			return s
		}
	}
	return 0
}

// fuzzyExpandRequest replaces a word that names no concept of the space by
// the concept word it is a near miss of: prefix or small edit distance,
// unique enough that the reading is not a guess between two concepts.
// Paths, file names, numbers and words that are already known are untouched.
func fuzzyExpandRequest(g *Graph, text string) string {
	if g == nil || text == "" {
		return text
	}
	// What counts as a known word: the single-word aliases and names of the
	// concepts (a word that is only part of a longer phrase — "term" in
	// "search term" — does not make "term" untouchable: it is abbreviated
	// "terminal").
	known := map[string]bool{"open": true}
	for _, c := range g.Concepts() {
		for _, al := range append([]string{c.Name}, c.Aliases...) {
			ws := Tokenize(al)
			if len(ws) == 1 {
				known[ws[0]] = true
			}
		}
	}
	for w := range actionWords_ {
		known[w] = true
	}
	for _, m := range reNamedPhrase.FindAllStringIndex(text, -1) {
		for _, w := range Tokenize(text[m[0]:m[1]]) {
			known[w] = true
		}
	}
	for _, p := range pathsIn(text) {
		for _, w := range Tokenize(p) {
			known[w] = true
		}
	}
	var aliasWords []string
	seen := map[string]bool{}
	for _, c := range g.Concepts() {
		if c.Kind == KindAction {
			continue
		}
		for _, al := range append([]string{c.Name}, c.Aliases...) {
			for _, w := range Tokenize(al) {
				if len(w) >= 4 && !seen[w] {
					seen[w] = true
					aliasWords = append(aliasWords, w)
				}
			}
		}
	}
	changed := false
	out := fuzzyWordRe.ReplaceAllStringFunc(text, func(word string) string {
		low := strings.ToLower(word)
		if known[low] || fuzzyStopWords[low] || shellVerbPrograms[low] || clauseFillers[low] {
			return word
		}
		// "term" means the terminal when it is the thing opened ("open term").
		if low == "term" && reOpenTerm.MatchString(text) {
			changed = true
			if word[0] >= 'A' && word[0] <= 'Z' {
				return "Terminal"
			}
			return "terminal"
		}
		best, bestScore, second := "", 0.0, 0.0
		for _, a := range aliasWords {
			sc := fuzzyWordScore(low, a)
			if sc == 0 {
				continue
			}
			if best != "" && sameFuzzyFamily(low, best, a) {
				if sc > bestScore {
					best, bestScore = a, sc
				}
				continue
			}
			if sc > bestScore {
				second = bestScore
				best, bestScore = a, sc
			} else if sc > second {
				second = sc
			}
		}
		if best == "" || bestScore < 0.72 || second >= bestScore-0.04 {
			return word
		}
		changed = true
		if word[0] >= 'A' && word[0] <= 'Z' {
			return strings.ToUpper(best[:1]) + best[1:]
		}
		return best
	})
	if !changed {
		return text
	}
	return out
}

// reOpenTerm matches a request that opens/acts on a program called "term"
// (the abbreviation of terminal).
var reOpenTerm = regexp.MustCompile(`(?i)^\s*(?:please\s+)?(?:open|launch|start|close|minimize|restore|focus|maximize|switch\s+to)\s+(?:the\s+)?term\b`)

// sameFuzzyFamily reports whether two alias words are the same word family
// for a token ("workspace" and "workspaces" for "worksp"): only the closest
// of them competes.
func sameFuzzyFamily(tok, a, b string) bool {
	if strings.HasPrefix(a, tok) && strings.HasPrefix(b, tok) {
		return true
	}
	if strings.HasPrefix(tok, a) && strings.HasPrefix(tok, b) {
		return true
	}
	return false
}
