package conceptspace

import (
	"fmt"
	"regexp"
	"sort"
	"strings"
	"sync"
)

// Message kinds: what a message asks of the engine beyond the action/concept
// pair a command resolves to. A command asks for a change on the desktop, a
// question for information, a goal statement for something to keep in mind, a
// preference or a constraint for how things should be done, feedback for the
// judgement of what was just done.
const (
	SemCommand    = "command"
	SemQuestion   = "question"
	SemGoal       = "goal"
	SemPreference = "preference"
	SemConstraint = "constraint"
	SemRemember   = "remember"
	SemFeedback   = "feedback"
	SemFollowup   = "follow-up"
	SemChat       = "chat"
)

// Reference kinds: what a phrase that points at something else points with.
const (
	RefPronoun  = "pronoun"
	RefDem      = "demonstrative"
	RefDefinite = "definite"
	RefOrdinal  = "ordinal"
	RefOther    = "other"
	RefMemory   = "memory"
	RefAgain    = "again"
	RefSameFor  = "same-for"
	RefReplace  = "replacement"
)

// Token kinds.
const (
	TokWord   = "word"
	TokNumber = "number"
	TokPath   = "path"
	TokQuoted = "quoted"
	TokKey    = "key"
	TokDomain = "domain" // a website address: kernel.org, https://example.com/path
)

// Semantic role names: what a part of a message is.
const (
	RoleAction      = "action"
	RoleTarget      = "target"
	RoleQuantity    = "quantity"
	RoleName        = "name"
	RolePath        = "path"
	RoleQuery       = "query"
	RoleText        = "text"
	RoleKey         = "key"
	RoleLocation    = "location"
	RoleDestination = "destination"
	RoleAttribute   = "attribute"
	RoleValue       = "value"
	RoleSource      = "source"
	RoleInstrument  = "instrument"
	RoleTime        = "time"
	RoleManner      = "manner"
	RoleCondition   = "condition"
	RoleReference   = "reference"
	RoleGoal        = "goal"
	RolePreference  = "preference"
	RoleConstraint  = "constraint"
	RoleRemember    = "remember"
	RoleFeedback    = "feedback"
	RoleQuestion    = "question"
	RoleVisual      = "visual"
)

// SemToken is one word of a message with its place in the text and its
// lemma: paths and quoted literals stay whole, key combinations stay one
// token, numbers are marked.
type SemToken struct {
	Text    string `json:"text"`
	Lemma   string `json:"lemma,omitempty"`
	Index   int    `json:"index"`
	Start   int    `json:"start,omitempty"`
	End     int    `json:"end,omitempty"`
	Kind    string `json:"kind,omitempty"`
	Role    string `json:"role,omitempty"`
	Negated bool   `json:"negated,omitempty"`
}

// SemanticIntent is the action and the target a clause asks for.
type SemanticIntent struct {
	ActionID    string         `json:"actionId,omitempty"`
	ActionName  string         `json:"actionName,omitempty"`
	ConceptID   string         `json:"conceptId,omitempty"`
	ConceptName string         `json:"conceptName,omitempty"`
	ActOn       string         `json:"actOn,omitempty"`
	Params      map[string]any `json:"params,omitempty"`
	Confidence  float64        `json:"confidence,omitempty"`
	Negated     bool           `json:"negated,omitempty"`
}

// SemanticClause is one clause of a message: the connective that joined it to
// the clause before, what kind of statement it is, and what it resolves to.
type SemanticClause struct {
	Index       int             `json:"index"`
	Text        string          `json:"text"`
	Connector   string          `json:"connector,omitempty"`
	Kind        string          `json:"kind"`
	Negated     bool            `json:"negated,omitempty"`
	Conditional bool            `json:"conditional,omitempty"`
	Intent      *SemanticIntent `json:"intent,omitempty"`
	Question    *Question       `json:"question,omitempty"`
}

// SemanticRoles are the parts the words of a message play: what is acted on,
// with what, where from and where to, how many, what value, when and under
// what condition.
type SemanticRoles struct {
	Action      string   `json:"action,omitempty"`
	Target      string   `json:"target,omitempty"`
	Targets     []string `json:"targets,omitempty"`
	Quantity    int      `json:"quantity,omitempty"`
	Name        string   `json:"name,omitempty"`
	Path        string   `json:"path,omitempty"`
	Query       string   `json:"query,omitempty"`
	Text        string   `json:"text,omitempty"`
	Key         string   `json:"key,omitempty"`
	Location    string   `json:"location,omitempty"`
	Destination string   `json:"destination,omitempty"`
	Domain      string   `json:"domain,omitempty"` // a website address named by the message (kernel.org)
	Attribute   string   `json:"attribute,omitempty"`
	Value       string   `json:"value,omitempty"`
	Source      string   `json:"source,omitempty"`
	Instrument  string   `json:"instrument,omitempty"`
	Time        string   `json:"time,omitempty"`
	Manner      string   `json:"manner,omitempty"`
	Condition   string   `json:"condition,omitempty"`
}

// SemReference is a phrase that points at something: a pronoun, a
// demonstrative, an ordinal, "the other one", "the folder I created", "again",
// or "do the same for X".
type SemReference struct {
	Text      string `json:"text"`
	Kind      string `json:"kind"`
	Start     int    `json:"start,omitempty"`
	End       int    `json:"end,omitempty"`
	ConceptID string `json:"conceptId,omitempty"`
	Ordinal   int    `json:"ordinal,omitempty"` // 1 = first, -1 = last, 0 = next
	Hint      string `json:"hint,omitempty"`    // "left", "created", "opened", ...
	Target    string `json:"target,omitempty"`  // the phrase after "do the same for ..."
}

// GoalMention is a goal the message states: "my goal is ...", "I want to ...",
// "remember to ...", "every day ...".
type GoalMention struct {
	Text      string  `json:"text"`
	Kind      string  `json:"kind"`              // long-term | short-term
	Horizon   string  `json:"horizon,omitempty"` // now | later | recurring
	Recurring bool    `json:"recurring,omitempty"`
	Stated    bool    `json:"stated,omitempty"` // declared as a goal, not a request to do it now
	Priority  float64 `json:"priority,omitempty"`
	Span      [2]int  `json:"span,omitempty"`
}

// PreferenceMention is a preference the message states: what the user likes,
// prefers, avoids, or wants as the default.
type PreferenceMention struct {
	Text        string  `json:"text"`
	Kind        string  `json:"kind"` // prefer | like | dislike | default | always
	Value       string  `json:"value,omitempty"`
	Alternative string  `json:"alternative,omitempty"`
	Strength    float64 `json:"strength,omitempty"`
}

// ConstraintMention is a prohibition or a limit the message states: "never
// close the terminal", "close all windows without closing the terminal".
type ConstraintMention struct {
	Text      string `json:"text"`
	Kind      string `json:"kind"` // prohibition | without
	ActionID  string `json:"actionId,omitempty"`
	Action    string `json:"action,omitempty"`
	ConceptID string `json:"conceptId,omitempty"`
	Object    string `json:"object,omitempty"`
	Strict    bool   `json:"strict,omitempty"` // permanent: never / from now on
}

// RememberMention is an explicit request to keep something in memory.
type RememberMention struct {
	Text       string `json:"text"`
	Value      string `json:"value,omitempty"`
	Permanent  bool   `json:"permanent,omitempty"`
	Goal       bool   `json:"goal,omitempty"` // "remember to ..." names a goal, not a fact
	Forgetting bool   `json:"forgetting,omitempty"`
	Explicit   bool   `json:"explicit,omitempty"`
}

// FeedbackMention is the user's judgement of what was just done.
type FeedbackMention struct {
	Text       string `json:"text"`
	Verdict    string `json:"verdict"` // wrong | right | stop
	Correction string `json:"correction,omitempty"`
	Strong     bool   `json:"strong,omitempty"` // the message is feedback, not a new command
}

// SemElement is one element of a message worth remembering, with the
// importance it carries: 0 = noise, 1 = the user insisted.
type SemElement struct {
	Role       string  `json:"role"`
	Text       string  `json:"text"`
	ConceptID  string  `json:"conceptId,omitempty"`
	Importance float64 `json:"importance"`
	Durable    bool    `json:"durable,omitempty"`
}

// SemanticContext is what a message is connected to besides its own words:
// the thing that is open now and that the message continues in — an already
// open browser for "go to kernel.org and download latest LTS kernel".
type SemanticContext struct {
	ConceptID   string `json:"conceptId,omitempty"`
	ConceptName string `json:"conceptName,omitempty"`
	OnScreen    bool   `json:"onScreen,omitempty"`
	Note        string `json:"note,omitempty"`
}

// SemanticFrame is the semantic reading of a message: the kind of message it
// is, the action and target each clause asks for, the roles its words play,
// what it refers to, the goals, preferences, constraints and feedback it
// states, the elements of it worth remembering, and how important it is.
type SemanticFrame struct {
	Text        string              `json:"text"`
	Kind        string              `json:"kind"`
	Intent      *SemanticIntent     `json:"intent,omitempty"`
	Clauses     []SemanticClause    `json:"clauses,omitempty"`
	Roles       SemanticRoles       `json:"roles,omitempty"`
	Refs        []SemReference      `json:"refs,omitempty"`
	Goals       []GoalMention       `json:"goals,omitempty"`
	Preferences []PreferenceMention `json:"preferences,omitempty"`
	Constraints []ConstraintMention `json:"constraints,omitempty"`
	Remember    *RememberMention    `json:"remember,omitempty"`
	Feedback    *FeedbackMention    `json:"feedback,omitempty"`
	Question    *Question           `json:"question,omitempty"`
	Context     *SemanticContext    `json:"context,omitempty"`
	Elements    []SemElement        `json:"elements,omitempty"`
	Visual      *VisualHints        `json:"visual,omitempty"`
	Negations   []string            `json:"negations,omitempty"`
	Importance  float64             `json:"importance,omitempty"`
	Confidence  float64             `json:"confidence,omitempty"`
}

// ParseSemantics reads a message into its semantic frame. It resolves the
// message and each of its clauses with the same local resolver the runner
// uses, so the frame agrees with what the engine will do.
func ParseSemantics(g *Graph, text string) *SemanticFrame {
	if g == nil {
		return &SemanticFrame{Text: strings.TrimSpace(text), Kind: SemChat}
	}
	text = strings.TrimSpace(text)
	var res *Resolution
	if text != "" {
		res = ResolveLocalCtx(g, conditionalActionText(g, text), ResolveContext{})
	}
	return parseSemanticFrame(g, text, res, true)
}

// semanticsForResolution builds the frame of a request that has just been
// resolved. It never resolves the clauses again, so ResolveLocalCtx stays
// linear whatever the message says.
func semanticsForResolution(g *Graph, text string, res *Resolution) *SemanticFrame {
	if g == nil {
		return &SemanticFrame{Text: strings.TrimSpace(text), Kind: SemChat}
	}
	return parseSemanticFrame(g, strings.TrimSpace(text), res, false)
}

