package conceptspace

import (
	"context"
	"fmt"
	"regexp"
	"sort"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Remembered names and answers from memory ---------------------------------------
//
// A user's "remember that my project folder is /root/projects" is more than
// a sentence in a log: it names a place. The request that follows ("create a
// file called notes.txt in my project folder") is read with that name put in
// place of the words ("in /root/projects"), and a question about it ("what
// is my favorite color?", "when is my meeting?") is answered from what was
// kept — never by looking at the screen for something to do. "What did you
// do?" / "what was I doing?" are answered from the world timeline and the
// task memory.

// reRememberedKV splits something the user asked to remember into the name
// and the value it is given: "my project folder is /root/projects" → "my
// project folder" → "/root/projects"; "my favorite color is blue" → "my
// favorite color" → "blue".
var reRememberedKV = regexp.MustCompile(`(?i)^(.{2,60}?)\s+(?:is|are|was|were|equals?|=|:)\s+(.+)$`)

// parseRememberedKV reads a remembered statement as a name → value fact.
// Only a real name (a noun phrase with a content word, not a whole sentence)
// and a non-empty value are taken.
func parseRememberedKV(text string) (phrase, value string, ok bool) {
	text = strings.TrimSpace(strings.TrimRight(strings.TrimSpace(text), ".!"))
	m := reRememberedKV.FindStringSubmatch(text)
	if m == nil {
		return "", "", false
	}
	phrase = strings.TrimSpace(m[1])
	value = strings.TrimSpace(m[2])
	if len(contentTokens(phrase)) == 0 || value == "" || len(tokensOf(phrase)) > 6 {
		return "", "", false
	}
	return phrase, value, true
}

func tokensOf(s string) []string { return wordSplit.FindAllString(strings.ToLower(s), -1) }

// rememberedFact is a name → value pair the user asked to remember.
type rememberedFact struct {
	phrase, value string
	importance    float64
	updatedAt     time.Time
}

// rememberedFacts returns the remembered name → value facts still live, most
// important first.
func (m *ConceptMemory) rememberedFacts() []rememberedFact {
	if m == nil {
		return nil
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	now := time.Now()
	var out []rememberedFact
	for _, el := range m.elements {
		if el.Kind != ElemRemembered {
			continue
		}
		if !el.ExpiresAt.IsZero() && now.After(el.ExpiresAt) {
			continue
		}
		v, ok := el.Value.(string)
		if !ok || strings.TrimSpace(v) == "" || strings.TrimSpace(el.Text) == "" {
			continue
		}
		out = append(out, rememberedFact{phrase: strings.TrimSpace(el.Text), value: strings.TrimSpace(v), importance: el.Importance, updatedAt: el.UpdatedAt})
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].importance != out[j].importance {
			return out[i].importance > out[j].importance
		}
		return out[i].updatedAt.After(out[j].updatedAt)
	})
	return out
}

// ExpandRemembered puts the remembered names and places into a request:
// after "remember that my project folder is /root/projects", "create a file
// called notes.txt in my project folder" is read as "create a file called
// notes.txt in /root/projects". Whole phrases only (so "my project" never
// eats "my project folder"), the longest first, and a possessive is left
// alone.
func (m *ConceptMemory) ExpandRemembered(request string) (string, bool) {
	if m == nil || strings.TrimSpace(request) == "" {
		return request, false
	}
	facts := m.rememberedFacts()
	if len(facts) == 0 {
		return request, false
	}
	sort.SliceStable(facts, func(i, j int) bool { return len(facts[i].phrase) > len(facts[j].phrase) })
	out := request
	changed := false
	for _, f := range facts {
		re, err := regexp.Compile(`(?i)\b` + regexp.QuoteMeta(f.phrase) + `\b`)
		if err != nil {
			continue
		}
		loc := re.FindStringIndex(out)
		if loc == nil {
			continue
		}
		// "my project folder's contents" names something of the folder, not
		// the folder itself: leave it for the request to resolve.
		if loc[1] < len(out) && (out[loc[1]] == '\'' || strings.HasPrefix(out[loc[1]:], "\u2019")) {
			continue
		}
		out = out[:loc[0]] + f.value + out[loc[1]:]
		changed = true
	}
	if !changed {
		return request, false
	}
	return out, true
}

// recallRemembered finds the remembered name → value fact a question is
// about: the remembered name's content words are all in the question ("what
// is my favorite color?" → "my favorite color" → "blue"; "when is my
// meeting?" → "my meeting" → "at 3pm in room 4").
func (m *ConceptMemory) recallRemembered(question string) (phrase, value string, ok bool) {
	facts := m.rememberedFacts()
	if len(facts) == 0 {
		return "", "", false
	}
	qt := contentTokens(question)
	if len(qt) == 0 {
		return "", "", false
	}
	asked := map[string]bool{}
	for _, w := range qt {
		if !questionWords[w] {
			asked[w] = true
		}
	}
	if len(asked) == 0 {
		return "", "", false
	}
	best, bestScore := -1, 0.0
	for i, f := range facts {
		ft := contentTokens(f.phrase)
		if len(ft) == 0 {
			continue
		}
		hits := 0
		for _, w := range ft {
			for a := range asked {
				if w == a || len(w) >= 3 && (strings.Contains(a, w) || strings.Contains(w, a)) {
					hits++
					break
				}
			}
		}
		if hits == 0 || hits < len(ft) {
			continue // every word of the remembered name has to be asked about
		}
		score := float64(hits)/float64(len(ft)) + f.importance*0.01
		if score > bestScore {
			best, bestScore = i, score
		}
	}
	if best < 0 {
		return "", "", false
	}
	return facts[best].phrase, facts[best].value, true
}

