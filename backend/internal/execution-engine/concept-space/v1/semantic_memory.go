package conceptspace

import (
	"fmt"
	"math"
	"sort"
	"strings"
	"time"
)

// Semantic memory kinds: what a remembered element is. Goals, preferences,
// constraints and instructions carry what the user wants kept; values and
// referents are the names, paths, queries and things of the work; question,
// answer and task are the recent exchange.
const (
	ElemGoal        = "goal"
	ElemSubgoal     = "subgoal"
	ElemPreference  = "preference"
	ElemConstraint  = "constraint"
	ElemInstruction = "instruction"
	ElemFact        = "fact"
	ElemValue       = "value"
	ElemReferent    = "referent"
	ElemQuestion    = "question"
	ElemAnswer      = "answer"
	ElemFeedback    = "feedback"
	ElemTask        = "task"
	ElemRemembered  = "remembered" // a name → value fact the user asked to keep ("my project folder" → "/root/projects")
)

// Tiers of memory: how long an element is kept.
const (
	TierWorking = "working"
	TierShort   = "short-term"
	TierLong    = "long-term"
)

const (
	workingElementTTL = 30 * time.Minute
	shortElementTTL   = 24 * time.Hour
	maxSemanticElems  = 512
)

// SemanticElement is one thing a message said that is worth remembering: a
// goal, a preference, a constraint, a name or path the user gave, a quality of
// the last task, an answer. Importance (0..1) ranks it: the user's insistence,
// goals, preferences, constraints and literal names rank high; a plain action
// word ranks low. Elements of tier long-term are durable (kept across
// restarts); short-term and working elements expire on their own or when the
// session has moved on.
type SemanticElement struct {
	Key        string    `json:"key"`
	Kind       string    `json:"kind"`
	Text       string    `json:"text"`
	ConceptID  string    `json:"conceptId,omitempty"`
	Value      any       `json:"value,omitempty"`
	Importance float64   `json:"importance"`
	Confidence float64   `json:"confidence"`
	Source     string    `json:"source"` // user | action | observation | engine
	Tier       string    `json:"tier"`   // working | short-term | long-term
	Count      int       `json:"count"`
	Goals      []string  `json:"goals,omitempty"`
	TaskIDs    []string  `json:"taskIds,omitempty"`
	Evidence   []string  `json:"evidence,omitempty"`
	FirstSeen  time.Time `json:"firstSeen"`
	LastSeen   time.Time `json:"lastSeen"`
	UpdatedAt  time.Time `json:"updatedAt"`
	ExpiresAt  time.Time `json:"expiresAt,omitempty"`
}

// semanticKey is the canonical key of an element: its kind, the concept it is
// about (when known) and its content words, so saying the same thing twice
// reinforces one element instead of storing two.
func semanticKey(kind, text, conceptID string) string {
	base := strings.Join(Tokenize(text), " ")
	if base == "" {
		base = strings.ToLower(strings.TrimSpace(text))
	}
	if conceptID != "" {
		return kind + ":" + conceptID + ":" + base
	}
	return kind + ":" + base
}

