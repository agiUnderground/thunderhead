package conceptspace

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Compound requests: conditions, created things, step verification -------
//
// A request can name several steps ("open a terminal, create a folder, then
// list it"), a condition ("if the terminal is open, close it", "close the
// terminal if it is open"), or refer back to the thing a step just made
// ("create a file in it", "list it"). The clause loop in engine.go runs the
// steps in order; this file holds what it reads and checks between them.

var (
	// reCondPrefix opens a conditional clause ("if the terminal is open, ...").
	reCondPrefix = regexp.MustCompile(`(?i)^\s*(if|when|whenever|unless)\s+(.+)$`)
	// reCondSplit splits the rest of a conditional clause into the condition
	// and the step to do "if the terminal is open, close it" / "... then close it".
	reCondSplit = regexp.MustCompile(`(?i)^(.+?)\s*(?:,\s*|\s+\bthen\b\s+)(.+)$`)
	// reCondSuffix finds a condition at the end of a clause ("close the
	// terminal if it is open").
	reCondSuffix = regexp.MustCompile(`(?i)^(.+?)\s+\b(if|when|whenever|unless)\s+(.+)$`)
	// reCondState reads a state of a program or window: "no terminal is open",
	// "the terminal is not open", "it is open", "the file manager is closed".
	reCondState = regexp.MustCompile(`(?i)^(?:there\s+(?:is|are)\s+)?(?:(no|not|any)\s+)?(?:a\s+|an\s+|the\s+|my\s+|your\s+)?(.+?)\s+(?:(?:is|are)\s+)?(not\s+|isn'?t\s+|aren'?t\s+)?(?:already\s+)?(open|opened|closed|running|started|there|present|on\s+(?:the\s+)?screen|visible|active|up)\s*[.!]?$`)
)

// condStateOf reads the state a condition names: the phrase naming the thing,
// whether it is expected to be open, and whether the phrase is a state at
// all. "no terminal is open" → ("terminal", false, true); "the terminal is
// not open" → ("terminal", false, true); "it is open" → ("it", true, true).
func condStateOf(cond string) (subject string, wantOpen, ok bool) {
	m := reCondState.FindStringSubmatch(strings.TrimSpace(cond))
	if m == nil {
		return "", false, false
	}
	neg := strings.TrimSpace(m[1]) != "" || strings.TrimSpace(m[3]) != ""
	state := strings.ToLower(strings.TrimSpace(m[4]))
	openState := state != "closed"
	subject = strings.TrimSpace(m[2])
	return subject, openState != neg, true
}

// loneCondition reports whether a clause is only a condition ("if the
// terminal is open") and carries no step of its own: the clause splitter
// joins it with the clause after it.
func loneCondition(text string) bool {
	m := reCondPrefix.FindStringSubmatch(text)
	if m == nil {
		return false
	}
	rest := strings.TrimSpace(m[2])
	if reCondSplit.MatchString(rest) {
		return false
	}
	_, _, ok := condStateOf(rest)
	return ok
}

// splitConditionalClause reads a conditional clause into the step to do and
// the condition that decides whether to do it. ok is false when the clause
// is not a condition about a program or window being open or closed.
func splitConditionalClause(text string) (action, cond string, negate, ok bool) {
	t := strings.TrimSpace(text)
	if m := reCondPrefix.FindStringSubmatch(t); m != nil {
		negate = strings.EqualFold(m[1], "unless")
		rest := strings.TrimSpace(m[2])
		sm := reCondSplit.FindStringSubmatch(rest)
		if sm == nil {
			return "", "", false, false
		}
		cond, action = strings.TrimSpace(sm[1]), strings.TrimSpace(sm[2])
		if _, _, good := condStateOf(cond); !good {
			return "", "", false, false
		}
		if action == "" {
			return "", "", false, false
		}
		return action, cond, negate, true
	}
	if m := reCondSuffix.FindStringSubmatch(t); m != nil {
		action, cond = strings.TrimSpace(m[1]), strings.TrimSpace(m[3])
		negate = strings.EqualFold(m[2], "unless")
		if action == "" {
			return "", "", false, false
		}
		if _, _, good := condStateOf(cond); !good {
			return "", "", false, false
		}
		return action, cond, negate, true
	}
	return "", "", false, false
}

// conditionalActionText reads a conditional clause as the step it guards, on
// the thing the condition names: "if the terminal is open, close it" →
// "close terminal", "if no terminal is open, open one" → "open terminal".
// Non-conditional text is returned as it is.
func conditionalActionText(g *Graph, text string) string {
	action, cond, _, ok := splitConditionalClause(text)
	if !ok {
		return text
	}
	subj, _, good := condStateOf(cond)
	if good && !isPronounWord(subj) {
		if cid, cname := windowConceptInText(g, subj); cid != "" && hasBarePronoun(action) {
			return replacePronoun(action, cname)
		}
	}
	return action
}