func parseSemanticFrame(g *Graph, text string, res *Resolution, resolveClauses bool) *SemanticFrame {
	f := &SemanticFrame{Text: text, Kind: SemChat}
	if text == "" {
		return f
	}
	f.Negations = negationsOf(text)
	f.Question = parseQuestion(text, "", "")
	f.Remember = parseRemember(text)
	f.Feedback = parseFeedback(text)
	f.Goals = parseGoalMentions(text)
	f.Preferences = parsePreferenceMentions(text)
	f.Visual = parseVisualHints(text)
	f.Constraints = parseConstraintMentions(g, text, resolveClauses)
	f.Refs = parseReferences(g, text)
	tokens := semTokens(g, text)
	f.Roles = semanticRoles(g, text, tokens, res)

	// Clauses: the tasks and statements the message is made of, each
	// classified on its own.
	segs := clauseSegments(text)
	for i, sg := range segs {
		sc := SemanticClause{Index: i, Text: sg.Text, Connector: sg.Connector}
		sc.Negated = clauseNegatedStart(sg.Text)
		sc.Conditional = clauseConditional(sg.Text) || conditionalClause(sg.Text)
		explicit := explicitClauseKind(sg.Text)
		if i == 0 && res != nil && !conditionalClause(sg.Text) {
			sc.Intent = intentOf(res)
			sc.Question = res.Question
		}
		if resolveClauses && sc.Intent == nil && explicit == "" {
			if cr := ResolveLocalCtx(g, conditionalActionText(g, sg.Text), ResolveContext{Whole: text}); cr != nil {
				sc.Intent = intentOf(cr)
				sc.Question = cr.Question
			}
		}
		if sc.Question == nil && (explicit == SemQuestion || (i == 0 && f.Question != nil)) {
			sc.Question = parseQuestion(sg.Text, "", "")
		}
		switch {
		case explicit != "":
			sc.Kind = explicit
		case sc.Question != nil:
			sc.Kind = SemQuestion
		case sc.Intent != nil && !sc.Negated:
			sc.Kind = SemCommand
		case leadingActionWord(sg.Text) != "" && !sc.Negated:
			// "type ls": a command whose target is only the context of the
			// task ("open a terminal, type ls").
			sc.Kind = SemCommand
		case sc.Negated:
			sc.Kind = SemConstraint
		case len(parseGoalMentions(sg.Text)) > 0:
			sc.Kind = SemGoal
		case len(parseReferences(g, sg.Text)) > 0:
			sc.Kind = SemFollowup
		default:
			sc.Kind = SemChat
		}
		f.Clauses = append(f.Clauses, sc)
	}
	if res != nil {
		f.Intent = intentOf(res)
		if res.Question != nil {
			f.Question = res.Question
		}
	} else if len(f.Clauses) > 0 {
		f.Intent = f.Clauses[0].Intent
		if f.Question == nil {
			f.Question = f.Clauses[0].Question
		}
	}
	if f.Intent != nil && len(f.Clauses) > 0 && f.Clauses[0].Intent == nil && !f.Clauses[0].Negated {
		f.Clauses[0].Intent = f.Intent
	}
	f.Kind = classifyFrame(f)
	f.Elements = semanticElements(g, f)
	f.Importance = frameImportance(f)
	if res != nil {
		f.Confidence = res.Confidence
	} else {
		f.Confidence = 0.5
		switch f.Kind {
		case SemQuestion, SemGoal, SemRemember, SemPreference, SemConstraint:
			f.Confidence = 0.75
		case SemFeedback:
			f.Confidence = 0.8
		}
	}
	return f
}

// intentOf copies the action and target of a resolution into the semantic
// frame (the parameters are copied so a later change cannot leak).
func intentOf(res *Resolution) *SemanticIntent {
	if res == nil {
		return nil
	}
	in := &SemanticIntent{
		ActionID: res.ActionID, ActionName: res.ActionName,
		ConceptID: res.ConceptID, ConceptName: res.ConceptName,
		ActOn: res.ActOn, Confidence: res.Confidence,
	}
	if len(res.Params) > 0 {
		in.Params = make(map[string]any, len(res.Params))
		for k, v := range res.Params {
			in.Params[k] = v
		}
	}
	return in
}

// classifyFrame names the message: a question asks, a command requests an
// action, a goal/preference/constraint states something to keep, a remember
// asks to store something, feedback judges the last task.
func classifyFrame(f *SemanticFrame) string {
	if f.Feedback != nil && f.Feedback.Strong {
		return SemFeedback
	}
	if f.Remember != nil {
		if f.Remember.Goal {
			return SemGoal
		}
		if f.Intent == nil || f.Remember.Explicit {
			return SemRemember
		}
	}
	if f.Question != nil {
		return SemQuestion
	}
	// A stated goal ("my goal is ...", "I want to organize ...", "later I
	// need to ...", "every morning ...") is something to keep, not a command
	// to do now, whatever words the resolver matched in it.
	if goalStatement(f) {
		return SemGoal
	}
	// A message whose first clause states something to keep (a preference, a
	// constraint, a goal, an explicit remember) is that, even where the words
	// also resolve to some action.
	if len(f.Clauses) > 0 {
		switch f.Clauses[0].Kind {
		case SemFeedback, SemRemember, SemPreference, SemConstraint, SemGoal, SemQuestion, SemCommand:
			return f.Clauses[0].Kind
		}
	}
	if f.Intent != nil && !clauseNegatedStart(f.Text) {
		return SemCommand
	}
	if len(f.Constraints) > 0 {
		return SemConstraint
	}
	if len(f.Preferences) > 0 {
		return SemPreference
	}
	if len(f.Goals) > 0 {
		return SemGoal
	}
	if len(f.Refs) > 0 {
		return SemFollowup
	}
	return SemChat
}

// explicitClauseKind classifies a clause that must not be resolved into a
// desktop action whatever its words match: feedback, a remember request, a
// question, a prohibition, an explicitly declared goal, a preference.
func explicitClauseKind(text string) string {
	if fb := parseFeedback(text); fb != nil && fb.Strong {
		return SemFeedback
	}
	if rm := parseRemember(text); rm != nil {
		if rm.Goal {
			return SemGoal
		}
		return SemRemember
	}
	if parseQuestion(text, "", "") != nil {
		return SemQuestion
	}
	if clauseNegatedStart(text) {
		return SemConstraint
	}
	for _, gm := range parseGoalMentions(text) {
		if goalMentionIsStatement(gm) {
			return SemGoal
		}
	}
	if len(parsePreferenceMentions(text)) > 0 {
		return SemPreference
	}
	return ""
}

// goalStatement reports whether the message states a goal to keep rather than
// a command to do now.
func goalStatement(f *SemanticFrame) bool {
	for _, gm := range f.Goals {
		if goalMentionIsStatement(gm) {
			return true
		}
	}
	return false
}

// goalMentionIsStatement reports whether a goal mention is a statement, not
// an immediate request: an explicit goal ("my goal is ..."), a later or
// recurring one, or a wish whose verb is not something the engine can do.
func goalMentionIsStatement(gm GoalMention) bool {
	if gm.Stated || gm.Recurring || gm.Horizon == "later" || gm.Horizon == "recurring" {
		return true
	}
	return gm.Kind == GoalShortTerm && leadingActionWord(gm.Text) == ""
}

// ---- tokenization --------------------------------------------------------------

// semTokens splits a message into words while keeping paths, quoted literals
// and key combinations whole, and records where each token sits in the text.
func semTokens(g *Graph, text string) []SemToken {
	lower := strings.ToLower(text)
	vocab := map[string]bool{}
	if g != nil {
		vocab = vocabulary(g)
	}
	type span struct{ start, end int }
	var literals []span
	type litToken struct {
		SemToken
	}
	var lits []litToken
	// Quoted text: the content (without the quotes) is one token.
	for _, m := range quoted.FindAllStringSubmatchIndex(lower, -1) {
		s, e := -1, -1
		if m[2] >= 0 && m[3] > m[2] {
			s, e = m[2], m[3]
		} else if m[4] >= 0 && m[5] > m[4] {
			s, e = m[4], m[5]
		}
		if s < 0 || e <= s {
			continue
		}
		literals = append(literals, span{m[0], m[1]})
		lits = append(lits, litToken{SemToken{Text: text[s:e], Start: s, End: e, Kind: TokQuoted}})
	}
	// Explicit paths ("in /tmp", "in Documents") are one token.
	for _, m := range reExplicitPath.FindAllStringSubmatchIndex(text, -1) {
		s, e := -1, -1
		if m[2] >= 0 && m[3] > m[2] {
			s, e = m[2], m[3]
		}
		if s < 0 || e <= s {
			continue
		}
		literals = append(literals, span{s, e})
		lits = append(lits, litToken{SemToken{Text: text[s:e], Start: s, End: e, Kind: TokPath}})
	}
	// A website address ("kernel.org", "https://example.com/x",
	// "http://127.0.0.1:8001/") is one token: the words (and numbers) its
	// address is made of are not words of the sentence.
	for _, re := range []*regexp.Regexp{reSiteIP, reSiteHostPort, reSiteDomain} {
		for _, loc := range re.FindAllStringIndex(text, -1) {
			raw := text[loc[0]:loc[1]]
			if _, _, ok := siteDomainIn(raw); !ok {
				continue
			}
			covered := false
			for _, l := range literals {
				if loc[0] < l.end && loc[1] > l.start {
					covered = true
					break
				}
			}
			if covered {
				continue
			}
			literals = append(literals, span{loc[0], loc[1]})
			lits = append(lits, litToken{SemToken{Text: raw, Start: loc[0], End: loc[1], Kind: TokDomain}})
		}
	}
	inside := func(s, e int) bool {
		for _, l := range literals {
			if s < l.end && e > l.start {
				return true
			}
		}
		return false
	}
	lowerIdx := wordSplit.FindAllStringIndex(lower, -1)
	var all []SemToken
	for _, loc := range lowerIdx {
		if inside(loc[0], loc[1]) {
			continue
		}
		raw := lower[loc[0]:loc[1]]
		tok := SemToken{Text: text[loc[0]:loc[1]], Start: loc[0], End: loc[1], Kind: TokWord}
		if tok.Text == "" {
			tok.Text = raw
		}
		switch {
		case strings.Contains(raw, "+") || keyNames[raw] != "" && modifierKeys[keyNames[raw]] || keyNames[raw] != "":
			if _, _, ok := normalizeKey(raw); ok {
				tok.Kind = TokKey
			}
		}
		if _, ok := pixelCount(raw); ok {
			tok.Kind = TokNumber
		}
		if tok.Kind == TokWord && vocab != nil {
			tok.Lemma = lemmatize(raw, vocab)
		}
		if tok.Lemma == "" {
			tok.Lemma = raw
		}
		all = append(all, tok)
	}
	for _, lt := range lits {
		all = append(all, lt.SemToken)
	}
	sort.SliceStable(all, func(i, j int) bool {
		if all[i].Start != all[j].Start {
			return all[i].Start < all[j].Start
		}
		return all[i].End < all[j].End
	})
	// Give each token its index; mark tokens under a negation.
	for i := range all {
		all[i].Index = i
	}
	// Mark the tokens of a leading negation ("don't close the terminal") and
	// the verb right after any negation word.
	if reNegStart.MatchString(lower) {
		for i := range all {
			if i <= 2 {
				all[i].Negated = true
			}
		}
	}
	for i := range all {
		w := strings.ToLower(all[i].Text)
		if w == "not" || w == "never" || w == "don't" || w == "dont" || w == "without" || w == "no" {
			for j := i + 1; j < len(all) && j <= i+3; j++ {
				all[j].Negated = true
			}
		}
	}
	return all
}