// RememberElement stores a semantic element or reinforces the one already
// stored under the same key. Repeating an element bumps its importance a
// little (with diminishing returns); a long-term element stays long-term and
// durable even when mentioned again as short-lived. A new long-term element
// of some importance is noted on the world timeline (a remembered thing is
// part of the session's story).
func (m *ConceptMemory) RememberElement(el SemanticElement) *SemanticElement {
	if m == nil || strings.TrimSpace(el.Text) == "" {
		return nil
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	now := time.Now()
	m.pruneElementsLocked(now)
	if el.Key == "" {
		el.Key = semanticKey(el.Kind, el.Text, el.ConceptID)
	}
	if el.Kind == "" {
		el.Kind = ElemFact
	}
	if el.Importance <= 0 {
		el.Importance = 0.4
	}
	el.Importance = round(clamp01(el.Importance), 3)
	if el.Confidence <= 0 {
		el.Confidence = 0.8
	}
	if el.Source == "" {
		el.Source = "user"
	}
	if el.Tier == "" {
		switch {
		case el.Importance >= 0.7:
			el.Tier = TierLong
		case el.Importance >= 0.45:
			el.Tier = TierShort
		default:
			el.Tier = TierWorking
		}
	}
	if el.Tier == TierLong {
		el.ExpiresAt = time.Time{}
	} else if el.ExpiresAt.IsZero() {
		if el.Tier == TierShort {
			el.ExpiresAt = now.Add(shortElementTTL)
		} else {
			el.ExpiresAt = now.Add(workingElementTTL)
		}
	}
	if el.Count <= 0 {
		el.Count = 1
	}
	if prev, ok := m.elements[el.Key]; ok {
		oldValue, oldText := prev.Value, prev.Text
		prev.Count++
		prev.LastSeen = now
		prev.UpdatedAt = now
		boost := 0.04 * math.Log2(float64(prev.Count))
		if boost > 0.12 {
			boost = 0.12
		}
		prev.Importance = round(clamp01(max(prev.Importance, el.Importance)+boost), 3)
		if el.Confidence > prev.Confidence {
			prev.Confidence = el.Confidence
		}
		if el.ConceptID != "" {
			prev.ConceptID = el.ConceptID
		}
		if el.Value != nil {
			prev.Value = el.Value
		}
		if el.Text != "" {
			prev.Text = el.Text
		}
		m.recordElementRevisionLocked(prev, RevUpdated, oldValue, oldText)
		if el.Tier == TierLong || prev.Tier == TierLong {
			prev.Tier = TierLong
			prev.ExpiresAt = time.Time{}
		} else if el.Tier == TierShort && prev.Tier == TierWorking {
			prev.Tier = TierShort
			prev.ExpiresAt = laterTime(prev.ExpiresAt, el.ExpiresAt)
		} else if !el.ExpiresAt.IsZero() {
			prev.ExpiresAt = laterTime(prev.ExpiresAt, el.ExpiresAt)
		}
		prev.Goals = mergeUnique(prev.Goals, el.Goals)
		prev.TaskIDs = mergeUnique(prev.TaskIDs, el.TaskIDs)
		prev.Evidence = mergeUnique(prev.Evidence, el.Evidence)
		if prev.Tier == TierLong {
			m.elementDirty[prev.Key] = true
			delete(m.elementRemoved, prev.Key)
		}
		cp := *prev
		return &cp
	}
	el.FirstSeen, el.LastSeen, el.UpdatedAt = now, now, now
	cp := el
	m.elements[el.Key] = &cp
	if cp.Tier == TierLong {
		m.elementDirty[cp.Key] = true
		delete(m.elementRemoved, cp.Key)
	}
	m.recordElementRevisionLocked(&cp, RevCreated, nil, "")
	m.pruneElementsLocked(now)
	if kept, ok := m.elements[el.Key]; ok {
		out := *kept
		return &out
	}
	return nil
}

// recordElementRevisionLocked records the value/text change of a semantic
// element (a preference, constraint, answer…), so the history of what the
// user wanted or what the engine knew can be traversed and compared.
func (m *ConceptMemory) recordElementRevisionLocked(el *SemanticElement, kind string, oldValue any, oldText string) {
	if m.revs == nil || el == nil {
		return
	}
	var changes []Change
	if kind == RevCreated {
		if el.Text != "" {
			changes = append(changes, Change{Field: "text", New: el.Text})
		}
		if el.Value != nil {
			changes = append(changes, Change{Field: "value", New: el.Value})
		}
	} else {
		if !valuesEqual(oldValue, el.Value) {
			changes = append(changes, Change{Field: "value", Old: oldValue, New: el.Value})
		}
		if oldText != el.Text {
			changes = append(changes, Change{Field: "text", Old: oldText, New: el.Text})
		}
	}
	if len(changes) == 0 {
		return
	}
	m.revs.Record(Revision{
		Scope: RevScopeElement, Entity: el.Key, Kind: kind,
		Cause: el.Source, Source: el.Source, Confidence: el.Confidence,
		Changes: changes,
		Data: map[string]any{
			"kind": el.Kind, "tier": el.Tier, "importance": el.Importance,
			"count": el.Count, "conceptId": el.ConceptID,
		},
	})
}

// pruneElementsLocked drops expired elements and, above the cap, the least
// important and oldest ones, keeping durable elements ahead of transient ones.
func (m *ConceptMemory) pruneElementsLocked(now time.Time) {
	for k, el := range m.elements {
		if !el.ExpiresAt.IsZero() && now.After(el.ExpiresAt) {
			if el.Tier == TierLong {
				m.elementRemoved[k] = true
			}
			delete(m.elements, k)
			delete(m.elementDirty, k)
		}
	}
	if len(m.elements) <= maxSemanticElems {
		return
	}
	type scored struct {
		key   string
		score float64
		long  bool
	}
	list := make([]scored, 0, len(m.elements))
	for k, el := range m.elements {
		rec := math.Exp(-now.Sub(el.LastSeen).Hours() / 72.0)
		list = append(list, scored{k, el.Importance * (0.5 + 0.5*rec), el.Tier == TierLong})
	}
	sort.SliceStable(list, func(i, j int) bool {
		if list[i].long != list[j].long {
			return !list[i].long // transient elements go first
		}
		return list[i].score < list[j].score
	})
	for i := 0; i < len(list)-maxSemanticElems; i++ {
		k := list[i].key
		if el, ok := m.elements[k]; ok && el.Tier == TierLong {
			m.elementRemoved[k] = true
		}
		delete(m.elements, k)
		delete(m.elementDirty, k)
	}
}

// RecallElements returns the remembered elements relevant to a query, most
// relevant first: lexical overlap, importance, tier and recency decide. With
// an empty query it returns the most important elements of the memory.
func (m *ConceptMemory) RecallElements(query string, limit int) []SemanticElement {
	if m == nil {
		return nil
	}
	if limit <= 0 {
		limit = 5
	}
	q := contentTokens(query)
	m.mu.RLock()
	defer m.mu.RUnlock()
	now := time.Now()
	type scored struct {
		el    SemanticElement
		score float64
	}
	var list []scored
	for _, el := range m.elements {
		if !el.ExpiresAt.IsZero() && now.After(el.ExpiresAt) {
			continue
		}
		score := el.Importance*1.5 + 0.1
		if el.Tier == TierLong {
			score += 0.2
		}
		if age := now.Sub(el.LastSeen).Hours(); age > 0 {
			score += 0.5 * math.Exp(-age/48.0)
		}
		if len(q) > 0 {
			toks := contentTokens(el.Text)
			hits := 0
			for _, w := range q {
				for _, t := range toks {
					if w == t || len(w) >= 3 && (strings.Contains(t, w) || strings.Contains(w, t)) {
						hits++
						break
					}
				}
			}
			if hits == 0 {
				// Without a word in common only what the user insisted on
				// (goals, preferences, constraints, reminders) can surface.
				switch el.Kind {
				case ElemGoal, ElemPreference, ElemConstraint, ElemInstruction:
					score *= 0.25
				default:
					continue
				}
			} else {
				score += 2.0 * float64(hits) / float64(max(1, len(q)))
			}
		}
		list = append(list, scored{*el, score})
	}
	sort.SliceStable(list, func(i, j int) bool { return list[i].score > list[j].score })
	if len(list) > limit {
		list = list[:limit]
	}
	out := make([]SemanticElement, len(list))
	for i := range list {
		out[i] = list[i].el
	}
	return out
}

// RecentElement returns the element stored under a key ("last.task",
// "last.answer") when it is still live.
func (m *ConceptMemory) RecentElement(key string) (SemanticElement, bool) {
	if m == nil || key == "" {
		return SemanticElement{}, false
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	el, ok := m.elements[key]
	if !ok {
		return SemanticElement{}, false
	}
	if !el.ExpiresAt.IsZero() && time.Now().After(el.ExpiresAt) {
		return SemanticElement{}, false
	}
	return *el, true
}

// ElementsOfKind returns the remembered elements of one kind, most important
// first.
func (m *ConceptMemory) ElementsOfKind(kind string) []SemanticElement {
	if m == nil {
		return nil
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	now := time.Now()
	var out []SemanticElement
	for _, el := range m.elements {
		if el.Kind != kind {
			continue
		}
		if !el.ExpiresAt.IsZero() && now.After(el.ExpiresAt) {
			continue
		}
		out = append(out, *el)
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].Importance != out[j].Importance {
			return out[i].Importance > out[j].Importance
		}
		return out[i].LastSeen.After(out[j].LastSeen)
	})
	return out
}

// ConstraintsForAction returns the remembered constraints that forbid an
// action: all of them, whether they name a concept or forbid the action
// everywhere ("never close the terminal" and "never close anything"),
// strongest first.
func (m *ConceptMemory) ConstraintsForAction(actionID string) []SemanticElement {
	if m == nil || actionID == "" {
		return nil
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	now := time.Now()
	var out []SemanticElement
	for _, el := range m.elements {
		if el.Kind != ElemConstraint {
			continue
		}
		if !el.ExpiresAt.IsZero() && now.After(el.ExpiresAt) {
			continue
		}
		v, ok := el.Value.(map[string]any)
		if !ok {
			continue
		}
		if a, _ := v["actionId"].(string); a == actionID {
			out = append(out, *el)
		}
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i].Importance > out[j].Importance })
	return out
}

