package conceptspace

import (
	"fmt"
	"regexp"
	"strings"
)

// Follow-up requests: a message that names only an action or a wanted change
// of state ("close it", "maximize", "make it bigger", "again") has no subject
// of its own. The subject is what the previous request was about.

var pronounRe = regexp.MustCompile(`(?i)\b(it|them|that|this|one|him|her|same one|same)\b`)

// previousSubjectIsMenu reports whether the previous request was about a menu
// (the applications menu, the open menu surface).
func previousSubjectIsMenu(g *Graph, previous string) bool {
	clauses := Clauses(strings.TrimSpace(previous))
	if len(clauses) == 0 {
		return false
	}
	// Any clause naming a menu counts: "open applications menu->settings"
	// and "open the applications menu and click settings" navigated a menu,
	// so a follow-up naming an entry ("open system", "open multimedia",
	// "hover over system") is about that menu's entry, never "... settings".
	for i := len(clauses) - 1; i >= 0; i-- {
		res := ResolveLocal(g, clauses[i])
		if res == nil {
			continue
		}
		if menuSubject(g, res.ConceptID) {
			return true
		}
		name := strings.ToLower(strings.TrimSpace(res.ConceptName))
		if name == "menu" || name == "submenu" || strings.HasSuffix(name, " menu") {
			return true
		}
	}
	return false
}

// menuSubject reports whether a concept id is a menu (the applications menu, the
// menu surface): a follow-up that names an entry is about that menu's entry.
func menuSubject(g *Graph, id string) bool {
	if id == "" {
		return false
	}
	for _, m := range []string{CMenu, "desktop.applications-menu", "ui.menu", "ui.submenu", "desktop.context-menu"} {
		if id == m || g.IsA(id, m) {
			return true
		}
	}
	return false
}

// previousSubject resolves the thing the previous request was about: the
// last clause's concept (and where it was), or "" when that named nothing.
var reFollowupAgain = regexp.MustCompile(`^(again|repeat|do it again|once more|same thing|the same)$`)

func previousSubject(g *Graph, previous string) (concept, where string) {
	previous = strings.TrimSpace(previous)
	if previous == "" {
		return "", ""
	}
	clauses := Clauses(previous)
	res := ResolveLocal(g, clauses[len(clauses)-1])
	if res == nil || res.ConceptID == "display" || res.ConceptID == "desktop" {
		return "", ""
	}
	where, _ = res.Params["where"].(string)
	// A web search is about its topic ("what is vlc" → "VLC"): the next
	// request's "its" is that, not the browser.
	return resolutionSubject(g, res), where
}