// ---- negations and conditions --------------------------------------------------

var (
	reNegation  = regexp.MustCompile(`(?i)\b(?:do\s+not|don'?t|never|must\s+not|mustn'?t|should\s+not|shouldn'?t|cannot|can'?t|could\s+not|won'?t|will\s+not)\s+([a-z0-9']+(?:\s+[a-z0-9']+){0,4})`)
	reNegStart  = regexp.MustCompile(`(?i)^\s*(?:no,?\s*)?(?:please\s+)?(?:never|do\s+not|don'?t|must\s+not|mustn'?t|should\s+not|shouldn'?t|cannot|can'?t|you\s+(?:must\s+not|shouldn'?t|can'?t|don'?t))\b`)
	reCondStart = regexp.MustCompile(`(?i)^\s*(?:if|when|whenever|unless|while|as\s+soon\s+as)\b\s*(.+)$`)
)

// negationsOf lists the phrases a message negates ("don't close the terminal"
// → "close the terminal").
func negationsOf(text string) []string {
	var out []string
	for _, m := range reNegation.FindAllStringSubmatch(text, -1) {
		p := strings.TrimSpace(strings.ToLower(m[1]))
		p = strings.TrimRight(p, ".,;:!?")
		if p != "" {
			out = append(out, p)
		}
	}
	return out
}

// clauseNegatedStart reports whether a clause opens with a prohibition ("don't
// close the terminal", "never install edge"): such a clause states a limit,
// it is not a request to act.
func clauseNegatedStart(text string) bool { return reNegStart.MatchString(strings.TrimSpace(text)) }

// clauseConditional reports whether a clause is a condition ("if the terminal
// is open ...").
func clauseConditional(text string) bool { return reCondStart.MatchString(strings.TrimSpace(text)) }

// ---- goals, preferences, constraints, remember, feedback -----------------------

var (
	reGoalExplicit  = regexp.MustCompile(`(?i)\b(?:my|our|the|main|primary|big|long[- ]term|short[- ]term)\s+(?:(?:long|short)[- ]term\s+)?goals?\s+(?:is|are|:)\s*(.+)$`)
	reRememberTo    = regexp.MustCompile(`(?i)\b(?:please\s+)?(?:remember|don'?t\s+forget|do\s+not\s+forget|make\s+sure|be\s+sure)\s+to\s+(.+)$`)
	reRemindMe      = regexp.MustCompile(`(?i)\b(?:please\s+)?remind\s+me\s+to\s+(.+)$`)
	reLaterGoal     = regexp.MustCompile(`(?i)\b(?:later|afterwards|after\s+that|someday|eventually|tomorrow|in\s+the\s+future|soon|next\s+week|when\s+i\s+have\s+time)\b[^.;]*?\b(?:i\s+(?:want|need|have|will|plan|would\s+like|'d\s+like)|i'll|i\s+will)\s+(?:to\s+)?(.+)$`)
	reWantGoal      = regexp.MustCompile(`(?i)\b(?:i\s+(?:really\s+)?(?:want|need|have|plan|intend|hope|wish|would\s+like|'d\s+like|am\s+trying|'m\s+trying|am\s+going|'m\s+going)\s+to|i\s+must|i\s+should|i\s+will|i'll|i\s+have\s+to)\s+(.+)$`)
	reRecurringGoal = regexp.MustCompile(`(?i)\b(?:from\s+now\s+on|every\s+time|each\s+time|every\s+(?:day|morning|evening|night|week|month|year|hour|monday|tuesday|wednesday|thursday|friday|saturday|sunday)|daily|weekly|monthly|regularly)\b[,:]?\s*(?:i\s+(?:want|need|will|plan)|i'll|i\s+will|please\s+)?(?:to\s+)?(.+)$`)
)

// parseGoalMentions reads the goals a message states: explicit goal
// statements, "I want/need/plan to ...", "remember to ...", "later I ...",
// and recurring wishes ("every day ...", "from now on ...").
func parseGoalMentions(text string) []GoalMention {
	t := strings.TrimSpace(text)
	if t == "" {
		return nil
	}
	var out []GoalMention
	add := func(phrase string, kind, horizon string, recurring, stated bool, priority float64, m []int) {
		phrase = cleanGoalPhrase(phrase)
		if phrase == "" {
			return
		}
		gm := GoalMention{Text: phrase, Kind: kind, Horizon: horizon, Recurring: recurring, Stated: stated, Priority: priority}
		if len(m) >= 2 {
			gm.Span = [2]int{m[0], m[1]}
		}
		// Repeated mentions of the same phrase collapse to one.
		low := strings.ToLower(phrase)
		for i := range out {
			if strings.ToLower(out[i].Text) == low {
				if out[i].Kind == GoalLongTerm || kind == GoalLongTerm {
					out[i].Kind = GoalLongTerm
				}
				if priority > out[i].Priority {
					out[i].Priority = priority
				}
				out[i].Recurring = out[i].Recurring || recurring
				out[i].Stated = out[i].Stated || stated
				return
			}
		}
		out = append(out, gm)
	}
	lowText := strings.ToLower(t)
	if m := reGoalExplicit.FindStringSubmatchIndex(t); m != nil {
		kind := GoalLongTerm
		if strings.Contains(strings.ToLower(t[m[0]:m[2]]), "short") {
			kind = GoalShortTerm
		}
		horizon := "later"
		if strings.Contains(lowText, "now") || strings.Contains(lowText, "today") {
			horizon = "now"
		}
		add(t[m[2]:m[3]], kind, horizon, hasFrequencyCue(t[m[2]:m[3]]), true, 0.75, []int{m[2], m[3]})
	}
	if m := reRecurringGoal.FindStringSubmatchIndex(t); m != nil {
		add(t[m[2]:m[3]], GoalLongTerm, "recurring", true, false, 0.65, []int{m[2], m[3]})
	}
	if m := reLaterGoal.FindStringSubmatchIndex(t); m != nil {
		add(t[m[2]:m[3]], GoalShortTerm, "later", false, false, 0.55, []int{m[2], m[3]})
	}
	if m := reRememberTo.FindStringSubmatchIndex(t); m != nil {
		phrase := t[m[2]:m[3]]
		kind, horizon, recurring := GoalShortTerm, "later", false
		if hasFrequencyCue(phrase) || hasFrequencyCue(t[:m[0]]) {
			kind, horizon, recurring = GoalLongTerm, "recurring", true
		}
		add(phrase, kind, horizon, recurring, false, 0.7, []int{m[2], m[3]})
	}
	if m := reRemindMe.FindStringSubmatchIndex(t); m != nil {
		phrase := t[m[2]:m[3]]
		kind, horizon, recurring := GoalShortTerm, "later", false
		if hasFrequencyCue(phrase) {
			kind, horizon, recurring = GoalLongTerm, "recurring", true
		}
		add(phrase, kind, horizon, recurring, false, 0.65, []int{m[2], m[3]})
	}
	if m := reWantGoal.FindStringSubmatchIndex(t); m != nil {
		phrase := t[m[2]:m[3]]
		kind, horizon, recurring := GoalShortTerm, "now", false
		if hasFrequencyCue(t[:m[2]] + " " + phrase) {
			kind, horizon, recurring = GoalLongTerm, "recurring", true
		} else if hasFutureCue(t[:m[2]] + " " + phrase) {
			horizon = "later"
		}
		prio := 0.55
		if hasUrgencyCue(t) {
			prio = 0.8
		}
		// "I want to open firefox" is a request; "I want to organize my
		// files" is a wish whose verb the engine does not know: the latter
		// is a goal statement, not a command to map to something else.
		stated := leadingActionWord(phrase) == ""
		add(phrase, kind, horizon, recurring, stated, prio, []int{m[2], m[3]})
	}
	// A plain frequency statement ("open the calendar every morning") is a
	// recurring goal as well.
	if len(out) == 0 && hasFrequencyCue(t) && hasActionWord(t) {
		if m := reRecurringGoal.FindStringSubmatchIndex(t); m != nil {
			add(t[m[2]:m[3]], GoalLongTerm, "recurring", true, false, 0.6, []int{m[2], m[3]})
		}
	}
	return out
}

// cleanGoalPhrase trims a goal phrase: leading "to", trailing punctuation.
func cleanGoalPhrase(p string) string {
	p = strings.TrimSpace(p)
	p = strings.Trim(p, "\"'")
	low := strings.ToLower(p)
	for _, lead := range []string{"to ", "that ", "this "} {
		if strings.HasPrefix(low, lead) {
			p = strings.TrimSpace(p[len(lead):])
			low = strings.ToLower(p)
		}
	}
	return strings.TrimRight(strings.TrimSpace(p), ".,;:!?")
}

var reFrequencyCue = regexp.MustCompile(`(?i)\b(?:every\s+(?:day|morning|evening|night|week|month|year|hour|monday|tuesday|wednesday|thursday|friday|saturday|sunday|weekday|weekend)|each\s+(?:day|morning|evening|night|week|month|monday|tuesday|wednesday|thursday|friday|saturday|sunday)|daily|weekly|monthly|regularly|from\s+now\s+on|every\s+time|each\s+time)\b`)

func hasFrequencyCue(text string) bool {
	return reFrequencyCue.MatchString(text)
}

func hasFutureCue(text string) bool {
	low := strings.ToLower(text)
	for _, w := range []string{"later", "someday", "eventually", "tomorrow", "in the future", "next week", "soon", "when i have time", "afterwards", "after that"} {
		if strings.Contains(low, w) {
			return true
		}
	}
	return false
}

func hasUrgencyCue(text string) bool {
	low := " " + strings.ToLower(text) + " "
	for _, w := range []string{" urgent ", " asap ", " immediately ", " critical ", " important ", " must ", " right now ", " first thing "} {
		if strings.Contains(low, w) {
			return true
		}
	}
	return false
}

func hasActionWord(text string) bool {
	for _, w := range wordSplit.FindAllString(strings.ToLower(text), -1) {
		if actionWords_[w] || actionWords_[lemmatize(w, actionWords_)] {
			return true
		}
	}
	return false
}