// questionWords are the words a question is made of, not what it asks
// about: "what is my favorite color?" asks about the favorite color.
var questionWords = map[string]bool{
	"what": true, "when": true, "where": true, "which": true, "who": true, "how": true, "why": true,
	"do": true, "did": true, "does": true, "was": true, "were": true, "are": true, "am": true,
	"have": true, "has": true, "had": true, "will": true, "would": true, "can": true, "could": true,
	"remember": true, "recall": true, "know": true, "tell": true, "show": true, "remind": true,
	"again": true, "say": true, "said": true, "asked": true, "ask": true, "anything": true,
}

var (
	reQuestionStart = regexp.MustCompile(`(?i)^\s*(what|when|where|who|which|how|did|do|does|is|are|was|were|can|could|would|will|list|tell|show)\b`)
	// "what did you do?", "what have you done so far?", "what have you been
	// doing?"
	reAskWhatDidYouDo = regexp.MustCompile(`(?i)\bwhat\s+(?:did|have)\s+you\s+(?:just\s+|so\s+far\s+)?(?:do|done|been\s+doing)\b|\bwhat\s+did\s+you\s+do\b|\bwhat\s+you\s+did\b`)
	// "what was I doing?", "what am I doing?", "where was I?"
	reAskWhatWasIDoing = regexp.MustCompile(`(?i)\bwhat\s+(?:was|am)\s+i\s+(?:doing|working\s+on|up\s+to)\b|\bwhere\s+was\s+i\b`)
)

// memoryRecallAnswer answers a question about what the engine did or about
// what the user asked it to remember, from the task memory and semantic
// memory — never by looking at the screen for an action to take. ok is false
// when the message is not such a question (or when the question path already
// answers it).
func (r *Runner) memoryRecallAnswer() (string, bool) {
	m := r.s.Memory()
	if m == nil {
		return "", false
	}
	req := strings.TrimSpace(r.deps.Request)
	if req == "" {
		return "", false
	}
	if q := parseQuestion(req, "", ""); q != nil {
		switch q.Kind {
		case "goal", "memory", "changes", "fact":
			return "", false // answered by the question path
		}
	}
	low := strings.ToLower(req)
	if !strings.HasSuffix(req, "?") && !reQuestionStart.MatchString(low) {
		return "", false
	}
	doing := reAskWhatWasIDoing.MatchString(low)
	if reAskWhatDidYouDo.MatchString(low) || doing {
		if ans := m.recentWorkAnswer(doing); ans != "" {
			return ans, true
		}
		return "", false
	}
	// A question about something the user asked to remember ("what is my
	// favorite color?", "when is my meeting?") is answered from what was
	// kept, whatever the on-screen question parser would make of it.
	if phrase, value, ok := m.recallRemembered(req); ok {
		return fmt.Sprintf("%s is %s.", upperFirst(phrase), value), true
	}
	return "", false
}