// completeFollowup gives a subject-less request its subject from the
// previous request: a pronoun is replaced by it ("make it bigger" → "make
// terminal bigger"), a bare action gets it appended ("maximize" → "maximize
// terminal"), and "again"/"repeat" repeats the previous clause. The result
// is the request as the engine should read it; ok is false when the request
// names a subject of its own or none can be found.
func CompleteFollowup(g *Graph, request, previous string) (string, bool) {
	request = strings.TrimSpace(request)
	if request == "" {
		return request, false
	}
	// A request that names its own file or folder ("rename report.txt to
	// summary.txt", "delete notes.md", "copy notes.md to archive") is about
	// that file: its object is not a missing subject to take from the
	// previous request ("create a new folder called invoices" must not turn
	// the rename into "... to summary.txt folder").
	if requestNamesOwnFile(request) {
		return request, false
	}
	// A request about the browser's tabs ("close new tabs", "open the python
	// tab", "move the tab to the right") names its own object — the strip —
	// so the previous request's subject is never appended to it.
	if requestNamesOwnTab(request) {
		return request, false
	}
	// A hover names the thing the pointer rests on ("hover over settings",
	// "hover over system", "point at the icon"): never a missing subject to
	// fill from the previous request — "hover over system" after a settings
	// task is not "hover over system settings".
	if requestIsHover(request) {
		return request, false
	}
	subject, where := previousSubject(g, previous)
	if subject == "" {
		return request, false
	}
	// A compound that names its own subject ("search what is gimp, open its
	// official website") is self-contained: its "its" is what the same
	// message just named, not what the previous request was about.
	if clauses := Clauses(request); len(clauses) > 1 {
		if first := ResolveLocal(g, clauses[0]); first != nil && first.ConceptID != "display" && first.ConceptID != "desktop" {
			return request, false
		}
	}
	lower := strings.ToLower(request)
	// A complete request names its action and needs no subject: a key
	// ("press escape", "ctrl+c"), a pause, a scroll direction — and the
	// browser's own new window / new tab ("open a new window" after the file
	// manager was opened is still a browser window, never "... file manager":
	// its target is the display and the browser on screen is what it acts on).
	if own := ResolveLocal(g, request); own != nil && (own.ActionID == "act.key" || own.ActionID == "act.wait" || own.ActionID == "act.scroll" || strings.HasPrefix(own.ActionID, "act.scroll-") ||
		own.ActionID == "act.open-in-new-window" || own.ActionID == "act.new-tab" || own.ActionID == "act.reopen-closed-tab") {
		return request, false
	}
	// "again", "do it again", "repeat that": the previous step once more.
	clean := strings.TrimSpace(strings.NewReplacer("please", "", "now", "").Replace(lower))
	if reFollowupAgain.MatchString(clean) {
		clauses := Clauses(strings.TrimSpace(previous))
		return clauses[len(clauses)-1], true
	}
	// "click it again", "press that again": the same click once more — the
	// thing clicked is the whole previous step (the calculator's button on
	// the panel, a link, an icon), not the generic word "button" its
	// resolution happened to name.
	if regexp.MustCompile(`^(click|press|tap|push|hit|double-click|right-click)\s+(it|that|this|the same thing)\s+again$`).MatchString(clean) {
		clauses := Clauses(strings.TrimSpace(previous))
		return clauses[len(clauses)-1], true
	}
	// "go to its official website" after "search what is vlc": the
	// possessive is the subject of the previous request (VLC).
	if eff, ok := possessiveRequest(request, subject); ok {
		if res := ResolveLocal(g, eff); res != nil {
			return eff, true
		}
	}
	own := ResolveLocal(g, request)
	if own != nil && own.ConceptID != "display" && own.ConceptID != "desktop" && !followupOverridesOwn(g, request, own) {
		return request, false // it names its own subject
	}
	// The previous request was about a menu ("open the applications menu")
	// and this one names an entry that is not a concept of its own ("open
	// multimedia", "open system", "hover over system"): it is an entry of
	// the open menu. Appending the menu ("open multimedia applications
	// menu") would reopen the menu instead of acting on its entry — the
	// entry is read from the open menu by its name.
	if own != nil && (own.ConceptID == "display" || own.ConceptID == "desktop") && pronounRe.FindStringIndex(request) == nil &&
		menuEntryNameFromRequest(own) != "" && previousSubjectIsMenu(g, previous) {
		return request, false
	}
	// A click that names what to click on ("click on About", "press Submit"):
	// the words are the thing on screen (a link, a button, a line of text on
	// the page), not a missing subject — appending the previous subject would
	// turn "click on About" into "click on About website".
	if own != nil && (own.ActionID == "act.click" || own.ActionID == "act.double-click" || own.ActionID == "act.right-click") && clickNamesOwnText(request) {
		return request, false
	}
	if wholeDesktopRequest(request, own) {
		// "close all", "close everything", "minimize all": every window on
		// the desktop is meant — giving it the previous subject would scope
		// it to that one program and leave every other window open.
		return request, false
	}
	// Text written after a colon ("type: hello", "add a new line: three") is
	// literal: only the command before the colon takes the subject, never
	// the text itself ("this" in "write this text: …" is not a pronoun).
	if eff, ok := completeColonRequest(g, request, subject, where); ok {
		return eff, true
	}
	var effective string
	if loc := pronounRe.FindStringIndex(request); loc != nil {
		effective = request[:loc[0]] + subject + request[loc[1]:]
	} else {
		effective = strings.TrimSpace(request + " " + subject)
	}
	hasWhere := own != nil
	if own != nil {
		_, hasWhere = own.Params["where"].(string)
	}
	if where != "" && !hasWhere {
		effective = strings.TrimSpace(effective + " on the " + where)
	}
	if res := ResolveLocal(g, effective); res == nil {
		return request, false
	}
	return effective, true
}

// reOwnFileName matches a word that is a file name with an extension
// ("report.txt", "notes.md", "script.sh", "hello-2.12.1.tar.gz").
var reOwnFileName = regexp.MustCompile(`^[A-Za-z0-9_~-][A-Za-z0-9_.~-]*\.[A-Za-z][A-Za-z0-9]{0,5}$`)