var (
	rePrefPrefer  = regexp.MustCompile(`(?i)\b(?:i|we)\s+(?:would\s+)?(?:prefer|favor|favour|would\s+rather|'d\s+rather)\s+(?:to\s+)?(.+?)(?:\s+(?:over|instead\s+of|rather\s+than)\s+(.+))?$`)
	rePrefLike    = regexp.MustCompile(`(?i)\b(?:i|we)\s+(?:really\s+)?(?:like|love)\s+(.+)$`)
	rePrefDislike = regexp.MustCompile(`(?i)\b(?:i|we)\s+(?:really\s+)?(?:don'?t\s+like|do\s+not\s+like|dislike|hate|avoid)\s+(.+)$`)
	rePrefDefault = regexp.MustCompile(`(?i)\b(?:use|open|choose|default\s+to|set)\s+(.+?)\s+(?:by\s+default|as\s+(?:the\s+)?default)\b`)
	rePrefAlways  = regexp.MustCompile(`(?i)\b(?:always|from\s+now\s+on,?\s*(?:please\s+)?(?:use|open|choose|prefer)|please\s+always\s+use)\s+(.+?)(?:\s+(?:instead|by\s+default))?$`)
)

// parsePreferenceMentions reads the preferences a message states.
func parsePreferenceMentions(text string) []PreferenceMention {
	t := strings.TrimSpace(text)
	if t == "" {
		return nil
	}
	var out []PreferenceMention
	add := func(kind, value, alt string, strength float64, full string) {
		value = strings.TrimSpace(strings.Trim(strings.TrimRight(value, ".,;:!?"), `"'`))
		if value == "" {
			return
		}
		for i := range out {
			if strings.EqualFold(out[i].Value, value) && out[i].Kind == kind {
				return
			}
		}
		out = append(out, PreferenceMention{Text: full, Kind: kind, Value: value, Alternative: strings.TrimSpace(alt), Strength: strength})
	}
	if m := rePrefDislike.FindStringSubmatch(t); m != nil {
		add("dislike", m[1], "", 0.7, m[0])
	} else if m := rePrefPrefer.FindStringSubmatch(t); m != nil {
		alt := ""
		if len(m) > 2 {
			alt = m[2]
		}
		add("prefer", m[1], alt, 0.65, m[0])
	}
	if m := rePrefDefault.FindStringSubmatch(t); m != nil {
		add("default", m[1], "", 0.9, m[0])
	}
	if m := rePrefAlways.FindStringSubmatch(t); m != nil {
		add("always", m[1], "", 0.9, m[0])
	}
	if len(out) == 0 {
		if m := rePrefLike.FindStringSubmatch(t); m != nil {
			add("like", m[1], "", 0.5, m[0])
		}
	}
	return out
}

var (
	reProhibit = regexp.MustCompile(`(?i)^\s*(?:no,?\s*)?(?:please\s+)?(?:never|do\s+not|don'?t|must\s+not|mustn'?t|should\s+not|shouldn'?t|cannot|can'?t|you\s+(?:must\s+not|shouldn'?t|can'?t|don'?t))\s+(.+)$`)
	reWithout  = regexp.MustCompile(`(?i)\bwithout\s+(?:ever\s+)?((?:closing|opening|deleting|removing|touching|changing|moving|stopping|installing|uninstalling|killing|restarting)\b.*)$`)
)

var gerundActions = map[string]string{
	"closing": "close", "opening": "open", "deleting": "delete", "removing": "remove",
	"touching": "touch", "changing": "change", "moving": "move", "stopping": "stop",
	"installing": "install", "uninstalling": "uninstall", "killing": "kill", "restarting": "restart",
}

// parseConstraintMentions reads prohibitions ("never close the terminal",
// "don't touch my files") and limits ("close all windows without closing the
// terminal"). When resolve is true the constrained action and object are
// resolved with the local resolver, so the constraint can be matched against
// a request later.
func parseConstraintMentions(g *Graph, text string, resolve bool) []ConstraintMention {
	t := strings.TrimSpace(text)
	if t == "" {
		return nil
	}
	var out []ConstraintMention
	if m := reProhibit.FindStringSubmatchIndex(t); m != nil {
		rest := strings.TrimSpace(t[m[2]:m[3]])
		if rest != "" {
			cm := ConstraintMention{Text: t, Kind: "prohibition", Object: rest}
			if p := strings.ToLower(t[:m[2]]); strings.Contains(p, "never") || strings.Contains(strings.ToLower(t), "from now on") || strings.Contains(strings.ToLower(t), "always") {
				cm.Strict = true
			}
			if resolve && g != nil {
				if res := ResolveLocalCtx(g, rest, ResolveContext{}); res != nil {
					cm.ActionID, cm.Action, cm.ConceptID = res.ActionID, res.ActionName, res.ConceptID
					if res.ConceptName != "" {
						cm.Object = res.ConceptName
					}
				}
			}
			out = append(out, cm)
		}
	}
	if m := reWithout.FindStringSubmatchIndex(t); m != nil {
		phrase := strings.TrimSpace(t[m[2]:m[3]])
		first := strings.ToLower(strings.Fields(phrase)[0])
		rest := strings.TrimSpace(strings.Join(strings.Fields(phrase)[1:], " "))
		if mapped, ok := gerundActions[first]; ok {
			phrase = strings.TrimSpace(mapped + " " + rest)
		}
		if phrase != "" {
			cm := ConstraintMention{Text: t, Kind: "without", Object: phrase}
			if resolve && g != nil {
				if res := ResolveLocalCtx(g, phrase, ResolveContext{}); res != nil {
					cm.ActionID, cm.Action, cm.ConceptID = res.ActionID, res.ActionName, res.ConceptID
					if res.ConceptName != "" {
						cm.Object = res.ConceptName
					}
				}
			}
			// Avoid a duplicate when the prohibition already captured it.
			dup := false
			for _, c := range out {
				if c.ActionID != "" && c.ActionID == cm.ActionID && c.ConceptID == cm.ConceptID {
					dup = true
				}
			}
			if !dup {
				out = append(out, cm)
			}
		}
	}
	return out
}

var (
	reRememberText = regexp.MustCompile(`(?i)^\s*(?:please\s+|hey\s+)?(?:remember|keep\s+in\s+mind|note\s+that|note|memori[sz]e|store)\b[\s,:]*(?:that\s+|this\s+|this:\s*)?(.+)$`)
	reRememberGoal = regexp.MustCompile(`(?i)^\s*(?:please\s+)?(?:remember|don'?t\s+forget|do\s+not\s+forget|make\s+sure|be\s+sure)\s+to\s+(.+)$`)
	reRemindText   = regexp.MustCompile(`(?i)^\s*(?:please\s+)?remind\s+me\s+(?:to|that|about|of)\s+(.+)$`)
	reForgetText   = regexp.MustCompile(`(?i)^\s*(?:please\s+)?forget\s+(?:that\s+|about\s+|what\s+i\s+said\s+about\s+)?(.+)$`)
)

// parseRemember reads an explicit request to keep something in memory (or to
// forget it).
func parseRemember(text string) *RememberMention {
	t := strings.TrimSpace(text)
	if t == "" {
		return nil
	}
	if m := reRememberGoal.FindStringSubmatch(t); m != nil {
		return &RememberMention{Text: t, Value: cleanGoalPhrase(m[1]), Permanent: true, Goal: true, Explicit: true}
	}
	if m := reRemindText.FindStringSubmatch(t); m != nil {
		v := strings.TrimSpace(m[1])
		goal := strings.HasPrefix(strings.ToLower(t), "remind me to ") || strings.HasPrefix(strings.ToLower(t), "remind me that i need to") || strings.HasPrefix(strings.ToLower(t), "remind me to")
		if !goal && strings.HasPrefix(strings.ToLower(v), "i ") {
			goal = false
		}
		if goal {
			return &RememberMention{Text: t, Value: cleanGoalPhrase(v), Permanent: true, Goal: true, Explicit: true}
		}
		return &RememberMention{Text: t, Value: v, Permanent: true, Explicit: true}
	}
	if m := reForgetText.FindStringSubmatch(t); m != nil {
		if !strings.HasPrefix(strings.ToLower(t), "forget") && !strings.Contains(strings.ToLower(t), " forget ") {
			return nil
		}
		return &RememberMention{Text: t, Value: strings.TrimSpace(m[1]), Forgetting: true, Explicit: true}
	}
	if m := reRememberText.FindStringSubmatch(t); m != nil {
		v := strings.TrimSpace(m[1])
		low := strings.ToLower(t)
		perm := !strings.Contains(low, "for now") && !strings.Contains(low, "temporarily") && !strings.Contains(low, "for this session") && !strings.Contains(low, "just for now")
		return &RememberMention{Text: t, Value: v, Permanent: perm, Explicit: true}
	}
	return nil
}

var (
	reFbStop  = regexp.MustCompile(`(?i)^\s*(?:stop(?:\s+it)?|cancel|abort|halt|freeze|hold\s+on|forget\s+it|never\s*mind)\b[\s,;:!.-]*$`)
	reFbRight = regexp.MustCompile(`(?i)^\s*(?:yes|yeah|yep|correct|right|good|great|perfect|thanks|thank\s+you|well\s+done|nice|excellent|that'?s\s+(?:right|correct)|exactly|that'?s\s+it)\b[\s,;:!.-]*$`)
	reFbWrong = regexp.MustCompile(`(?i)^\s*(?:no|nope|wrong|incorrect|that'?s\s+wrong|that\s+is\s+wrong|that\s+was\s+wrong|that\s+was\s+not\s+right|that'?s\s+not\s+right|that\s+is\s+not\s+right|not\s+that|you\s+(?:did|closed|opened|clicked|moved|deleted|chose|selected)\s+the\s+wrong|you\s+were\s+wrong|wrong\s+one)\b[\s,;:!.-]*(.*)$`)
)

// parseFeedback reads the user's judgement of what was just done, and the
// correction they give with it ("no, the left one").
func parseFeedback(text string) *FeedbackMention {
	t := strings.TrimSpace(text)
	if t == "" {
		return nil
	}
	if reFbStop.MatchString(t) {
		return &FeedbackMention{Text: t, Verdict: "stop", Strong: true}
	}
	if reFbRight.MatchString(t) {
		return &FeedbackMention{Text: t, Verdict: "right", Strong: true}
	}
	if m := reFbWrong.FindStringSubmatch(t); m != nil {
		corr := strings.TrimSpace(m[1])
		// "no, open firefox" names a new command; "no, the left one" is a
		// correction only.
		return &FeedbackMention{Text: t, Verdict: "wrong", Correction: corr, Strong: corr == "" || leadingActionWord(corr) == ""}
	}
	return nil
}

// ---- references -----------------------------------------------------------------