// ConstraintBlocks returns the remembered constraint that forbids an action
// on a concept ("never close the terminal" forbids closing the terminal), or
// nil when nothing forbids it. A constraint that names only the action
// forbids it everywhere; one that names a concept does not forbid other
// concepts.
func (m *ConceptMemory) ConstraintBlocks(actionID, conceptID string) *SemanticElement {
	if m == nil || actionID == "" {
		return nil
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	now := time.Now()
	for _, el := range m.elements {
		if el.Kind != ElemConstraint {
			continue
		}
		if !el.ExpiresAt.IsZero() && now.After(el.ExpiresAt) {
			continue
		}
		v, ok := el.Value.(map[string]any)
		if !ok {
			continue
		}
		a, _ := v["actionId"].(string)
		if a == "" || a != actionID {
			continue
		}
		c, _ := v["conceptId"].(string)
		if c == "" || (conceptID != "" && strings.EqualFold(c, conceptID)) {
			cp := *el
			return &cp
		}
	}
	return nil
}

// ForgetElementsMatching forgets the remembered elements whose text or value
// matches what the user named ("forget my printer", "forget that"). It returns
// how many were forgotten.
func (m *ConceptMemory) ForgetElementsMatching(text string) int {
	if m == nil {
		return 0
	}
	words := contentTokens(text)
	m.mu.Lock()
	defer m.mu.Unlock()
	if len(words) == 0 {
		return 0
	}
	n := 0
	for k, el := range m.elements {
		toks := contentTokens(el.Text)
		hit := false
		for _, w := range words {
			for _, t := range toks {
				if w == t || len(w) >= 3 && (strings.Contains(t, w) || strings.Contains(w, t)) {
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
		if el.Tier == TierLong {
			m.elementRemoved[k] = true
		}
		delete(m.elements, k)
		delete(m.elementDirty, k)
		n++
	}
	if n > 0 {
		m.appendEventLocked(WorldEvent{At: time.Now(), Kind: "forget", Summary: fmt.Sprintf("forgotten: %s", strings.TrimSpace(text))})
	}
	return n
}

// SemanticContext is a short plain-text digest of what the user wants kept
// (long-term goals, preferences, constraints, reminders) and the most relevant
// remembered elements, for an LLM prompt. Empty when there is nothing to say.
func (m *ConceptMemory) SemanticContext(limit int) string {
	if m == nil {
		return ""
	}
	if limit <= 0 {
		limit = 8
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	now := time.Now()
	var lines []string
	// Long-term goals first: what the user is working toward.
	var goals []Goal
	for _, g := range m.goals {
		if g.Kind != GoalLongTerm || g.Status == GoalMet || g.Status == GoalAbandoned {
			continue
		}
		goals = append(goals, *g)
	}
	sort.SliceStable(goals, func(i, j int) bool { return goals[i].UpdatedAt.After(goals[j].UpdatedAt) })
	for i, g := range goals {
		if i >= 3 {
			break
		}
		lines = append(lines, "- long-term goal: "+g.Title+" ("+g.Status+")")
	}
	// Remembered things the user insisted on.
	type scored struct {
		el    SemanticElement
		score float64
	}
	var list []scored
	for _, el := range m.elements {
		if !el.ExpiresAt.IsZero() && now.After(el.ExpiresAt) {
			continue
		}
		switch el.Kind {
		case ElemPreference, ElemConstraint, ElemInstruction, ElemGoal:
			list = append(list, scored{*el, el.Importance})
		}
	}
	sort.SliceStable(list, func(i, j int) bool { return list[i].score > list[j].score })
	for i, s := range list {
		if i >= limit {
			break
		}
		lines = append(lines, fmt.Sprintf("- %s: %s", s.el.Kind, s.el.Text))
	}
	return strings.Join(lines, "\n")
}

// DrainSemanticDirty returns the durable elements and goals changed since the
// last call (to upsert and to delete) and forgets the dirty marks, so each is
// written once.
func (m *ConceptMemory) DrainSemanticDirty() (elements []SemanticElement, removedElements []string, goals []Goal, removedGoals []string) {
	if m == nil {
		return nil, nil, nil, nil
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	for k := range m.elementDirty {
		if el, ok := m.elements[k]; ok && el.Tier == TierLong {
			elements = append(elements, *el)
		}
	}
	for k := range m.elementRemoved {
		removedElements = append(removedElements, k)
	}
	for id := range m.goalDirty {
		if g, ok := m.goals[id]; ok {
			goals = append(goals, *g)
		}
	}
	for id := range m.goalRemoved {
		removedGoals = append(removedGoals, id)
	}
	m.elementDirty = map[string]bool{}
	m.elementRemoved = map[string]bool{}
	m.goalDirty = map[string]bool{}
	m.goalRemoved = map[string]bool{}
	return
}

// RestoreSemantic loads the durable semantic memory (elements and goals) back
// into working memory after a restart. Restored knowledge is history, not
// news: nothing is appended to the timeline.
func (m *ConceptMemory) RestoreSemantic(elements []SemanticElement, goals []Goal) {
	if m == nil {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	now := time.Now()
	m.elements = map[string]*SemanticElement{}
	for i := range elements {
		el := elements[i]
		if el.Key == "" {
			continue
		}
		if !el.ExpiresAt.IsZero() && now.After(el.ExpiresAt) {
			continue
		}
		if el.Tier == "" {
			el.Tier = TierLong
		}
		cp := el
		m.elements[el.Key] = &cp
	}
	m.goals = map[string]*Goal{}
	for i := range goals {
		g := goals[i]
		if g.ID == "" {
			continue
		}
		if !g.ExpiresAt.IsZero() && now.After(g.ExpiresAt) && g.Kind != GoalLongTerm {
			continue
		}
		cp := g
		m.goals[g.ID] = &cp
		if n, ok := goalIDNum(g.ID); ok && n > m.nextGoalID {
			m.nextGoalID = n
		}
	}
	m.elementDirty = map[string]bool{}
	m.elementRemoved = map[string]bool{}
	m.goalDirty = map[string]bool{}
	m.goalRemoved = map[string]bool{}
}

// mergeUnique appends the values of b not already in a (keeping order).
func mergeUnique(a, b []string) []string {
	if len(b) == 0 {
		return a
	}
	seen := make(map[string]bool, len(a)+len(b))
	out := make([]string, 0, len(a)+len(b))
	for _, v := range a {
		if v != "" && !seen[v] {
			seen[v] = true
			out = append(out, v)
		}
	}
	for _, v := range b {
		if v != "" && !seen[v] {
			seen[v] = true
			out = append(out, v)
		}
	}
	return out
}

// memoryStopWords carry no content in a remembered phrase: pronouns,
// determiners and the verbs of wanting/saying ("my", "want", "please"). They
// are kept out of lexical relevance so "organize my files" matches a task
// about files.
var memoryStopWords = map[string]bool{
	"my": true, "our": true, "your": true, "their": true, "his": true, "her": true, "its": true,
	"i": true, "we": true, "you": true, "he": true, "she": true, "they": true, "me": true, "us": true, "them": true, "it": true,
	"this": true, "that": true, "these": true, "those": true, "there": true, "here": true,
	"have": true, "has": true, "had": true, "be": true, "is": true, "are": true, "was": true, "were": true,
	"will": true, "would": true, "should": true, "could": true, "can": true, "may": true, "might": true, "must": true,
	"do": true, "does": true, "did": true, "done": true, "not": true, "no": true, "very": true, "really": true,
	"want": true, "need": true, "like": true, "please": true, "just": true, "only": true, "also": true, "too": true,
}

// contentTokens are the lower-case words of a text without stop words, the
// unit lexical relevance is measured in.
func contentTokens(text string) []string {
	words := wordSplit.FindAllString(strings.ToLower(text), -1)
	seen := map[string]bool{}
	var out []string
	for _, w := range words {
		if stopWords[w] || memoryStopWords[w] || len(w) < 2 || seen[w] {
			continue
		}
		seen[w] = true
		out = append(out, w)
	}
	return out
}

func laterTime(a, b time.Time) time.Time {
	if a.IsZero() {
		return b
	}
	if b.IsZero() || a.After(b) {
		return a
	}
	return b
}