// requestIsHover reports whether a request hovers a thing it names itself
// ("hover over settings", "point at the icon", "move the pointer onto it"):
// the thing hovered is the object of the request, not a missing subject.
// A bare "hover" (no object) still takes the previous subject; a pronoun
// ("hover over it") is completed with it as usual.
func requestIsHover(request string) bool {
	if pronounRe.MatchString(request) {
		return false
	}
	toks := Tokenize(strings.ToLower(request))
	sawVerb := false
	for _, w := range toks {
		if w == "hover" || w == "hovering" || w == "point" {
			sawVerb = true
			continue
		}
		if !sawVerb {
			continue
		}
		switch w {
		case "over", "at", "on", "onto", "upon", "to", "into", "the", "a", "an", "mouse", "pointer", "cursor", "please":
			continue
		}
		return true // a named thing follows the hover verb
	}
	return false
}

// requestNamesOwnTab reports whether a request is about the browser's tabs
// ("tab"/"tabs"): a tab request names its own object (the strip), so it is
// never completed with the previous request's subject.
func requestNamesOwnTab(request string) bool {
	return containsAnyToken(Tokenize(strings.ToLower(request)), "tab", "tabs")
}

// requestNamesOwnFile reports whether a request names a file or a folder of
// its own: a written path, or a file name with an extension. Such a request
// is self-contained — the file is its object, never a missing subject filled
// in from the previous request.
func requestNamesOwnFile(request string) bool {
	for _, w := range strings.Fields(request) {
		w = strings.Trim(w, "\"'`(),;:!?.")
		if w == "" {
			continue
		}
		if strings.HasPrefix(w, "/") || strings.HasPrefix(w, "~/") || strings.HasPrefix(w, "./") || strings.HasPrefix(w, "../") {
			return true
		}
		if reOwnFileName.MatchString(w) {
			return true
		}
	}
	return false
}

// followupOverridesOwn reports whether a request that names a thing of its
// own is still about the previous request's subject: a pronoun ("tile it to
// the right", "make it take the right half", "move it back to workspace 1")
// names the subject, so another concept the words happen to resolve to — the
// generic window, the workspace destination, or a homonym the request never
// writes ("make" resolving to Linux, "snap" to the snap tool) — is not a
// subject of its own. A request that writes its own thing instead
// ("maximize firefox", "add 6 to it") is left alone.
func followupOverridesOwn(g *Graph, request string, own *Resolution) bool {
	if own == nil || !pronounRe.MatchString(request) {
		return false
	}
	if !requestNamesOwnSubject(g, request, own) {
		return true
	}
	switch own.ActionID {
	case "act.tile", "act.maximize", "act.restore", "act.minimize", "act.move", "act.drag", "act.center",
		"act.resize", "act.cover", "act.switch-workspace", "act.move-to-workspace":
		// A placement or state change: the pronoun is the window/thing that
		// is placed ("snap it to the left" → the terminal, not the snap tool).
		return true
	}
	return false
}

// requestNamesOwnSubject reports whether the thing a resolution names is
// written in the request itself (its name or an alias), rather than a
// generic window/workspace the words name only as a destination.
func requestNamesOwnSubject(g *Graph, request string, own *Resolution) bool {
	if own == nil {
		return false
	}
	switch own.ConceptID {
	case "display", "desktop", "workspace", CWindow, "background":
		return false
	}
	low := strings.ToLower(request)
	has := func(s string) bool {
		s = strings.ToLower(strings.TrimSpace(s))
		return s != "" && strings.Contains(low, s)
	}
	if has(own.ConceptName) {
		return true
	}
	if c, ok := g.Get(own.ConceptID); ok {
		for _, a := range append([]string{c.Name}, c.Aliases...) {
			if has(a) {
				return true
			}
		}
	}
	return false
}

// clickNamesOwnText reports whether a click request names the words to click
// on ("click on About", "press Submit"): the words after the action are a
// thing on screen, not a subject to take from the previous request. Words
// that name the browser's own interface ("click on the tab", "the address
// bar") and pronouns ("click on it") are not such a name.
func clickNamesOwnText(request string) bool {
	if pronounRe.MatchString(request) {
		return false
	}
	named := 0
	for _, tok := range Tokenize(request) {
		if actionWords_[tok] {
			continue
		}
		if chromeWord(tok) {
			return false
		}
		named++
	}
	return named > 0
}

// wholeDesktopRequest reports whether the request itself is about every
// window on the desktop ("close all", "close everything", "minimize all"):
// it has no subject to take from the previous request.
func wholeDesktopRequest(request string, own *Resolution) bool {
	if own == nil {
		return false
	}
	switch own.ActionID {
	case "act.close-all", "act.minimize-all", "act.show-desktop":
		return true
	case "act.close":
		if own.ConceptID == "display" || own.ConceptID == "desktop" {
			for _, w := range Tokenize(strings.ToLower(request)) {
				switch w {
				case "all", "every", "everything", "both", "window", "windows", "app", "apps", "application", "applications":
					return true
				}
			}
		}
	}
	return false
}