var (
	reRefOther         = regexp.MustCompile(`(?i)\bthe\s+other\s+(one|window|file|folder|tab|program|app|dialog|icon|button|menu|document)?\b`)
	reRefOtherSingular = regexp.MustCompile(`(?i)\bthe\s+other\s+(one|window|file|folder|tab|program|app|dialog|icon|button|menu|document)\b`)
	reRefOrdinal       = regexp.MustCompile(`(?i)\bthe\s+(first|second|third|fourth|fifth|last|next|previous)\s+(one|window|file|folder|tab|program|app|dialog|icon|button|menu|document)?\b`)
	reRefMemory        = regexp.MustCompile(`(?i)\b(?:the\s+)?(window|file|folder|directory|program|app|dialog|tab|icon|button|menu|document)\s+(?:that\s+)?(?:i|you|we)\s+(?:just\s+)?(created|opened|found|closed|minimized|maximized|moved|typed|searched|used|named|called|selected)\b`)
	reRefDefinite      = regexp.MustCompile(`(?i)\bthe\s+one\s+(?:on|at|in)\s+the\s+(left|right|top|bottom|middle|center|upper|lower)\b`)
	reRefSameFor       = regexp.MustCompile(`(?i)\b(?:do|apply|make|run|repeat)\s+the\s+same\s+(?:for|with|to|on)\s+(.+)$`)
	reRefPronoun       = regexp.MustCompile(`(?i)\b(it|its|them|they|that|this|those|these|one|ones|him|her)\b`)
	reRefAgain         = regexp.MustCompile(`(?i)\b(?:again|once\s+more|repeat|the\s+same)\b`)
	reRefReplace       = regexp.MustCompile(`(?i)\binstead\b`)
)

var ordinalWords = map[string]int{"first": 1, "second": 2, "third": 3, "fourth": 4, "fifth": 5, "last": -1, "next": 0, "previous": -2}

// parseReferences finds the phrases of a message that point at something:
// pronouns and demonstratives, ordinals ("the second one"), "the other one",
// "the folder I created", "the one on the left", "again", "do the same for X".
func parseReferences(g *Graph, text string) []SemReference {
	t := strings.TrimSpace(text)
	if t == "" {
		return nil
	}
	tokens := semTokens(g, t)
	var refs []SemReference
	occupied := func(s, e int) bool {
		for _, r := range refs {
			rs, re := refByteSpan(tokens, r.Start, r.End)
			if s < re && e > rs {
				return true
			}
		}
		return false
	}
	add := func(kind, spanText string, s, e int, mod func(*SemReference)) {
		if s < 0 || e <= s || occupied(s, e) {
			return
		}
		r := SemReference{Text: strings.TrimSpace(spanText), Kind: kind}
		r.Start, r.End = tokenRange(tokens, s, e)
		if mod != nil {
			mod(&r)
		}
		refs = append(refs, r)
	}
	for _, m := range reRefOther.FindAllStringSubmatchIndex(t, -1) {
		add(RefOther, t[m[0]:m[1]], m[0], m[1], func(r *SemReference) {
			if m[2] >= 0 && m[3] > m[2] {
				r.ConceptID = conceptForNoun(g, t[m[2]:m[3]])
				r.Hint = strings.ToLower(t[m[2]:m[3]])
			}
		})
	}
	for _, m := range reRefOrdinal.FindAllStringSubmatchIndex(t, -1) {
		word := strings.ToLower(t[m[2]:m[3]])
		if m[4] < 0 || m[5] <= m[4] {
			// "the second floor" is an ordinal place, not "the second one":
			// without "one"/"window" the next word says whether it refers.
			rest := strings.ToLower(strings.TrimLeft(t[m[1]:], " ,.;:!?"))
			if rest != "" {
				next := strings.Fields(rest)[0]
				if next != "" && next != "is" && next != "are" && next != "was" && next != "were" && next != "please" && next != "now" && next != "then" {
					continue
				}
			}
		}
		add(RefOrdinal, t[m[0]:m[1]], m[0], m[1], func(r *SemReference) {
			r.Ordinal = ordinalWords[word]
			if m[4] >= 0 && m[5] > m[4] {
				r.ConceptID = conceptForNoun(g, t[m[4]:m[5]])
				r.Hint = strings.ToLower(t[m[4]:m[5]])
			}
		})
	}
	for _, m := range reRefMemory.FindAllStringSubmatchIndex(t, -1) {
		noun := strings.ToLower(t[m[2]:m[3]])
		verb := strings.ToLower(t[m[4]:m[5]])
		add(RefMemory, t[m[0]:m[1]], m[0], m[1], func(r *SemReference) {
			r.ConceptID = conceptForNoun(g, noun)
			r.Hint = verb
		})
	}
	for _, m := range reRefDefinite.FindAllStringSubmatchIndex(t, -1) {
		side := strings.ToLower(t[m[2]:m[3]])
		add(RefDefinite, t[m[0]:m[1]], m[0], m[1], func(r *SemReference) {
			r.Hint = side
		})
	}
	for _, m := range reRefSameFor.FindAllStringSubmatchIndex(t, -1) {
		target := strings.TrimSpace(t[m[2]:m[3]])
		add(RefSameFor, t[m[0]:m[1]], m[0], m[1], func(r *SemReference) {
			r.Target = target
		})
	}
	for _, m := range reRefAgain.FindAllStringSubmatchIndex(t, -1) {
		add(RefAgain, t[m[0]:m[1]], m[0], m[1], nil)
	}
	for _, m := range reRefReplace.FindAllStringSubmatchIndex(t, -1) {
		add(RefReplace, t[m[0]:m[1]], m[0], m[1], nil)
	}
	// Pronouns and demonstratives. "this window" is a demonstrative naming the
	// window; "it" alone is a pronoun whose antecedent is outside the message.
	// "that" after remember/say/know is a conjunction, not a reference.
	complementizers := map[string]bool{"remember": true, "note": true, "know": true, "think": true, "say": true, "tell": true, "mean": true, "means": true, "sure": true, "forget": true, "believe": true, "hope": true, "understand": true, "check": true}
	for _, m := range reRefPronoun.FindAllStringSubmatchIndex(t, -1) {
		s, e := m[0], m[1]
		if occupied(s, e) {
			continue
		}
		word := strings.ToLower(t[m[2]:m[3]])
		ti, te := tokenRange(tokens, s, e)
		prev := ""
		if ti > 0 && ti-1 < len(tokens) {
			prev = strings.ToLower(tokens[ti-1].Lemma)
		}
		if (word == "that" || word == "this") && complementizers[prev] {
			continue
		}
		// Followed by a known noun: "this window", "that folder".
		conceptID := ""
		if te < len(tokens) {
			next := tokens[te].Text
			conceptID = conceptForNoun(g, next)
			if conceptID == "" && te+1 < len(tokens) {
				conceptID = conceptForNoun(g, next+" "+tokens[te+1].Text)
			}
		}
		kind := RefPronoun
		if conceptID != "" {
			kind = RefDem
			if word == "this" || word == "that" || word == "these" || word == "those" {
				kind = RefDem
			}
		}
		add(kind, t[s:e], s, e, func(r *SemReference) {
			r.ConceptID = conceptID
			r.Hint = word
		})
	}
	sort.SliceStable(refs, func(i, j int) bool {
		si, _ := refByteSpan(tokens, refs[i].Start, refs[i].End)
		sj, _ := refByteSpan(tokens, refs[j].Start, refs[j].End)
		return si < sj
	})
	return refs
}

func tokenRange(tokens []SemToken, start, end int) (int, int) {
	s, e := -1, -1
	for _, tok := range tokens {
		if tok.End > start && tok.Start < end {
			if s < 0 {
				s = tok.Index
			}
			e = tok.Index + 1
		}
	}
	if s < 0 {
		return 0, 0
	}
	return s, e
}

func refByteSpan(tokens []SemToken, start, end int) (int, int) {
	if start < 0 || start >= len(tokens) {
		return 0, 0
	}
	s := tokens[start].Start
	if end <= start || end > len(tokens) {
		end = start + 1
	}
	return s, tokens[end-1].End
}

// conceptForNoun returns the taskable concept named by a noun phrase ("window",
// "folder", "file") — the concept a reference points at when it names its kind.
func conceptForNoun(g *Graph, phrase string) string {
	if g == nil {
		return ""
	}
	phrase = strings.ToLower(strings.TrimSpace(phrase))
	if phrase == "" {
		return ""
	}
	idx := aliasIndex(g)
	if id, ok := idx[phrase]; ok {
		if c, ok := g.Get(id); ok && (c.Taskable || c.IsObject()) {
			return id
		}
	}
	// The alias map may name a hub that is not an object (or a concept added
	// later): look for a taskable concept with this exact name.
	for _, c := range g.Concepts() {
		if strings.EqualFold(c.Name, phrase) && (c.Taskable || c.IsObject()) {
			return c.ID
		}
	}
	return ""
}

// ---- roles ---------------------------------------------------------------------

var (
	reLiteralPath = regexp.MustCompile(`(?i)\b(?:in|inside|under|at|on)\s+(?:the\s+)?((?:~/?|\.{1,2}/|/)[^\s,;]+)`)
	reRoleSource  = regexp.MustCompile(`(?i)\bfrom\s+((?:the\s+|a\s+|an\s+)?[a-z0-9_./-]+(?:\s+[a-z0-9_./-]+){0,2})`)
	reRoleWith    = regexp.MustCompile(`(?i)\b(?:with|using)\s+((?:the\s+|a\s+|an\s+)?[a-z0-9_./-]+(?:\s+[a-z0-9_./-]+){0,2})`)
	reRoleTime    = regexp.MustCompile(`(?i)\b(in\s+\d+\s+(?:seconds?|minutes?|hours?|days?)|tomorrow(?:\s+(?:morning|afternoon|evening))?|today|tonight|later|now|every\s+(?:day|morning|evening|week|month|hour|monday|tuesday|wednesday|thursday|friday|saturday|sunday)|on\s+(?:monday|tuesday|wednesday|thursday|friday|saturday|sunday)|after\s+\w+|before\s+\w+)\b`)
)

var mannerWords = []string{"quickly", "slowly", "carefully", "gently", "directly", "immediately", "automatically", "visibly", "quietly", "safely", "properly", "fully", "completely", "partially"}