// conditionalClause reports whether a clause is a conditional request.
func conditionalClause(clause string) bool {
	_, _, _, ok := splitConditionalClause(clause)
	return ok
}

// hasConditionalClause reports whether any clause of a request is conditional.
func hasConditionalClause(clauses []string) bool {
	for _, c := range clauses {
		if conditionalClause(c) {
			return true
		}
	}
	return false
}

// isWindowProgram reports whether a concept is a program or a window: the
// kind of thing a condition asks about ("is the terminal open?").
func isWindowProgram(g *Graph, id string) bool {
	if g == nil || id == "" {
		return false
	}
	if id == CWindow || id == "window" || id == "desktop.window" {
		return true
	}
	if g.IsA(id, "desktop.window") {
		return true
	}
	return g.IsA(id, "program") || g.HasPartTo(id, "program")
}

// windowConceptInText finds the program or window a phrase names ("the
// terminal", "file manager", "text editor") by its name or aliases.
func windowConceptInText(g *Graph, text string) (id, name string) {
	if g == nil {
		return "", ""
	}
	idx := aliasIndex(g)
	words := wordSplit.FindAllString(strings.ToLower(text), -1)
	bestLen := 0
	for n := 3; n >= 1; n-- {
		for i := 0; i+n <= len(words); i++ {
			phrase := strings.Join(words[i:i+n], " ")
			cid, ok := idx[phrase]
			if !ok || !isWindowProgram(g, cid) {
				continue
			}
			if n > bestLen {
				bestLen, id = n, cid
			}
		}
	}
	if id != "" {
		if c, ok := g.Get(id); ok {
			name = c.Name
		}
	}
	return id, name
}

// appWindowsNow reads the window manager's application windows from the
// session (the same list the engine acts from).
func appWindowsNow(ctx context.Context, deps *executionengine.Dependencies) []x11Window {
	if deps == nil || deps.Session == nil {
		return nil
	}
	wj, err := deps.Session.WindowsJSON(ctx)
	if err != nil || wj == "" {
		return nil
	}
	return x11WindowsOf(&Observation{Windows: wj})
}

// openWindowCount counts the open windows of a program now.
func openWindowCount(s *Space, ws []x11Window, conceptID string) int {
	rr := &Runner{s: s}
	n := 0
	for _, w := range ws {
		if !w.app() || w.Minimized || w.Width <= 0 || w.Height <= 0 {
			continue
		}
		if conceptID == CWindow || conceptID == "window" || conceptID == "desktop.window" {
			n++
			continue
		}
		if rr.windowNamesProgram(w, conceptID) {
			n++
		}
	}
	return n
}

// conditionHoldsNow decides a condition against the screen now: whether the
// program it names has a window open. It returns whether the condition
// holds, the subject's concept name (for a pronoun in the step), a plain
// reason, and whether the condition could be read at all.
func conditionHoldsNow(ctx context.Context, s *Space, deps *executionengine.Dependencies, cond string, negate bool, action string) (holds bool, subjectName, why string, ok bool) {
	subjPhrase, wantOpen, good := condStateOf(cond)
	if !good {
		return false, "", "", false
	}
	if negate {
		wantOpen = !wantOpen
	}
	// A pronoun in the condition ("close the terminal if it is open") takes
	// its thing from the step; otherwise the phrase names it.
	cid, name := windowConceptInText(s.graph, subjPhrase)
	if cid == "" || isPronounWord(subjPhrase) {
		cid, name = windowConceptInText(s.graph, action)
	}
	if cid == "" {
		return false, "", "", false
	}
	ws := appWindowsNow(ctx, deps)
	n := openWindowCount(s, ws, cid)
	isOpen := n > 0
	holds = isOpen == wantOpen
	if isOpen {
		why = fmt.Sprintf("the %s is open (%d window(s))", name, n)
	} else {
		why = fmt.Sprintf("the %s is not open", name)
	}
	return holds, name, why, true
}

// isPronounWord reports whether a phrase is only a pronoun ("it", "them").
func isPronounWord(phrase string) bool {
	switch strings.ToLower(strings.TrimSpace(phrase)) {
	case "", "it", "them", "that", "this", "one", "him", "her":
		return true
	}
	return false
}

// createdThing is a file or folder a step of the chain just made: the next
// step can refer to it with "it" ("create a file in it", "list it").
type createdThing struct {
	path  string
	name  string
	isDir bool
}

// createdThingFrom reads what a finished create step made, from the
// resolution (its name and folder) and what the step remembered. It checks
// the thing is really on disk before trusting the path.
func createdThingFrom(s *Space, res *Resolution) *createdThing {
	if s == nil || res == nil || res.ActionID != "act.create" {
		return nil
	}
	name, _ := res.Params["name"].(string)
	name = cleanEntryName(name)
	if name == "" {
		return nil
	}
	dir, _ := res.Params["path"].(string)
	if dir == "" {
		if f, ok := s.Memory().GetFact("last.folder"); ok {
			if p, ok := f.Value.(string); ok {
				dir = p
			}
		}
	}
	if dir == "" {
		return nil
	}
	p := filepath.Join(expandPath(dir), name)
	st, err := os.Stat(p)
	if err != nil {
		return nil
	}
	return &createdThing{path: p, name: name, isDir: st.IsDir()}
}