// completeAssist completes a user-assist message ("close it") with the subject
// of the task it assists: the whole request's clauses are looked at from the
// last to the first, and the thing the user can point at on screen — a
// program, a window, a desktop thing — is preferred over a notion the task
// was about in passing (after "open terminal and update packages", "it" is
// the terminal, not the packages).
func completeAssist(g *Graph, msg, contextOf, current string) (string, bool) {
	if subject, where := assistSubject(g, contextOf, current); subject != "" {
		if eff, ok := completeWith(g, msg, subject, where); ok {
			return eff, true
		}
	}
	return CompleteFollowup(g, msg, current)
}

// assistSubject is what a follow-up of the task is about.
func assistSubject(g *Graph, contextOf, current string) (concept, where string) {
	for _, text := range []string{contextOf, current} {
		if strings.TrimSpace(text) == "" {
			continue
		}
		clauses := Clauses(text)
		fallback, fallbackWhere := "", ""
		for i := len(clauses) - 1; i >= 0; i-- {
			res := ResolveLocal(g, clauses[i])
			if res == nil || res.ConceptID == "display" || res.ConceptID == "desktop" {
				continue
			}
			if fallback == "" {
				fallback, fallbackWhere = res.ConceptName, whereOf(res)
			}
			if g.IsA(res.ConceptID, "program") || res.ConceptID == CWindow || g.IsA(res.ConceptID, CWindow) {
				if c, ok := g.Get(res.ConceptID); ok {
					return c.Name, whereOf(res)
				}
			}
		}
		if fallback != "" {
			return fallback, fallbackWhere
		}
	}
	return "", ""
}

func whereOf(res *Resolution) string {
	w, _ := res.Params["where"].(string)
	return w
}

// completeWith completes a subject-less message with a given subject.
func completeWith(g *Graph, msg, subject, where string) (string, bool) {
	request := strings.TrimSpace(msg)
	if request == "" {
		return request, false
	}
	if requestNamesOwnTab(request) {
		return request, false
	}
	if requestIsHover(request) {
		return request, false
	}
	own := ResolveLocal(g, request)
	if own != nil && own.ConceptID != "display" && own.ConceptID != "desktop" && !followupOverridesOwn(g, request, own) {
		return request, false // it names its own subject
	}
	// A click that names what to click on ("click on About", "press Submit"):
	// the words are the thing on screen (a link, a button, a line of text on
	// the page), not a missing subject — appending the previous subject would
	// turn "click on About" into "click on About website".
	if own != nil && (own.ActionID == "act.click" || own.ActionID == "act.double-click" || own.ActionID == "act.right-click") && clickNamesOwnText(request) {
		return request, false
	}
	if wholeDesktopRequest(request, own) {
		return request, false
	}
	if eff, ok := completeColonRequest(g, request, subject, where); ok {
		return eff, true
	}
	var effective string
	if loc := pronounRe.FindStringIndex(request); loc != nil {
		effective = request[:loc[0]] + subject + request[loc[1]:]
	} else {
		effective = strings.TrimSpace(request + " " + subject)
	}
	hasWhere := false
	if own != nil {
		_, hasWhere = own.Params["where"].(string)
	}
	if where != "" && !hasWhere {
		effective = strings.TrimSpace(effective + " on the " + where)
	}
	if res := ResolveLocal(g, effective); res == nil {
		return request, false
	}
	return effective, true
}

var (
	reCalcRef  = regexp.MustCompile(`(?i)\b(result|answer|total|number|value|it|that)\b`)
	reCalcNum  = regexp.MustCompile(`-?\d+(?:\.\d+)?`)
	reCalcAdd  = regexp.MustCompile(`(?i)\b(add|plus)\b`)
	reCalcSub  = regexp.MustCompile(`(?i)\b(subtract|minus|take|less)\b`)
	reCalcMul  = regexp.MustCompile(`(?i)\b(multiply|multiplied|times)\b`)
	reCalcDiv  = regexp.MustCompile(`(?i)\b(divide|divided|over)\b`)
	reCalcLast = regexp.MustCompile(`(?i)\b(clear|reset|all clear)\b`)
	// A calculation continued with the operation alone ("divide by 4",
	// "multiply by 3", "add 6", "subtract 1", "times 3", "minus 5"): the
	// number the calculator shows is what it is done to — a person saying
	// just that means the result before.
	reCalcBareOp = regexp.MustCompile(`(?i)^(?:please\s+)?(?:(?:then|and|now)\s+)?(divided?|multiply|multiplied|times|add|plus|subtract|minus|take away|less|over)\s*(?:by|to|from|than)?\s*(-?\d+(?:\.\d+)?)\s*[?.!]*$`)
)