// recentWorkAnswer answers "what did you do?" / "what was I doing?" from the
// world timeline: the tasks that finished, newest last, each with the
// request that asked for it and what came of it. Questions are not counted
// as work. When the timeline is empty (a fresh process with restored
// memory), the last task kept in semantic memory is used.
func (m *ConceptMemory) recentWorkAnswer(doing bool) string {
	if m == nil {
		return ""
	}
	type item struct{ req, summary, status string }
	m.mu.RLock()
	var items []item
	pending := ""
	for _, ev := range m.timeline {
		switch ev.Kind {
		case "task-start":
			pending = strings.TrimSpace(strings.TrimPrefix(ev.Summary, "request:"))
		case "task-end":
			if pending == "" {
				continue
			}
			req := pending
			pending = ""
			if parseQuestion(req, "", "") != nil {
				// A question is not something the engine did; an answered
				// "what did you do?" starts a new account: what is reported
				// is everything since it was last asked (a workday's session
				// is long). The question being answered now has no end yet.
				if reAskWhatDidYouDo.MatchString(strings.ToLower(req)) {
					items = nil
				}
				continue
			}
			sum, status := ev.Summary, ""
			for _, st := range []string{"completed: ", "broken: ", "canceled: "} {
				if strings.HasPrefix(sum, st) {
					sum, status = strings.TrimPrefix(sum, st), strings.TrimSuffix(st, ": ")
					break
				}
			}
			items = append(items, item{req: req, summary: sum, status: status})
		}
	}
	var lastEl *SemanticElement
	if el, ok := m.elements["last.task"]; ok && strings.TrimSpace(el.Text) != "" {
		cp := *el
		lastEl = &cp
	}
	m.mu.RUnlock()

	if len(items) == 0 && lastEl != nil {
		sum := ""
		if v, ok := lastEl.Value.(map[string]any); ok {
			sum, _ = v["summary"].(string)
		}
		// The stored summary starts with the request itself; strip that when
		// it is the same, so the answer does not say it twice.
		sum = strings.TrimSpace(strings.TrimPrefix(strings.TrimSpace(sum), strings.TrimSpace(lastEl.Text)+":"))
		items = append(items, item{req: strings.TrimSpace(lastEl.Text), summary: sum})
	}
	if len(items) == 0 {
		return ""
	}
	if doing {
		it := items[len(items)-1]
		if it.summary == "" {
			return fmt.Sprintf("You asked me to %s.", it.req)
		}
		return fmt.Sprintf("You asked me to %s — %s.", it.req, it.summary)
	}
	// A short session (three tasks or fewer) is told in full. A long one —
	// a workday with the browser, a terminal and a text editor — is told as
	// a whole: every task since the question was last asked, one compact
	// line each (what was asked, what came of it), the failed ones named as
	// such, the oldest ones dropped first when the account gets too long.
	if len(items) <= 3 {
		if len(items) == 1 {
			it := items[0]
			if it.summary == "" {
				return fmt.Sprintf("I did what you asked: %s.", it.req)
			}
			return fmt.Sprintf("I did what you asked: %s — %s.", it.req, it.summary)
		}
		var parts []string
		for i, it := range items {
			if it.summary == "" {
				parts = append(parts, fmt.Sprintf("%d) %s", i+1, it.req))
				continue
			}
			parts = append(parts, fmt.Sprintf("%d) %s — %s", i+1, it.req, it.summary))
		}
		return "So far: " + strings.Join(parts, "; ") + "."
	}
	const maxItems = 14
	older := 0
	if len(items) > maxItems {
		older, items = len(items)-maxItems, items[len(items)-maxItems:]
	}
	var parts []string
	for i, it := range items {
		outcome := shortOutcome(it.summary, it.status)
		if outcome == "" {
			parts = append(parts, fmt.Sprintf("%d) %s", i+1, it.req))
			continue
		}
		parts = append(parts, fmt.Sprintf("%d) %s — %s", i+1, it.req, outcome))
	}
	head := "Since you last asked, I did "
	if older > 0 {
		head = fmt.Sprintf("%d earlier task(s) and, since you last asked, ", older)
	}
	return head + strings.Join(parts, "; ") + "."
}

// shortOutcome condenses what came of a task to one clause for a long
// account: the first clause of its summary, cut at a sentence or a detail
// marker; a task that did not work says so with its reason.
func shortOutcome(summary, status string) string {
	summary = strings.TrimSpace(summary)
	if summary == "" {
		return ""
	}
	if status != "" && status != "completed" {
		reason := firstClause(summary)
		if reason == "" {
			return "did not work"
		}
		return "did not work (" + reason + ")"
	}
	return firstClause(summary)
}

// firstClause is the beginning of a summary up to its first detail marker
// (" — ", "; ", ": " after a few words) or sentence end, at most ~110
// characters.
func firstClause(s string) string {
	s = strings.TrimSpace(s)
	if i := strings.Index(s, ". "); i >= 0 {
		s = s[:i]
	}
	if i := strings.Index(s, " — "); i >= 0 {
		s = s[:i]
	}
	if i := strings.Index(s, "; "); i >= 0 {
		s = s[:i]
	}
	if s[len(s)-1] == '.' {
		s = s[:len(s)-1]
	}
	if len(s) > 110 {
		cut := s[:110]
		if i := strings.LastIndex(cut, " "); i > 60 {
			cut = cut[:i]
		}
		s = cut + "…"
	}
	return s
}

// answerFromMemory reports an answer read from memory as the task's result:
// the question and answer are kept (so "what did I just ask?" has an answer)
// and the answer is shown on the desktop when it can be.
func (r *Runner) answerFromMemory(ctx context.Context, text string) error {
	r.event("judge", "display", "", "a question about memory: answered from the task memory and what was kept")
	r.s.Memory().RememberElement(SemanticElement{Kind: ElemQuestion, Key: "last.question", Text: r.deps.Request, Importance: 0.4, Confidence: 0.9, Source: "user", Tier: TierShort, TaskIDs: []string{r.deps.TaskID}})
	r.s.Memory().RememberElement(SemanticElement{Kind: ElemAnswer, Key: "last.answer", Text: text, Importance: 0.5, Confidence: 0.9, Source: "engine", Tier: TierShort, TaskIDs: []string{r.deps.TaskID}})
	if shown := r.say(ctx, text); shown != "" {
		text += " (" + shown + ")"
	}
	return r.finish(executionengine.StatusCompleted, text)
}

func upperFirst(s string) string {
	s = strings.TrimSpace(s)
	if s == "" {
		return s
	}
	r := []rune(s)
	if r[0] >= 'a' && r[0] <= 'z' {
		r[0] = r[0] - 'a' + 'A'
	}
	return string(r)
}
