package conceptspace

import (
	"regexp"
	"strings"
)

// Follow-up requests: a message that names only an action or a wanted change
// of state ("close it", "maximize", "make it bigger", "again") has no subject
// of its own. The subject is what the previous request was about.

var pronounRe = regexp.MustCompile(`(?i)\b(it|them|that|this|one|him|her|same one|same)\b`)

// previousSubject resolves the thing the previous request was about: the
// last clause's concept (and where it was), or "" when that named nothing.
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
	return res.ConceptName, where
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
	subject, where := previousSubject(g, previous)
	if subject == "" {
		return request, false
	}
	lower := strings.ToLower(request)
	// A complete request names its action and needs no subject: a key
	// ("press escape", "ctrl+c"), a pause, a scroll direction.
	if own := ResolveLocal(g, request); own != nil && (own.ActionID == "act.key" || own.ActionID == "act.wait" || own.ActionID == "act.scroll" || strings.HasPrefix(own.ActionID, "act.scroll-")) {
		return request, false
	}
	// "again", "do it again", "repeat that": the previous step once more.
	if regexp.MustCompile(`^(again|repeat|do it again|once more|same thing|the same)$`).MatchString(strings.NewReplacer("please", "", "now", "").Replace(lower)) {
		clauses := Clauses(strings.TrimSpace(previous))
		return clauses[len(clauses)-1], true
	}
	own := ResolveLocal(g, request)
	if own != nil && own.ConceptID != "display" && own.ConceptID != "desktop" {
		return request, false // it names its own subject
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
	own := ResolveLocal(g, request)
	if own != nil && own.ConceptID != "display" && own.ConceptID != "desktop" {
		return request, false // it names its own subject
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