// semanticRoles reads the roles the words of a message play. What the
// resolver extracted into parameters is used as is, so the roles and the
// execution agree; what the resolver did not extract is read from the text.
func semanticRoles(g *Graph, text string, tokens []SemToken, res *Resolution) SemanticRoles {
	var r SemanticRoles
	params := map[string]any{}
	if res != nil {
		r.Action = res.ActionName
		r.Target = res.ConceptName
		if res.ConceptName != "" && res.ConceptName != res.ActionName {
			r.Targets = append(r.Targets, res.ConceptName)
		}
		for k, v := range res.Params {
			params[k] = v
		}
	}
	if r.Action == "" {
		if w := firstActionWord(text); w != "" {
			r.Action = w
		}
	}
	if v, ok := params["name"].(string); ok && v != "" {
		r.Name = v
	} else if res != nil && res.ActionID == "act.create" {
		r.Name = extractCreateName(text)
	}
	if v, ok := params["path"].(string); ok && v != "" {
		r.Path = v
	} else if res != nil && (res.ActionID == "act.create" || res.ActionID == "act.find" || res.ActionID == "act.search") {
		r.Path = extractPath(text)
	} else {
		// Only a literal path ("in /tmp", "under ~/notes") is a path role:
		// "on the file system icon" names a thing, not a place on disk.
		r.Path = literalPathIn(text)
	}
	if v, ok := params["query"].(string); ok && v != "" {
		r.Query = v
	} else if res != nil && (res.ActionID == "act.find" || res.ActionID == "act.search") {
		r.Query = extractSearchQuery(text)
	}
	if v, ok := params["text"].(string); ok && v != "" {
		r.Text = v
	} else if q := QuotedText(text); q != "" {
		r.Text = q
	}
	if v, ok := params["key"].(string); ok && v != "" {
		r.Key = v
		if mods, ok := params["mods"].([]string); ok && len(mods) > 0 {
			r.Key = strings.Join(mods, "+") + "+" + v
		}
	}
	if v, ok := params["where"].(string); ok && v != "" {
		r.Location = v
	} else if w := locationOf(Tokenize(text)); w != "" {
		r.Location = w
	}
	if v, ok := params["domain"].(string); ok && v != "" {
		r.Domain = v
	} else if d, _, ok := siteDomainIn(text); ok {
		r.Domain = d
	}
	if v, ok := params["property"].(string); ok {
		r.Attribute = v
	}
	if v, ok := params["value"].(string); ok {
		r.Value = v
	}
	if n := intParam(params, "count"); n > 0 {
		r.Quantity = n
	} else if res != nil && (res.ActionID == "act.close" || res.ActionID == "act.minimize" || res.ActionID == "act.open") {
		r.Quantity = extractCount(Tokenize(text))
	}
	if c, ok := params["corner"].(string); ok && c != "" {
		r.Destination = c
	} else if c := cornerInText(text); c != "" {
		r.Destination = c
	} else if side, ok := towardsSide(text); ok {
		r.Destination = side
	} else if dx, ok := params["dx"].(int); ok {
		if dx > 0 {
			r.Destination = "right"
		} else if dx < 0 {
			r.Destination = "left"
		}
		if dy, ok := params["dy"].(int); ok {
			if dy > 0 {
				r.Destination = "down"
			} else if dy < 0 {
				r.Destination = "up"
			}
		}
	}
	// A place phrase the request names ("create a folder called work in your
	// home folder", "save the file to Documents") is the destination when
	// something is put there — not only a corner of the screen.
	if r.Destination == "" && r.Path != "" && res != nil {
		switch res.ActionID {
		case "act.create", "act.move", "act.copy", "act.save", "act.save-as", "act.rename", "act.download", "act.extract":
			r.Destination = r.Path
		}
	}
	if m := reRoleSource.FindStringSubmatch(text); m != nil {
		r.Source = cleanRolePhrase(m[1])
	}
	if m := reRoleWith.FindStringSubmatch(text); m != nil {
		inst := cleanRolePhrase(m[1])
		low := strings.ToLower(inst)
		if low != "name" && low != "the name" && low != "the help" && low != "help" {
			r.Instrument = inst
		}
	}
	if m := reRoleTime.FindStringSubmatch(text); m != nil {
		r.Time = strings.ToLower(strings.TrimSpace(m[1]))
	}
	for _, w := range mannerWords {
		for _, tok := range tokens {
			if strings.EqualFold(tok.Lemma, w) {
				r.Manner = w
				break
			}
		}
		if r.Manner != "" {
			break
		}
	}
	if m := reCondStart.FindStringSubmatch(text); m != nil {
		r.Condition = strings.TrimSpace(m[1])
	}
	if len(r.Targets) > 0 {
		r.Targets = uniq(r.Targets)
	}
	return r
}

func cleanRolePhrase(p string) string {
	p = strings.TrimSpace(strings.TrimRight(p, ".,;:!?"))
	fields := strings.Fields(p)
	if len(fields) == 0 {
		return ""
	}
	stop := map[string]bool{"and": true, "then": true, "to": true, "in": true, "on": true, "at": true, "with": true, "from": true, "by": true, "for": true, "of": true, "or": true, "but": true, "into": true, "onto": true}
	var out []string
	for i, f := range fields {
		lf := strings.ToLower(f)
		if i == 0 && (lf == "the" || lf == "a" || lf == "an") {
			continue
		}
		if stop[lf] {
			break
		}
		out = append(out, f)
	}
	return strings.Join(out, " ")
}

// leadingActionWord returns the first content word of a phrase when it is an
// action the engine knows ("open" in "open firefox"); "" when the phrase opens
// with something else ("organize" in "organize my files", "the left one").
// Action aliases contain many side and object words ("left", "files"), which
// say nothing about whether a phrase is a command.
func leadingActionWord(text string) string {
	fillers := map[string]bool{
		"please": true, "can": true, "could": true, "would": true, "you": true, "i": true, "we": true,
		"me": true, "us": true, "it": true, "just": true, "now": true, "then": true, "also": true,
		"and": true, "to": true, "the": true, "a": true, "an": true, "this": true, "that": true,
		"my": true, "our": true, "your": true, "some": true, "any": true,
	}
	nonVerb := map[string]bool{
		"left": true, "right": true, "top": true, "bottom": true, "up": true, "down": true,
		"center": true, "middle": true, "side": true, "edge": true, "corner": true,
		"first": true, "second": true, "third": true, "fourth": true, "fifth": true, "last": true,
		"next": true, "previous": true, "one": true, "ones": true, "other": true, "same": true,
		"more": true, "less": true, "another": true, "new": true, "old": true, "all": true, "both": true,
		"each": true, "every": true, "them": true, "those": true, "these": true, "him": true, "her": true, "its": true,
	}
	vocab := actionWords_
	for _, w := range wordSplit.FindAllString(strings.ToLower(text), -1) {
		if fillers[w] {
			continue
		}
		if nonVerb[w] {
			return ""
		}
		if actionWords_[w] {
			return w
		}
		if lw := lemmatize(w, vocab); actionWords_[lw] {
			return lw
		}
		return ""
	}
	return ""
}

func firstActionWord(text string) string {
	for _, w := range wordSplit.FindAllString(strings.ToLower(text), -1) {
		if actionWords_[w] {
			return w
		}
		if lw := lemmatize(w, actionWords_); actionWords_[lw] && lw != w {
			return lw
		}
	}
	return ""
}

// ---- elements and importance ---------------------------------------------------

// semanticElements lists the elements of a message worth remembering, each
// with its importance: what the user named (names, paths, queries, text,
// values), what the message asks to keep (goals, preferences, constraints,
// remembered facts), what was resolved (target, action), and what it refers
// to.
func semanticElements(g *Graph, f *SemanticFrame) []SemElement {
	var out []SemElement
	add := func(role, text, conceptID string, base float64, durable bool) {
		text = strings.TrimSpace(text)
		if text == "" {
			return
		}
		imp := importanceOf(role, text, f.Text, base)
		if durable {
			imp = max(imp, 0.7)
		}
		for i := range out {
			if out[i].Role == role && strings.EqualFold(out[i].Text, text) {
				if imp > out[i].Importance {
					out[i].Importance = imp
				}
				out[i].Durable = out[i].Durable || durable
				return
			}
		}
		out = append(out, SemElement{Role: role, Text: text, ConceptID: conceptID, Importance: round(imp, 3), Durable: durable})
	}
	// The resolved target and action are elements of a command (or of a
	// question about a thing); in a statement to keep ("I prefer Firefox",
	// "never install edge") the resolver's match is incidental and must not
	// be remembered as what the message was about.
	if f.Intent != nil && (f.Kind == SemCommand || f.Kind == SemFollowup || f.Kind == SemQuestion) {
		if f.Intent.ConceptID != "" && g != nil {
			if c, ok := g.Get(f.Intent.ConceptID); ok && c.Taskable && c.ID != "display" && c.ID != "desktop" && c.ID != "screen" {
				add(RoleTarget, c.Name, c.ID, 0.45, false)
			}
		}
		if f.Intent.ActionID != "" && f.Intent.ActionName != "" {
			add(RoleAction, f.Intent.ActionName, f.Intent.ActionID, 0.3, false)
		}
	}
	r := f.Roles
	add(RoleName, r.Name, r.Target, 0.7, true)
	add(RolePath, r.Path, "", 0.7, true)
	add(RoleQuery, r.Query, "", 0.7, true)
	add(RoleText, r.Text, "", 0.65, true)
	add(RoleValue, r.Value, "", 0.55, true)
	add(RoleAttribute, r.Attribute, "", 0.4, false)
	if r.Quantity > 0 {
		add(RoleQuantity, fmt.Sprintf("%d", r.Quantity), r.Target, 0.4, false)
	}
	add(RoleKey, r.Key, "", 0.5, false)
	add(RoleLocation, r.Location, "", 0.4, false)
	add(RoleDestination, r.Destination, "", 0.4, false)
	add(RoleSource, r.Source, "", 0.35, false)
	add(RoleInstrument, r.Instrument, "", 0.35, false)
	add(RoleTime, r.Time, "", 0.45, false)
	add(RoleManner, r.Manner, "", 0.25, false)
	add(RoleCondition, r.Condition, "", 0.55, false)
	for _, ref := range f.Refs {
		add(RoleReference, ref.Text, ref.ConceptID, 0.4, false)
	}
	for _, gm := range f.Goals {
		add(RoleGoal, gm.Text, "", 0.8, gm.Kind == GoalLongTerm || gm.Recurring)
	}
	for _, pm := range f.Preferences {
		add(RolePreference, pm.Text, "", 0.8, true)
	}
	for _, cm := range f.Constraints {
		add(RoleConstraint, cm.Text, cm.ConceptID, 0.85, true)
	}
	if f.Remember != nil && f.Remember.Value != "" {
		add(RoleRemember, f.Remember.Value, "", 0.9, f.Remember.Permanent)
	}
	if f.Feedback != nil {
		add(RoleFeedback, f.Feedback.Text, "", 0.55, false)
	}
	if f.Question != nil && f.Question.About != "" {
		add(RoleQuestion, f.Text, f.Question.About, 0.4, false)
	}
	if f.Visual != nil && !f.Visual.Empty() {
		add(RoleVisual, f.Visual.Summary(), f.IntentConceptID(), 0.55, false)
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].Importance != out[j].Importance {
			return out[i].Importance > out[j].Importance
		}
		return out[i].Role < out[j].Role
	})
	return out
}

