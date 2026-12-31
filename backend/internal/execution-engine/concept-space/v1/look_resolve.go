package conceptspace

import (
	"fmt"
	"strings"
)

// A request that describes what a thing looks like — "click the little blue
// rectangle", "press the orange button", "open the green round button",
// "click the small yellow icon", "the red X", "show me where you see the
// yellow circle" — is about the thing described: the colour family, shape and
// size become the params of a custom look prober built on the fly for that
// request, and the scope follows the context: the web page content when a
// browser page is shown, the window when the request names a window, else the
// whole screen.

// lookResolution maps a described-look request to the thing it describes. It
// returns nil when the request does not describe a look or is not about the
// described thing (a colour that is only a property value, "change the
// background to blue", or a request that names a concrete program).
func lookResolution(g *Graph, text string, tokens []string, rc ResolveContext) *Resolution {
	if g == nil || len(tokens) == 0 {
		return nil
	}
	hints := parseVisualHints(text)
	if hints == nil || len(hints.Colors) == 0 {
		return nil
	}
	low := strings.ToLower(strings.TrimSpace(text))
	actClick := containsAnyToken(tokens, "click", "press", "tap", "hit", "push", "choose", "select", "pick", "right-click", "double-click")
	actOpen := containsAnyToken(tokens, "open", "launch", "start")
	q := showQuestion(low, "")
	// "show me the yellow circle": a request to show a described thing is a
	// show question even without "where you see".
	if q == nil && !actClick && !actOpen && reShowPrefix.MatchString(low) {
		q = &Question{Kind: "show", Query: lookQuery(hints), Text: low}
	}
	if !actClick && !actOpen && q == nil {
		return nil
	}
	// The description has to be the object of the request: a concrete thing
	// the request names beside it ("the orange calculator") is resolved as
	// that thing, not as a colour.
	if lookNamesConcreteThing(g, low, tokens, hints) {
		return nil
	}
	scopeKind, winName := lookScopeOf(g, low, tokens, hints, rc)
	conceptID := lookConceptFor(g, scopeKind, hints)
	if conceptID == "" {
		return nil
	}
	c, ok := g.Get(conceptID)
	if !ok {
		return nil
	}
	params := map[string]any{"look": true, "scope": scopeKind}
	if len(hints.Colors) > 0 {
		params["color"] = hints.Colors[0].Family
	}
	if hints.Kind != "" {
		params["kind"] = hints.Kind
	}
	if len(hints.Shapes) > 0 {
		params["shape"] = hints.Shapes[0].Shape
	}
	if len(hints.Sizes) > 0 {
		params["size"] = hints.Sizes[0].Size
	}
	if winName != "" {
		params["window"] = winName
	}
	reason := fmt.Sprintf("a described look (%s): %s", describeLook(hints), lookScopeReason(scopeKind, winName))
	if q != nil {
		q.About = c.ID
		q.Query = lookQuery(hints)
		return &Resolution{ConceptID: c.ID, ConceptName: c.Name, ActionID: "act.ask", ActionName: "ask", Confidence: 0.85,
			Tokens: tokens, ActOn: c.ID, Params: params, Question: q, Reason: reason}
	}
	actionID, actionName := "act.click", "click"
	if actOpen && !actClick {
		actionID, actionName = "act.open", "open"
	}
	// The words that pick which thing of that look ("amd64" in "press the
	// orange button amd64").
	lookWords := lookWordSet(hints)
	var selectors []string
	for _, tok := range tokens {
		if actionWords_[tok] || lookWords[tok] || pageFiller[tok] || tok == winName {
			continue
		}
		if tok == "on" || tok == "in" || tok == "at" || tok == "of" || tok == "to" || tok == "with" {
			continue
		}
		selectors = append(selectors, tok)
	}
	if sel := strings.Join(selectors, " "); sel != "" {
		params["select"] = sel
		params["query"] = sel
	}
	return &Resolution{ConceptID: c.ID, ConceptName: c.Name, ActionID: actionID, ActionName: actionName, Confidence: 0.85,
		Tokens: tokens, ActOn: c.ID, Params: params, Reason: reason}
}

// lookQuery is the thing a show question asks about, in words ("small blue
// rectangle").
func lookQuery(hints *VisualHints) string {
	if hints == nil {
		return ""
	}
	var parts []string
	for _, sz := range hints.Sizes {
		parts = append(parts, sz.Size)
	}
	for _, c := range hints.Colors {
		if c.Word != "" {
			parts = append(parts, c.Word)
		} else {
			parts = append(parts, c.Family)
		}
	}
	for _, s := range hints.Shapes {
		parts = append(parts, s.Shape)
	}
	if hints.Kind != "" {
		parts = append(parts, hints.Kind)
	}
	return strings.Join(parts, " ")
}

// lookWordSet are the words of a request that describe the look (colour,
// shape, size, kind, the container and the screen words): what is left over
// picks which thing of that look ("amd64").
func lookWordSet(h *VisualHints) map[string]bool {
	set := map[string]bool{"rectangle": true, "rect": true, "square": true, "circle": true, "round": true, "box": true, "oval": true,
		"button": true, "btn": true, "icon": true, "thing": true, "element": true, "window": true, "screen": true, "page": true,
		"little": true, "small": true, "tiny": true, "mini": true, "big": true, "large": true, "huge": true, "giant": true,
		"where": true, "see": true, "you": true, "visible": true, "shown": true, "x": true, "cross": true, "left": true, "right": true, "top": true, "bottom": true, "center": true, "middle": true, "corner": true, "side": true, "half": true}
	if h == nil {
		return set
	}
	for _, c := range h.Colors {
		if c.Family != "" {
			set[c.Family] = true
		}
		if c.Word != "" {
			for _, w := range strings.Fields(strings.ToLower(c.Word)) {
				set[w] = true
			}
		}
	}
	for _, sh := range h.Shapes {
		set[sh.Shape] = true
		if sh.Word != "" {
			set[strings.ToLower(sh.Word)] = true
		}
	}
	for _, sz := range h.Sizes {
		set[sz.Size] = true
		if sz.Word != "" {
			set[strings.ToLower(sz.Word)] = true
		}
	}
	if h.Kind != "" {
		set[h.Kind] = true
	}
	return set
}