// windowVerb reports whether a clause's verb acts on a window (closing,
// minimizing, moving it): after "create a folder ... then close it", "it"
// is the last window a step worked with, not the folder.
func windowVerb(clause string) bool {
	switch leadingActionWord(strings.ToLower(clause)) {
	case "close", "minimize", "maximize", "restore", "unmaximize", "shade", "move", "resize", "drag", "switch", "activate", "focus", "raise", "lower", "kill", "quit":
		return true
	}
	return false
}

// pronounTarget picks what a bare pronoun in a clause stands for: the thing
// the chain just made (its path), when the clause is about that thing, or
// the subject of the step before.
func pronounTarget(clause string, last *Resolution, made *createdThing) string {
	// A window verb ("close it") after a program step is about the program
	// the step before opened or acted on, never the folder it made.
	if windowVerb(clause) && last != nil && isWindowProgramRef(last) {
		return last.ConceptName
	}
	if made != nil {
		return made.path
	}
	if last != nil {
		// A web search is about its topic ("what is vlc" → "VLC"), a
		// program's website about the program: "download it" after either is
		// the program's download, never the browser's or the website's.
		return resolutionSubject(nil, last)
	}
	return ""
}

// rePluralPronoun matches the plural pronouns a clause can point at something
// named earlier or in the clause itself.
var rePluralPronoun = regexp.MustCompile(`\b(?:them|those|these)\b`)

// clauseOwnsPronounObject reports whether a clause with a plural pronoun
// names the plural thing that pronoun refers to itself: "list files but
// arrange them in table" — "them" is the files of that clause, not the
// terminal the step before was about. A pronoun-only clause ("close it",
// "list them") names no such object and keeps taking the thing from the step
// before.
func clauseOwnsPronounObject(g *Graph, clause string) bool {
	if g == nil {
		return false
	}
	low := strings.ToLower(clause)
	if !rePluralPronoun.MatchString(low) {
		return false
	}
	toks := Tokenize(low)
	plural := false
	for _, w := range toks {
		switch w {
		case "them", "those", "these", "this":
			continue
		}
		if len(w) > 3 && strings.HasSuffix(w, "s") && !strings.HasSuffix(w, "ss") && !strings.HasSuffix(w, "us") && !strings.HasSuffix(w, "is") {
			plural = true
			break
		}
	}
	if !plural {
		return false
	}
	res := ResolveLocalCtx(g, clause, ResolveContext{})
	if res == nil {
		return false
	}
	c, ok := g.Get(res.ConceptID)
	if !ok {
		return false
	}
	for _, a := range append([]string{c.Name}, c.Aliases...) {
		for _, w := range Tokenize(a) {
			if w == "" {
				continue
			}
			for _, t := range toks {
				if t == w || t == w+"s" || t == w+"es" {
					return true
				}
			}
		}
	}
	return false
}

func isWindowProgramRef(res *Resolution) bool {
	if res == nil {
		return false
	}
	id := res.ConceptID
	if res.ActOn != "" {
		id = res.ActOn
	}
	return strings.HasPrefix(id, "desktop.") || strings.HasPrefix(id, "app.")
}

// resNamesOtherProgram reports whether a resolution is about a program other
// than the terminal: after "open the file manager" the terminal is no longer
// the context the next step acts in.
func resNamesOtherProgram(s *Space, res *Resolution) bool {
	if s == nil || res == nil {
		return false
	}
	for _, id := range []string{res.ConceptID, res.ActOn} {
		if id == "" || isTerminalConcept(s.graph, id) {
			continue
		}
		if isWindowProgram(s.graph, id) && !s.graph.IsA(id, CWindow) && id != CWindow && id != "window" && id != "desktop.window" {
			return true
		}
	}
	return false
}

// verifyStepOnDisk checks that a create/delete step that named a folder and
// a name really changed the file system as reported: a step that says "done"
// while the file is missing stops the chain instead of letting later steps
// build on it.
func verifyStepOnDisk(res *Resolution) error {
	if res == nil {
		return nil
	}
	name, _ := res.Params["name"].(string)
	name = cleanEntryName(name)
	dir, _ := res.Params["path"].(string)
	switch res.ActionID {
	case "act.create":
		if name == "" || dir == "" {
			return nil
		}
		target := filepath.Join(expandPath(dir), name)
		if _, err := os.Lstat(target); err != nil {
			return fmt.Errorf("the step reported success but %s is not there", target)
		}
	case "act.delete":
		if name == "" || dir == "" {
			return nil
		}
		target := filepath.Join(expandPath(dir), name)
		if _, err := os.Lstat(target); err == nil {
			return fmt.Errorf("the step reported success but %s is still there", target)
		}
	}
	return nil
}