// calcBareOperation reads a request that is only an operation and a number
// ("divide by 4", "multiply by 3", "add 6", "subtract 1") into the operator
// and the number; ok is false for anything else.
func calcBareOperation(request string) (byte, string, bool) {
	m := reCalcBareOp.FindStringSubmatch(strings.TrimSpace(request))
	if m == nil {
		return 0, "", false
	}
	var op byte
	switch strings.ToLower(m[1]) {
	case "divide", "divided", "over":
		op = '/'
	case "multiply", "multiplied", "times":
		op = '*'
	case "add", "plus":
		op = '+'
	default:
		op = '-'
	}
	return op, m[2], true
}

// calcFollowup reads a calculation that continues from the result of the one
// before ("then add 6 to the result", "multiply the result by 2") into the
// calculation itself ("compute 12 + 6"): the last value the calculator showed
// is the starting number. A request that is only an operation and a number
// ("divide by 4") continues the same way.
func calcFollowup(mem *ConceptMemory, request string) (string, bool) {
	if mem == nil {
		return "", false
	}
	low := strings.ToLower(strings.TrimSpace(request))
	if low == "" || reCalcLast.MatchString(low) {
		return "", false
	}
	if op, num, ok := calcBareOperation(low); ok {
		f, ok := mem.GetFact("last.calc")
		if !ok {
			return "", false
		}
		last, _ := f.Value.(string)
		last = strings.TrimSpace(last)
		if last == "" || !isNumericReading(last) {
			return "", false
		}
		return fmt.Sprintf("compute %s %c %s", last, op, num), true
	}
	if !reCalcRef.MatchString(low) {
		return "", false
	}
	op := ""
	switch {
	case reCalcAdd.MatchString(low):
		op = "+"
	case reCalcSub.MatchString(low):
		op = "-"
	case reCalcMul.MatchString(low):
		op = "*"
	case reCalcDiv.MatchString(low):
		op = "/"
	}
	if op == "" {
		return "", false
	}
	num := reCalcNum.FindString(low)
	if num == "" {
		return "", false
	}
	f, ok := mem.GetFact("last.calc")
	if !ok {
		return "", false
	}
	last, _ := f.Value.(string)
	last = strings.TrimSpace(last)
	if last == "" {
		return "", false
	}
	return fmt.Sprintf("compute %s %s %s", last, op, num), true
}

// prevRequest is what the previous request asked for: the action word, the
// target it named and where it was.
type prevRequest struct {
	ActionID    string
	ActionName  string
	ConceptID   string
	ConceptName string
	Where       string
	Clause      string
}

// previousRequestOf resolves the last clause of the previous request, so a
// follow-up can name the same action and thing.
func previousRequestOf(g *Graph, previous string) prevRequest {
	previous = strings.TrimSpace(previous)
	if previous == "" {
		return prevRequest{}
	}
	clauses := Clauses(previous)
	if len(clauses) == 0 {
		return prevRequest{}
	}
	clause := clauses[len(clauses)-1]
	res := ResolveLocalCtx(g, clause, ResolveContext{})
	if res == nil {
		return prevRequest{Clause: clause}
	}
	where, _ := res.Params["where"].(string)
	return prevRequest{ActionID: res.ActionID, ActionName: res.ActionName, ConceptID: res.ConceptID, ConceptName: res.ConceptName, Where: where, Clause: clause}
}