// importanceOf grades how much an element of a message is worth remembering.
// A plain command word is low; what the user insists on, names literally,
// states as a goal, preference or constraint, or asks to be remembered is high.
func importanceOf(role, text, whole string, base float64) float64 {
	imp := base
	low := strings.ToLower(whole)
	// Explicit cues: the user tells the engine this matters.
	for _, w := range []string{"remember", "don't forget", "do not forget", "keep in mind", "important", "note that", "make sure"} {
		if strings.Contains(low, w) {
			imp += 0.15
			break
		}
	}
	for _, w := range []string{"urgent", "asap", "immediately", "critical", "must ", "right now", "first thing"} {
		if strings.Contains(" "+low+" ", " "+w) {
			imp += 0.1
			break
		}
	}
	// Durable cues: a preference, constraint or recurring goal.
	for _, w := range []string{"always", "never", "from now on", "every day", "every time", "daily", "weekly", "prefer", "default", "my goal", "i want", "i need"} {
		if strings.Contains(low, w) {
			imp += 0.08
			break
		}
	}
	// The role itself speaks: a literal the user named is more important than
	// an action word.
	switch role {
	case RoleName, RolePath, RoleQuery, RoleText:
		imp += 0.1
	case RoleGoal, RolePreference, RoleConstraint, RoleRemember:
		imp += 0.05
	case RoleFeedback, RoleQuestion:
		imp += 0.03
	case RoleAction:
		imp -= 0.05
	}
	// Specificity: several content words, or a quoted literal.
	words := wordSplit.FindAllString(strings.ToLower(text), -1)
	content := 0
	for _, w := range words {
		if !stopWords[w] {
			content++
		}
	}
	if content >= 3 {
		imp += 0.05
	}
	if content >= 6 {
		imp += 0.05
	}
	if strings.Contains(text, "/") || strings.Contains(text, ".") && !strings.HasSuffix(text, ".") {
		imp += 0.05
	}
	if imp > 1 {
		imp = 1
	}
	if imp < 0 {
		imp = 0
	}
	return imp
}

// frameImportance is the importance of the message: the most important
// element it carries, or the weight of what kind of message it is.
func frameImportance(f *SemanticFrame) float64 {
	best := 0.0
	for _, el := range f.Elements {
		if el.Importance > best {
			best = el.Importance
		}
	}
	if best > 0 {
		return round(best, 3)
	}
	switch f.Kind {
	case SemGoal, SemPreference, SemConstraint, SemRemember:
		return 0.7
	case SemFeedback:
		return 0.5
	case SemQuestion, SemCommand:
		return 0.45
	case SemFollowup:
		return 0.4
	default:
		return 0.1
	}
}

// cornerInText finds a corner named in the raw text ("top-left", "top left",
// "bottom right corner"): Tokenize turns the hyphen into a negation word, so
// the corner has to be read before tokenization.
func cornerInText(text string) string {
	low := strings.ToLower(text)
	for corner, forms := range cornerForms {
		for _, f := range forms {
			if strings.Contains(" "+low+" ", " "+f+" ") || strings.Contains(low, f) {
				return corner
			}
		}
	}
	return ""
}

// IntentConceptID returns the concept the frame's intent is about ("" when
// there is none).
func (f *SemanticFrame) IntentConceptID() string {
	if f == nil || f.Intent == nil {
		return ""
	}
	if f.Intent.ActOn != "" {
		return f.Intent.ActOn
	}
	return f.Intent.ConceptID
}

// elementKind maps a semantic role to the kind of memory element it becomes.
func elementKind(role string) string {
	switch role {
	case RoleGoal:
		return ElemGoal
	case RolePreference:
		return ElemPreference
	case RoleConstraint:
		return ElemConstraint
	case RoleRemember:
		return ElemInstruction
	case RoleFeedback:
		return ElemFeedback
	case RoleQuestion:
		return ElemQuestion
	case RoleReference:
		return ElemReferent
	case RoleName, RolePath, RoleQuery, RoleText, RoleValue:
		return ElemValue
	case RoleVisual:
		return ElemFact
	default:
		return ElemFact
	}
}

// ---- alias index for noun lookups ----------------------------------------------

var aliasIndexCache struct {
	mu   sync.Mutex
	byG  map[*Graph]aliasIndexEntry
	keys []*Graph
}

type aliasIndexEntry struct {
	count int
	idx   map[string]string
}

// aliasIndex maps every alias (lower-case, normalized) of the graph to its
// concept, built once per graph size. References name their noun in words
// ("the other window"), so the lookup has to know what a word names.
func aliasIndex(g *Graph) map[string]string {
	if g == nil {
		return nil
	}
	n := g.ConceptCount()
	aliasIndexCache.mu.Lock()
	defer aliasIndexCache.mu.Unlock()
	if aliasIndexCache.byG == nil {
		aliasIndexCache.byG = map[*Graph]aliasIndexEntry{}
	}
	if e, ok := aliasIndexCache.byG[g]; ok && e.count == n {
		return e.idx
	}
	idx := make(map[string]string, n*2)
	assign := func(key string, c *Concept, strong bool) {
		if key == "" {
			return
		}
		if prev, ok := idx[key]; ok {
			if !strong {
				return
			}
			if pc, ok2 := g.Get(prev); ok2 && pc.Taskable && !c.Taskable {
				return
			}
		}
		idx[key] = c.ID
	}
	for _, c := range g.Concepts() {
		assign(strings.ToLower(c.Name), c, true)
		for _, a := range c.Aliases {
			assign(strings.ToLower(strings.TrimSpace(a)), c, false)
		}
	}
	if len(aliasIndexCache.keys) >= 8 {
		old := aliasIndexCache.keys[0]
		aliasIndexCache.keys = aliasIndexCache.keys[1:]
		delete(aliasIndexCache.byG, old)
	}
	aliasIndexCache.byG[g] = aliasIndexEntry{count: n, idx: idx}
	aliasIndexCache.keys = append(aliasIndexCache.keys, g)
	return idx
}

// ---- clauses -------------------------------------------------------------------

// ClauseSegment is one clause of a request and the connective that joined it
// to the clause before ("" for the first): "and", "then".
type ClauseSegment struct {
	Text      string
	Connector string
}

// trimPlacementTail drops a trailing placement phrase ("side by side",
// "left half", "right half", "top half", "bottom half") from a clause's
// tokens: it says where a window goes, not what to do.
func trimPlacementTail(toks []string) []string {
	for {
		n := len(toks)
		if n >= 2 && toks[n-1] == "side" && toks[n-2] == "side" {
			toks = toks[:n-2]
			continue
		}
		if n >= 2 && toks[n-1] == "half" && (toks[n-2] == "left" || toks[n-2] == "right" || toks[n-2] == "top" || toks[n-2] == "bottom") {
			toks = toks[:n-2]
			continue
		}
		return toks
	}
}

// clauseSegments splits a request into the tasks it names, in order, keeping
// the connective that split them. It is the single splitter behind Clauses and
// the semantic frame, so the clauses the engine executes are the clauses the
// semantics describe.
var (
	uiArrowSplitRe = regexp.MustCompile(`\s*(?:->|→|=>)\s*`)
	uiGtSplitRe    = regexp.MustCompile(`\s+>\s+`)
	reShellClause  = regexp.MustCompile(`(?i)^\s*(?:please\s+)?(?:run|execute|type|enter|echo|cat|ls|grep|find|curl|wget|mkdir|rm|cp|mv|chmod|touch|printf|write|append|save)\b`)
)

// startsShellVerb reports whether a clause opens with a shell command or a
// program used as a verb ("ping 9.9.9.9", "grep asdf", "git status").
func startsShellVerb(text string) bool {
	if isQuestionClause(text) {
		return false
	}
	f := strings.Fields(strings.TrimSpace(text))
	if len(f) == 0 {
		return false
	}
	return shellVerbPrograms[strings.ToLower(strings.Trim(f[0], "\"'"))]
}

// isQuestionClause reports whether a clause is a question sentence ("which
// tab is active?", "which window is active?"): never a shell command, even
// when it opens with a word that is also a program ("which").
func isQuestionClause(text string) bool {
	t := strings.TrimSpace(text)
	if strings.HasSuffix(t, "?") || reQuestionStart.MatchString(t) {
		return true
	}
	f := strings.Fields(strings.ToLower(t))
	if len(f) == 0 {
		return true
	}
	return questionWords[strings.Trim(f[0], "\"',.!")]
}

// splitNavigationArrows turns a UI navigation arrow into the step join:
// "applications menu -> settings", "applications menu → settings",
// "applications menu > settings" are "open applications menu" then
// "settings". A shell redirection ("echo hi > /root/x") is left alone.
func splitNavigationArrows(text string) string {
	if reShellClause.MatchString(text) {
		return text
	}
	out := uiArrowSplitRe.ReplaceAllString(text, " then ")
	if reShellClause.MatchString(out) || strings.ContainsAny(out, "|&;$`") {
		return out
	}
	last := 0
	var b strings.Builder
	for _, loc := range uiGtSplitRe.FindAllStringIndex(out, -1) {
		next := loc[1]
		if next < len(out) && (out[next] == '>' || out[next] == '&' || out[next] == '|' || out[next] == '/' || out[next] == '~' || out[next] == '$') {
			continue
		}
		b.WriteString(out[last:loc[0]])
		b.WriteString(" then ")
		last = loc[1]
	}
	if last == 0 {
		return out
	}
	b.WriteString(out[last:])
	return b.String()
}

// saveCloseJoinRe matches a save/discard phrase joined to a close: the
// request is one close whose answer to the "Save changes?" dialog is in it.
var saveCloseJoinRe = regexp.MustCompile(`(?i)\b(?:(?:discard|drop|throw away|revert)\s+(?:(?:the|my|its|these|all)\s+)?(?:changes?|edits?|text|work)|(?:save|store)(?:\s+(?:(?:the|my|its)\s+)?(?:file|document|changes?|it|them|everything))?)\s+(?:(?:and|then|before)\s+)?(?:(?:and|then)\s+)?(?:close|closing|quit|exit)\b`)

