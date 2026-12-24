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
	_, hasWhere := own.Params["where"].(string)
	if where != "" && !hasWhere {
		effective = strings.TrimSpace(effective + " on the " + where)
	}
	if res := ResolveLocal(g, effective); res == nil {
		return request, false
	}
	return effective, true
}