// CompleteFollowupWith resolves a message that names no subject against the
// previous request and against memory. Beyond CompleteFollowup (a pronoun or
// a bare action), it understands:
//   - "the other one" / "the other window": the same thing on the other side;
//   - "the one on the left": the same thing on that side;
//   - "the folder I created" / "the program I opened": the thing remembered
//     from an earlier task;
//   - "do the same for X": the previous action on X;
//   - "use X instead": the previous action with X.
func CompleteFollowupWith(g *Graph, mem *ConceptMemory, request, previous string) (string, bool) {
	request = strings.TrimSpace(request)
	if request == "" {
		return request, false
	}
	// "then add 6 to the result": the calculation before it is the starting
	// value ("compute 12 + 6").
	if eff, ok := calcFollowup(mem, request); ok {
		return eff, true
	}
	if eff, ok := CompleteFollowup(g, request, previous); ok {
		return eff, true
	}
	prev := previousRequestOf(g, previous)
	refs := parseReferences(g, request)
	// "do the same for X": the previous action on X.
	for _, ref := range refs {
		if ref.Kind != RefSameFor || ref.Target == "" || prev.ActionName == "" {
			continue
		}
		eff := strings.TrimSpace(prev.ActionName + " " + ref.Target)
		if ResolveLocalCtx(g, eff, ResolveContext{}) != nil {
			return eff, true
		}
	}
	// "the folder I created": replace the reference with the remembered name.
	for _, ref := range refs {
		if ref.Kind != RefMemory {
			continue
		}
		name := rememberedThing(mem, ref.Hint, ref.ConceptID)
		if name == "" {
			continue
		}
		// Keep the noun as well ("the folder My_Project-1"): the remembered
		// name alone reads as a digit or a program, the noun says what it is.
		noun := nounOfReference(ref, g)
		replacement := name
		if noun != "" {
			replacement = noun + " " + name
		}
		replaced := replaceFirstFold(request, ref.Text, replacement)
		if ResolveLocalCtx(g, replaced, ResolveContext{}) != nil {
			return replaced, true
		}
	}
	// "the other one": the same thing on the other side (only when the
	// previous request said where it was: guessing which one is worse than
	// asking).
	for _, ref := range refs {
		if ref.Kind != RefOther || prev.ConceptName == "" {
			continue
		}
		where := oppositeSide(prev.Where)
		if where == "" {
			continue
		}
		eff := strings.TrimSpace(prev.ActionName + " " + prev.ConceptName + " on the " + where)
		if ResolveLocalCtx(g, eff, ResolveContext{}) != nil {
			return eff, true
		}
	}
	// "the one on the left": the previous thing on that side.
	for _, ref := range refs {
		if ref.Kind != RefDefinite || prev.ConceptName == "" {
			continue
		}
		action := prev.ActionName
		if res := ResolveLocalCtx(g, request, ResolveContext{}); res != nil && res.ActionID != "" && res.ActionID != "act.key" {
			action = res.ActionName
		}
		eff := strings.TrimSpace(action + " " + prev.ConceptName + " on the " + ref.Hint)
		if ResolveLocalCtx(g, eff, ResolveContext{}) != nil {
			return eff, true
		}
	}
	// "use firefox instead": the previous action with the new thing.
	if strings.Contains(strings.ToLower(request), "instead") {
		target := strings.ToLower(request)
		for _, w := range []string{"instead", "use", "please", "now"} {
			target = strings.ReplaceAll(target, w, " ")
		}
		target = strings.TrimSpace(strings.Trim(strings.Join(strings.Fields(target), " "), ",.!"))
		if target != "" && prev.ActionName != "" {
			eff := prev.ActionName + " " + target
			if ResolveLocalCtx(g, eff, ResolveContext{}) != nil {
				return eff, true
			}
		}
	}
	return request, false
}

// reCorrectionPrefix matches the words a user puts before a correction of what
// was just done: "i mean go to /home/root", "I said open the Downloads
// folder", "no, /tmp", "actually the right one", "sorry, make it bigger".
var reCorrectionPrefix = regexp.MustCompile(`(?i)^\s*(?:no|nope|not\s+that|sorry|excuse\s+me|i\s+mean|i\s+meant|i\s+said|what\s+i\s+mean(?:\s+is)?|actually|rather)\b[\s,:;.!\-–—]*`)

// CorrectionRest reads a message that corrects the previous request ("i mean
// go to /home/root", "I said open the Downloads folder", "no, /root/ctx"):
// the rest of the message is what the user meant, to be done instead of the
// previous request (the previous place or subject is replaced, never kept
// alongside). ok is false when the message is not a correction, or names
// nothing after the correction words ("no", "i mean", "sorry").
func CorrectionRest(text string) (string, bool) {
	t := strings.TrimSpace(text)
	if t == "" {
		return "", false
	}
	m := reCorrectionPrefix.FindStringIndex(t)
	if m == nil {
		return "", false
	}
	rest := strings.TrimSpace(t[m[1]:])
	rest = strings.TrimLeft(rest, " ,;:.-–—")
	if rest == "" {
		return "", false
	}
	return rest, true
}