func clauseSegments(text string) []ClauseSegment {
	text = splitNavigationArrows(text)
	text = protectKeyJoins(text)
	protected := []string{"drag and drop", "copy and paste", "cut and paste", "back and forth", "give and take", "find and replace"}
	// "discard the changes and close the editor", "save and close the editor",
	// "save the file then quit": the first part is the answer to the editor's
	// "Save changes?" dialog the close will raise — one close, not a step
	// that "discards" or "saves" on its own.
	for _, m := range saveCloseJoinRe.FindAllString(text, -1) {
		protected = append(protected, m)
	}
	// Replace protected phrases case-insensitively while preserving original text.
	work := text
	origSaved := make([]string, len(protected))
	for i, p := range protected {
		re := regexp.MustCompile(`(?i)` + regexp.QuoteMeta(p))
		work = re.ReplaceAllStringFunc(work, func(m string) string {
			origSaved[i] = m
			return fmt.Sprintf("\x00%d\x00", i)
		})
	}
	// Two windows placed together are one task: "tile the terminal and the
	// file manager side by side", "move the calculator and the terminal to
	// the left half" — the "and" joins the two things placed, not two tasks.
	// The whole placement is kept as one piece so the splitter does not cut
	// it.
	var placements []string
	work = placementAndRe.ReplaceAllStringFunc(work, func(m string) string {
		placements = append(placements, m)
		return fmt.Sprintf("\x00p%d\x00", len(placements)-1)
	})
	locs := clauseSplit.FindAllStringIndex(work, -1)
	var parts, seps []string
	prev := 0
	for _, loc := range locs {
		parts = append(parts, work[prev:loc[0]])
		conn := strings.TrimSpace(strings.ToLower(work[loc[0]:loc[1]]))
		switch conn {
		case ";", ",":
			conn = "then"
		case "and then", "and":
			conn = "and"
		}
		seps = append(seps, conn)
		prev = loc[1]
	}
	parts = append(parts, work[prev:])
	for i := range parts {
		for j := range protected {
			repl := origSaved[j]
			if repl == "" {
				repl = protected[j]
			}
			parts[i] = strings.ReplaceAll(parts[i], fmt.Sprintf("\x00%d\x00", j), repl)
		}
		for j := range placements {
			parts[i] = strings.ReplaceAll(parts[i], fmt.Sprintf("\x00p%d\x00", j), placements[j])
		}
		// A clause may still start with its conjunction ("then close it").
		parts[i] = strings.TrimSpace(strings.TrimLeft(strings.TrimSpace(parts[i]), " ,;"))
		lower := strings.ToLower(parts[i])
		for _, lead := range []string{"then ", "and ", "afterwards ", "after that ", "also ", "next "} {
			if strings.HasPrefix(lower, lead) {
				parts[i] = strings.TrimSpace(parts[i][len(lead):])
				lower = strings.ToLower(parts[i])
			}
		}
	}
	var out []ClauseSegment
	for i, p := range parts {
		if strings.TrimSpace(p) == "" {
			continue
		}
		conn := ""
		if i > 0 && i-1 < len(seps) {
			conn = seps[i-1]
		}
		if len(out) > 0 && conn == "" {
			conn = "and"
		}
		out = append(out, ClauseSegment{Text: strings.TrimSpace(p), Connector: conn})
	}
	// A condition ("if the terminal is open") and the step it guards ("close
	// it") are one clause: the condition is checked against the screen right
	// before the step is done, not run as a step of its own.
	if len(out) > 1 {
		merged := make([]ClauseSegment, 0, len(out))
		for i := 0; i < len(out); i++ {
			if i+1 < len(out) && loneCondition(out[i].Text) {
				merged = append(merged, ClauseSegment{Text: out[i].Text + ", " + out[i+1].Text, Connector: out[i].Connector})
				i++
				continue
			}
			merged = append(merged, out[i])
		}
		out = merged
	}
	// "open a terminal and a text editor": an action that can be asked of
	// several things in turn carries onto each thing the later clauses name
	// — one step per thing ("open a terminal", "open a text editor"), never
	// one step with the first thing dropped. A later clause that names a
	// task of its own ("... and type ls"), states something to keep or
	// places the things ("... side by side") is left as it is.
	if len(out) > 1 {
		if verb := sharedActionVerb(out[0].Text); verb != "" {
			for i := 1; i < len(out); i++ {
				// A clause that names a program used as a verb ("open
				// terminal and ping 9.9.9.9") is a command of its own, not
				// another thing to open.
				if bareThingClause(out[i].Text) && !startsShellVerb(out[i].Text) {
					out[i] = ClauseSegment{Text: verb + " " + out[i].Text, Connector: out[i].Connector}
				}
			}
		}
	}
	// A clause that only states where a window is to be placed ("move the
	// calculator to the right side, where entropy is low", "put it on the
	// left, where there is space") is a condition on the placement before it,
	// not a task of its own: it is joined to that placement.
	if len(out) > 1 {
		merged := make([]ClauseSegment, 0, len(out))
		for i := 0; i < len(out); i++ {
			if i > 0 && freePlaceClause(out[i].Text) {
				merged[len(merged)-1].Text = strings.TrimRight(merged[len(merged)-1].Text, " ,;") + ", " + out[i].Text
				continue
			}
			merged = append(merged, out[i])
		}
		out = merged
	}
	// A trailing clause without any action word is not a task of its own
	// ("open terminal and type ls" is; "open terminal and firefox" is one
	// task naming two things — the last clause then belongs to the first).
	if len(out) > 1 {
		last := Tokenize(out[len(out)-1].Text)
		// A placement at the end ("side by side", "to the left half") is
		// where the things go, not a task of its own: "tile the terminal and
		// the file manager side by side" is one tiling of two windows.
		last = trimPlacementTail(last)
		hasGoal := false
		for _, w := range last {
			if actionWords_[w] {
				hasGoal = true
				break
			}
		}
		if !hasGoal {
			lastText := out[len(out)-1].Text
			// A clause that states something to keep ("... and remember that
			// I prefer it") is a statement of its own, not a second object of
			// the first task ("open terminal and firefox").
			_, isCalc := calcExpr(lastText)
			if explicitClauseKind(lastText) == "" && len(parseGoalMentions(lastText)) == 0 && !isCalc && !startsShellVerb(lastText) {
				texts := make([]string, 0, len(out))
				for _, s := range out[:len(out)-1] {
					texts = append(texts, s.Text)
				}
				merged := strings.Join(texts, " and ") + " and " + lastText
				out = []ClauseSegment{{Text: merged, Connector: out[0].Connector}}
			}
		}
	}
	// "press 4 + 4", "type 2 * 3 =": a sequence of keys pressed one after
	// the other, each its own step ("press 4", "press plus", "press 4").
	expanded := make([]ClauseSegment, 0, len(out))
	for _, c := range out {
		if seq, ok := keySequence(c.Text); ok {
			for i, s := range seq {
				conn := c.Connector
				if i > 0 {
					conn = "then"
				}
				expanded = append(expanded, ClauseSegment{Text: s, Connector: conn})
			}
			continue
		}
		expanded = append(expanded, c)
	}
	return expanded
}

// sharedActionVerb returns the first clause's action word when it is an
// action that can be asked of each of several things in turn ("open a
// terminal and a text editor" opens both; "close the terminal and the file
// manager" closes both).
func sharedActionVerb(text string) string {
	switch v := leadingActionWord(text); v {
	case "open", "launch", "start", "close", "minimize":
		return v
	}
	return ""
}

// clauseVerbs are the words a task clause opens with: an action concept's
// own first word ("open", "close", "type") or a one-word action alias
// ("press", "tap"). A noun inside a longer alias ("new file") is not a verb.
var clauseVerbs = map[string]bool{}

var clauseFillers = map[string]bool{
	"please": true, "can": true, "could": true, "would": true, "you": true, "i": true, "we": true,
	"me": true, "us": true, "it": true, "just": true, "now": true, "then": true, "also": true,
	"and": true, "to": true, "the": true, "a": true, "an": true, "this": true, "that": true,
	"my": true, "our": true, "your": true, "some": true, "any": true,
}

func init() {
	for _, c := range SeedGraph().Concepts() {
		if c.Kind != KindAction {
			continue
		}
		if ws := Tokenize(c.Name); len(ws) > 0 {
			clauseVerbs[ws[0]] = true
		}
		for _, a := range c.Aliases {
			if ws := Tokenize(a); len(ws) == 1 {
				clauseVerbs[ws[0]] = true
			}
		}
	}
}

// bareThingClause reports whether a clause names only a thing: no action of
// its own, no statement to keep, no calculation, and no placement phrase
// ("side by side", "left half").
func bareThingClause(text string) bool {
	if explicitClauseKind(text) != "" || len(parseGoalMentions(text)) > 0 {
		return false
	}
	// A conditional clause ("if the terminal is open, close it") is a step of
	// its own, never a bare thing the first clause's verb carries onto.
	if _, _, _, ok := splitConditionalClause(text); ok {
		return false
	}
	if _, isCalc := calcExpr(text); isCalc {
		return false
	}
	toks := Tokenize(text)
	if len(toks) == 0 {
		return false
	}
	if len(trimPlacementTail(toks)) != len(toks) {
		return false
	}
	for _, w := range wordSplit.FindAllString(strings.ToLower(text), -1) {
		if clauseFillers[w] {
			continue
		}
		if clauseVerbs[w] || clauseVerbs[lemmatize(w, clauseVerbs)] {
			return false // a step of its own ("type ls", "click save")
		}
		return true // a thing named on its own ("a text editor", "firefox")
	}
	return false
}

// literalPathIn returns a path written out in the text ("/tmp", "~/notes").
func literalPathIn(text string) string {
	if m := reLiteralPath.FindStringSubmatch(text); m != nil {
		return strings.TrimRight(m[1], ".,;:!?")
	}
	return ""
}

// ---- Current context binding ---------------------------------------------------

// frameWorksInBrowser reports whether a message works in a browser or on a
// web page: it names a website address ("go to kernel.org") or resolves to a
// web or browser concept (a page, a site, a tab, the browser itself).
func frameWorksInBrowser(f *SemanticFrame) bool {
	if f == nil {
		return false
	}
	if f.Roles.Domain != "" {
		return true
	}
	ids := []string{}
	if f.Intent != nil {
		ids = append(ids, f.Intent.ConceptID, f.Intent.ActOn)
	}
	for _, c := range f.Clauses {
		if c.Intent != nil {
			ids = append(ids, c.Intent.ConceptID, c.Intent.ActOn)
		}
	}
	for _, id := range ids {
		switch id {
		case "web.site", "web.url", "web.page", "web-page", "desktop.web-browser", "browser.window", "browser.tab", "browser.viewport", "browser.url-bar", "desktop.address-bar":
			return true
		}
		if strings.HasPrefix(id, "browser.") || strings.HasPrefix(id, "web.") {
			return true
		}
	}
	return false
}

// browserContextOpen reports whether a browser is open now: a browser window
// in the window manager's list of the latest frame, identified on screen, or
// remembered as present in working memory.
func (r *Runner) browserContextOpen() bool {
	if obs := r.s.LatestFrame(); obs != nil {
		for _, w := range x11WindowsOf(obs) {
			if w.app() && !w.Minimized && w.Width > 0 && r.windowNamesProgram(w, "desktop.web-browser") {
				return true
			}
		}
	}
	if len(r.ep.OnScreen) > 0 {
		return r.onScreen("desktop.web-browser")
	}
	return len(r.s.Memory().Present("desktop.web-browser", r.s.graph)) > 0
}

// bindSemanticContext connects a message that works in the browser to the
// browser that is open now: the message is directly connected to the current
// context (the open browser) — "go to kernel.org" with a browser open goes to
// the site in that browser — instead of being read as if a browser had to be
// started first.
func (r *Runner) bindSemanticContext(f *SemanticFrame) {
	if f == nil || f.Context != nil || !frameWorksInBrowser(f) {
		return
	}
	if !r.browserContextOpen() {
		return
	}
	name := "web browser"
	if c, ok := r.s.graph.Get("desktop.web-browser"); ok && c.Name != "" {
		name = c.Name
	}
	f.Context = &SemanticContext{
		ConceptID:   "desktop.web-browser",
		ConceptName: name,
		OnScreen:    true,
		Note:        "connected to the " + name + " open now: the request works in the current browser",
	}
}