// lookNamesConcreteThing reports whether the request names a concrete taskable
// thing of the graph beside its description ("the orange calculator", "the
// blue terminal"): such a request is about that thing, not about a look.
func lookNamesConcreteThing(g *Graph, low string, tokens []string, hints *VisualHints) bool {
	lookWords := lookWordSet(hints)
	for _, tok := range tokens {
		if lookWords[tok] || pageFiller[tok] {
			continue
		}
		if tok == "on" || tok == "in" || tok == "at" || tok == "of" || tok == "to" {
			continue
		}
		// A word that names a program is the context the look is in ("in
		// the browser window", "in the terminal"), not the thing described;
		// without a window or a place word it is the thing itself ("the
		// orange calculator").
		if programWord(g, tok) {
			if programContext(low, tok, tokens, hints) {
				continue
			}
			return true
		}
		if actionWords_[tok] {
			continue
		}
		// A word that names a taskable concept (not a generic element kind)
		// is what the request is about.
		for _, c := range g.Concepts() {
			if !c.Taskable || c.Kind == KindAction || !hintsApplyToConcept(c.ID) {
				continue
			}
			for _, alias := range c.Aliases {
				if len(Tokenize(alias)) == 1 && Tokenize(alias)[0] == tok {
					return true
				}
			}
		}
	}
	return false
}

// programContext reports whether the program word names where the look is
// looked for rather than the thing described: a window is named ("the
// terminal window", "in the window") or the word follows a place phrase
// ("in the terminal", "on the browser").
func programContext(low, tok string, tokens []string, hints *VisualHints) bool {
	if hints != nil && hints.Container == "window" {
		return true
	}
	for _, w := range tokens {
		if w == "window" || w == "windows" {
			return true
		}
	}
	for _, pre := range []string{"in the ", "in my ", "in a ", "in ", "on the ", "on my ", "on ", "inside the ", "inside ", "within the ", "within ", "of the "} {
		if strings.Contains(low, pre+tok) {
			return true
		}
	}
	return false
}

// lookScopeOf is the context a described look is looked for in: the window
// when the request names one ("in the window", "in the terminal window"), the
// web page content when a browser page is shown, else the whole screen.
func lookScopeOf(g *Graph, low string, tokens []string, hints *VisualHints, rc ResolveContext) (kind, window string) {
	namedWindow := hints.Container == "window" || containsAnyToken(tokens, "window")
	for _, tok := range tokens {
		if tok == "window" {
			continue
		}
		// A program word names the window even where it is also an action
		// word's spelling ("terminal"), when the request places the look in
		// it ("in the terminal window", "in the browser").
		if programWord(g, tok) && programContext(low, tok, tokens, hints) {
			if window == "" {
				window = tok
			}
			namedWindow = true
		}
	}
	if namedWindow {
		return "window", window
	}
	page := rc.Site != "" || (rc.OnScreen != nil && (rc.OnScreen("web.page") || rc.OnScreen("browser.viewport")))
	if page {
		return "page", ""
	}
	return "screen", ""
}

// lookScopeReason says in words where the look was looked for.
func lookScopeReason(kind, window string) string {
	switch kind {
	case "window":
		if window != "" {
			return "in the " + window + " window"
		}
		return "in the window on screen"
	case "page":
		return "on the page the browser shows"
	}
	return "on the screen"
}

// lookConceptFor is the concept a described thing stands for in its context:
// the page's own element on a web page, a clickable button (or an icon) of a
// window or the desktop.
func lookConceptFor(g *Graph, scopeKind string, hints *VisualHints) string {
	iconLike := hints != nil && hints.Kind == "icon"
	// A round or X thing is no rectangle: a button concept requires a
	// rectangular shape (a hard requirement), so a described circle or X is
	// an element of the screen / the page that acts when clicked.
	notRect := false
	if hints != nil && len(hints.Shapes) > 0 {
		switch hints.Shapes[0].Shape {
		case "circle", "x":
			notRect = true
		}
	}
	switch scopeKind {
	case "page":
		if iconLike || notRect {
			return "web.page.element"
		}
		return "web.page.button"
	case "window", "screen":
		if iconLike {
			return CIcon
		}
		if notRect {
			return "desktop.actionable"
		}
		return "desktop.button"
	}
	return ""
}

// programWord reports whether a word names a program (a word of a program
// concept's name or aliases): "terminal", "browser", "firefox".
func programWord(g *Graph, tok string) bool {
	if tok == "" || len(tok) < 3 {
		return false
	}
	for _, c := range g.Concepts() {
		if c.ID != "desktop.web-browser" && c.Kind != KindSoftware && !isProgramConcept(g, c.ID) {
			continue
		}
		for _, alias := range c.Aliases {
			if w := Tokenize(alias); len(w) == 1 && w[0] == tok {
				return true
			}
		}
	}
	return false
}