// CompleteCorrection reads a correction given with feedback ("no, the left
// one", "the right window") as the previous request done differently.
func CompleteCorrection(g *Graph, correction, previous string) (string, bool) {
	correction = strings.TrimSpace(correction)
	if correction == "" {
		return "", false
	}
	if leadingActionWord(correction) != "" {
		if ResolveLocalCtx(g, correction, ResolveContext{}) != nil {
			return correction, true
		}
	}
	// A correction of what was clicked on a page ("no, at the sha512 one",
	// "I mean the second link"): the previous request named a page element
	// (a link, a button, a page) and the correction names it by other words.
	// The same kind of element is clicked again, matched by the correction's
	// words ("click on the link sha512") — the page context of the previous
	// task is kept, never "digit 1 button".
	prevClause := strings.TrimSpace(previous)
	if cs := Clauses(previous); len(cs) > 0 {
		prevClause = strings.TrimSpace(cs[len(cs)-1])
	}
	if kind := pageElementKindWord(prevClause); kind != "" {
		verb := leadingActionWord(prevClause)
		if verb == "" {
			verb = "click"
		}
		if sel := pageCorrectionWords(correction); sel != "" {
			eff := strings.TrimSpace(verb + " on the " + kind + " " + sel)
			if ResolveLocalCtx(g, eff, ResolveContext{}) != nil {
				return eff, true
			}
		}
	}
	prev := previousRequestOf(g, previous)
	action := prev.ActionName
	if action == "" {
		if w := firstActionWord(correction); w != "" {
			action = w
		}
	}
	if action == "" {
		return "", false
	}
	low := strings.ToLower(correction)
	side := ""
	switch {
	case strings.Contains(low, "left"):
		side = "left"
	case strings.Contains(low, "right"):
		side = "right"
	case strings.Contains(low, "top"):
		side = "top"
	case strings.Contains(low, "bottom"):
		side = "bottom"
	case strings.Contains(low, "middle") || strings.Contains(low, "center"):
		side = "center"
	}
	concept := prev.ConceptName
	if res := ResolveLocalCtx(g, correction, ResolveContext{}); res != nil && res.ConceptName != "" && res.ConceptName != "display" && res.ConceptName != "desktop" {
		concept = res.ConceptName
	}
	if concept != "" {
		eff := strings.TrimSpace(action + " " + concept)
		if side != "" {
			eff += " on the " + side
		}
		if ResolveLocalCtx(g, eff, ResolveContext{}) != nil {
			return eff, true
		}
	}
	if eff := strings.TrimSpace(action + " " + correction); ResolveLocalCtx(g, eff, ResolveContext{}) != nil {
		return eff, true
	}
	return "", false
}

// completeAssistWith is completeAssist with memory: a user assist that names
// a thing remembered from an earlier task ("close the folder I created") or
// the other side ("no, the left one") is understood as well.
func completeAssistWith(g *Graph, mem *ConceptMemory, msg, contextOf, current string) (string, bool) {
	// "no, the left one" during a task: the correction is the task done
	// differently ("close the left window").
	if fb := parseFeedback(msg); fb != nil && fb.Correction != "" {
		if eff, ok := CompleteCorrection(g, fb.Correction, current); ok {
			return eff, true
		}
		if eff, ok := CompleteCorrection(g, fb.Correction, contextOf); ok {
			return eff, true
		}
	}
	if subject, where := assistSubject(g, contextOf, current); subject != "" {
		if eff, ok := completeWith(g, msg, subject, where); ok {
			return eff, true
		}
		if eff, ok := CompleteFollowupWith(g, mem, msg, current); ok {
			return eff, true
		}
		if eff, ok := CompleteFollowupWith(g, mem, msg, contextOf); ok {
			return eff, true
		}
	}
	return CompleteFollowupWith(g, mem, msg, current)
}

// oppositeSide names the side across from a side ("left" → "right",
// "top-left" → "bottom-right"); "" for a place with no across.
func oppositeSide(where string) string {
	switch strings.ToLower(strings.TrimSpace(where)) {
	case "left":
		return "right"
	case "right":
		return "left"
	case "top":
		return "bottom"
	case "bottom":
		return "top"
	case "top-left":
		return "bottom-right"
	case "top-right":
		return "bottom-left"
	case "bottom-left":
		return "top-right"
	case "bottom-right":
		return "top-left"
	}
	return ""
}

// rememberedThing returns the name of the thing the user last created, opened
// or found — from the session facts, then from the semantic memory of names.
func rememberedThing(mem *ConceptMemory, verb, conceptID string) string {
	if mem == nil {
		return ""
	}
	verb = strings.ToLower(strings.TrimSpace(verb))
	key := ""
	switch verb {
	case "created", "create", "made", "make":
		key = "last.created"
	case "opened", "open":
		key = "last.opened"
	case "found", "find", "searched", "search":
		key = "last.found"
	}
	if key != "" {
		if f, ok := mem.GetFact(key); ok {
			if s, ok := f.Value.(string); ok && strings.TrimSpace(s) != "" {
				return s
			}
			if list, ok := f.Value.([]string); ok && len(list) > 0 && strings.TrimSpace(list[0]) != "" {
				return list[0]
			}
		}
	}
	for _, pass := range []bool{true, false} {
		for _, el := range mem.ElementsOfKind(ElemValue) {
			if pass && conceptID != "" && el.ConceptID != "" && el.ConceptID != conceptID {
				continue
			}
			if verb != "" {
				hit := false
				for _, e := range el.Evidence {
					le := strings.ToLower(e)
					for _, form := range verbForms(verb) {
						if strings.Contains(le, form) {
							hit = true
							break
						}
					}
					if hit {
						break
					}
				}
				if !hit {
					continue
				}
			}
			if strings.TrimSpace(el.Text) != "" {
				return el.Text
			}
		}
	}
	return ""
}

// replaceFirstFold replaces the first occurrence of old in s regardless of
// case (the reference in the request rarely matches the canonical case).
func replaceFirstFold(s, old, replacement string) string {
	if old == "" {
		return s
	}
	ls, lo := strings.ToLower(s), strings.ToLower(old)
	if i := strings.Index(ls, lo); i >= 0 && i+len(old) <= len(s) {
		return s[:i] + replacement + s[i+len(old):]
	}
	return strings.Replace(s, old, replacement, 1)
}

// nounOfReference returns the noun phrase a reference names ("the folder"
// for "the folder I created"), so a remembered name can be said with it.
func nounOfReference(ref SemReference, g *Graph) string {
	for _, w := range wordSplit.FindAllString(strings.ToLower(ref.Text), -1) {
		switch w {
		case "the", "a", "an", "that", "this", "i", "you", "we", "just", "created", "opened", "found",
			"closed", "minimized", "maximized", "moved", "typed", "searched", "used", "named", "called", "selected",
			"one", "other", "first", "second", "third", "fourth", "fifth", "last", "next", "previous":
			continue
		}
		if g != nil && conceptForNoun(g, w) != "" {
			return w
		}
		return w
	}
	return ""
}

// verbForms lists the forms a past-tense verb may take in evidence ("created"
// → "created", "create").
func verbForms(verb string) []string {
	verb = strings.ToLower(strings.TrimSpace(verb))
	switch verb {
	case "found":
		return []string{"found", "find"}
	case "made":
		return []string{"made", "make", "create"}
	}
	out := []string{verb}
	if strings.HasSuffix(verb, "ied") {
		out = append(out, strings.TrimSuffix(verb, "ied")+"y")
	} else if strings.HasSuffix(verb, "ed") {
		stem := strings.TrimSuffix(verb, "ed")
		out = append(out, stem, stem+"e")
	} else if strings.HasSuffix(verb, "d") {
		out = append(out, strings.TrimSuffix(verb, "d"))
	}
	return out
}

// pageElementKindWord names the kind of page element a request names ("link",
// "button"), or "" when it names none. A page named by its content ("the
// download page") is a link to that page.
func pageElementKindWord(text string) string {
	toks := Tokenize(strings.ToLower(text))
	for _, w := range toks {
		switch w {
		case "link", "links", "hyperlink":
			return "link"
		case "button", "buttons", "btn":
			return "button"
		}
	}
	for _, w := range toks {
		if w == "page" || w == "pages" || w == "webpage" || w == "webpages" {
			return "link"
		}
	}
	return ""
}

// pageCorrectionWords are the content words of a correction that names the
// thing to act on instead ("at the sha512 one" → "sha512", "checksum sha512
// link" → "checksum sha512"): filler, action and element-kind words dropped.
func pageCorrectionWords(text string) string {
	var out []string
	for _, w := range Tokenize(strings.ToLower(text)) {
		if pageFiller[w] || actionWords_[w] || pageWord(w) {
			continue
		}
		switch w {
		case "link", "links", "button", "buttons", "btn", "hyperlink":
			continue
		}
		out = append(out, w)
	}
	return strings.Join(out, " ")
}
