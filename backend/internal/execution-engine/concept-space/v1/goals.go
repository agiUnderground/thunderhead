package conceptspace

import (
	"fmt"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"time"
)

// Goal kinds: what horizon a goal lives on. A long-term goal is what the user
// is working toward over time ("organize my files", "back up every Friday"); a
// task goal is one request; its clauses are subgoals; a short-term goal is
// something to do soon or later ("remind me to ...", "later I need to ...").
const (
	GoalLongTerm  = "long-term"
	GoalTask      = "task"
	GoalShortTerm = "short-term"
	GoalSubgoal   = "subgoal"
	GoalStep      = "step"
)

// Goal statuses.
const (
	GoalActive     = "active"
	GoalInProgress = "in-progress"
	GoalWaiting    = "waiting"
	GoalBlocked    = "blocked"
	GoalMet        = "met"
	GoalFailed     = "failed"
	GoalAbandoned  = "abandoned"
)

const (
	goalShortTTL = 7 * 24 * time.Hour
	maxGoals     = 256
)

// Goal is a thing the user wants to be true: a long-term goal that outlives
// tasks, a short-term goal waiting for its time, the goal of one task, or a
// subgoal (one clause of a task). Goals form a tree: a task under a long-term
// goal is its subgoal, and the parent's progress is the share of its subgoals
// that are met. Goals are kept across tasks and restarts (durable in SQLite),
// so "continue" and "what are my goals?" have something true to answer.
type Goal struct {
	ID          string         `json:"id"`
	Kind        string         `json:"kind"`
	ParentID    string         `json:"parentId,omitempty"`
	Title       string         `json:"title"`
	Description string         `json:"description,omitempty"`
	Command     string         `json:"command,omitempty"` // the request that does it ("continue" runs it)
	ConceptID   string         `json:"conceptId,omitempty"`
	ActionID    string         `json:"actionId,omitempty"`
	ActOn       string         `json:"actOn,omitempty"`
	Params      map[string]any `json:"params,omitempty"`
	Status      string         `json:"status"`
	Priority    float64        `json:"priority,omitempty"`
	Importance  float64        `json:"importance"`
	Confidence  float64        `json:"confidence,omitempty"`
	Progress    float64        `json:"progress"`
	Recurring   bool           `json:"recurring,omitempty"`
	Horizon     string         `json:"horizon,omitempty"` // now | later | recurring
	Criteria    []string       `json:"criteria,omitempty"`
	Evidence    []string       `json:"evidence,omitempty"`
	TaskIDs     []string       `json:"taskIds,omitempty"`
	EpisodeIDs  []string       `json:"episodeIds,omitempty"`
	CreatedAt   time.Time      `json:"createdAt"`
	UpdatedAt   time.Time      `json:"updatedAt"`
	CompletedAt time.Time      `json:"completedAt,omitempty"`
	ExpiresAt   time.Time      `json:"expiresAt,omitempty"`
	Source      string         `json:"source,omitempty"` // user | engine
}

// goalIDNum extracts the number of a generated goal id ("goal-7" → 7).
func goalIDNum(id string) (int64, bool) {
	if !strings.HasPrefix(id, "goal-") {
		return 0, false
	}
	n, err := strconv.ParseInt(strings.TrimPrefix(id, "goal-"), 10, 64)
	if err != nil {
		return 0, false
	}
	return n, true
}

// CreateGoal adds a goal to memory. A long-term goal is kept forever; a task,
// subgoal or short-term goal expires after a week unless it is done first.
// A user's goal is noted on the world timeline; engine goals are not (they
// belong to the episode's own timeline).
func (m *ConceptMemory) CreateGoal(g Goal) *Goal {
	if m == nil {
		return nil
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	now := time.Now()
	m.pruneGoalsLocked(now)
	m.nextGoalID++
	if g.ID == "" {
		g.ID = fmt.Sprintf("goal-%d", m.nextGoalID)
	} else if n, ok := goalIDNum(g.ID); ok && n >= m.nextGoalID {
		m.nextGoalID = n
	}
	if g.Kind == "" {
		g.Kind = GoalShortTerm
	}
	if g.Title == "" {
		g.Title = g.Command
	}
	if g.Title == "" {
		g.Title = g.Description
	}
	if g.Title == "" {
		return nil
	}
	if g.Status == "" {
		g.Status = GoalActive
	}
	if g.Priority <= 0 {
		g.Priority = 0.5
	}
	if g.Importance <= 0 {
		g.Importance = 0.5
	}
	if g.Confidence <= 0 {
		g.Confidence = 0.8
	}
	if g.Source == "" {
		g.Source = "engine"
	}
	g.CreatedAt, g.UpdatedAt = now, now
	if g.Kind != GoalLongTerm && g.ExpiresAt.IsZero() {
		g.ExpiresAt = now.Add(goalShortTTL)
	}
	cp := g
	m.goals[g.ID] = &cp
	m.goalDirty[g.ID] = true
	delete(m.goalRemoved, g.ID)
	if g.ParentID != "" {
		m.refreshProgressLocked(g.ParentID)
	}
	if g.Kind == GoalLongTerm && g.Source == "user" {
		m.appendEventLocked(WorldEvent{At: now, Kind: "goal", ConceptID: g.ConceptID, ConceptName: g.Title, Summary: fmt.Sprintf("goal (%s): %s", g.Kind, g.Title)})
	}
	out := *m.goals[g.ID]
	return &out
}

// UpdateGoal changes a goal through fn and records it as changed. A change of
// status to met/failed completes it (progress and completion time); the
// parent's progress follows.
func (m *ConceptMemory) UpdateGoal(id string, fn func(*Goal)) *Goal {
	if m == nil || id == "" || fn == nil {
		return nil
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	g, ok := m.goals[id]
	if !ok {
		return nil
	}
	before := g.Status
	fn(g)
	g.UpdatedAt = time.Now()
	if g.Status != before {
		switch g.Status {
		case GoalMet:
			g.Progress = 1
			g.CompletedAt = time.Now()
		case GoalFailed, GoalAbandoned:
			g.CompletedAt = time.Now()
		default:
			g.CompletedAt = time.Time{}
		}
	}
	m.goalDirty[id] = true
	delete(m.goalRemoved, id)
	if g.ParentID != "" {
		m.refreshProgressLocked(g.ParentID)
	}
	if g.Status != before && g.Kind == GoalLongTerm && (g.Status == GoalMet || g.Status == GoalFailed) {
		kind := "goal-met"
		if g.Status == GoalFailed {
			kind = "goal-missed"
		}
		m.appendEventLocked(WorldEvent{At: g.UpdatedAt, Kind: kind, ConceptID: g.ConceptID, ConceptName: g.Title, Summary: fmt.Sprintf("%s: %s", g.Status, g.Title)})
	}
	cp := *g
	return &cp
}

// SetGoalStatus moves a goal to a status, noting why.
func (m *ConceptMemory) SetGoalStatus(id, status, note string) *Goal {
	return m.UpdateGoal(id, func(g *Goal) {
		g.Status = status
		if note != "" {
			g.Evidence = mergeUnique(g.Evidence, []string{note})
		}
	})
}

// CompleteGoal marks a goal met, with the evidence that confirmed it.
func (m *ConceptMemory) CompleteGoal(id, evidence string) *Goal {
	return m.SetGoalStatus(id, GoalMet, evidence)
}

// FailGoal marks a goal failed, with what went wrong.
func (m *ConceptMemory) FailGoal(id, evidence string) *Goal {
	return m.SetGoalStatus(id, GoalFailed, evidence)
}

// GetGoal returns a goal by id.
func (m *ConceptMemory) GetGoal(id string) *Goal {
	if m == nil || id == "" {
		return nil
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	if g, ok := m.goals[id]; ok {
		cp := *g
		return &cp
	}
	return nil
}

// GoalsList returns all goals, live ones first: active and in-progress by
// priority and importance, then waiting, then finished by recency.
func (m *ConceptMemory) GoalsList() []Goal {
	if m == nil {
		return nil
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	now := time.Now()
	out := make([]Goal, 0, len(m.goals))
	for _, g := range m.goals {
		if !g.ExpiresAt.IsZero() && now.After(g.ExpiresAt) && g.Kind != GoalLongTerm {
			continue
		}
		out = append(out, *g)
	}
	sort.SliceStable(out, func(i, j int) bool {
		ri, rj := goalRank(out[i].Status), goalRank(out[j].Status)
		if ri != rj {
			return ri < rj
		}
		if out[i].Priority != out[j].Priority {
			return out[i].Priority > out[j].Priority
		}
		if out[i].Importance != out[j].Importance {
			return out[i].Importance > out[j].Importance
		}
		return out[i].UpdatedAt.After(out[j].UpdatedAt)
	})
	return out
}

func goalRank(status string) int {
	switch status {
	case GoalInProgress:
		return 0
	case GoalActive:
		return 1
	case GoalBlocked:
		return 2
	case GoalWaiting:
		return 3
	case GoalFailed:
		return 4
	case GoalMet:
		return 5
	default:
		return 6
	}
}

// ChildGoals returns the subgoals of a goal in creation order.
func (m *ConceptMemory) ChildGoals(parentID string) []Goal {
	if m == nil || parentID == "" {
		return nil
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	var out []Goal
	for _, g := range m.goals {
		if g.ParentID == parentID {
			out = append(out, *g)
		}
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i].CreatedAt.Before(out[j].CreatedAt) })
	return out
}

// ActiveGoals returns the goals still in play (active, in-progress, waiting,
// blocked).
func (m *ConceptMemory) ActiveGoals() []Goal {
	return m.goalsOf(func(g *Goal) bool {
		switch g.Status {
		case GoalActive, GoalInProgress, GoalWaiting, GoalBlocked:
			return true
		}
		return false
	})
}

// LongTermGoals returns the long-term goals (active first).
func (m *ConceptMemory) LongTermGoals() []Goal {
	return m.goalsOf(func(g *Goal) bool { return g.Kind == GoalLongTerm })
}

// ShortTermGoals returns the short-term, task and subgoal goals still in play.
func (m *ConceptMemory) ShortTermGoals() []Goal {
	return m.goalsOf(func(g *Goal) bool {
		if g.Kind == GoalLongTerm {
			return false
		}
		switch g.Status {
		case GoalActive, GoalInProgress, GoalWaiting, GoalBlocked:
			return true
		}
		return false
	})
}

func (m *ConceptMemory) goalsOf(match func(*Goal) bool) []Goal {
	if m == nil {
		return nil
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	now := time.Now()
	var out []Goal
	for _, g := range m.goals {
		if !match(g) {
			continue
		}
		if !g.ExpiresAt.IsZero() && now.After(g.ExpiresAt) && g.Kind != GoalLongTerm {
			continue
		}
		out = append(out, *g)
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].Priority != out[j].Priority {
			return out[i].Priority > out[j].Priority
		}
		return out[i].UpdatedAt.After(out[j].UpdatedAt)
	})
	return out
}

// ResumableGoal returns the next goal that can be continued: a short-term,
// task or subgoal (then a long-term goal) still in play whose command the
// local resolver understands. It is what "continue" runs.
func (m *ConceptMemory) ResumableGoal(g *Graph) *Goal {
	if m == nil {
		return nil
	}
	m.mu.RLock()
	now := time.Now()
	var list []Goal
	for _, goal := range m.goals {
		if goal.Command == "" {
			continue
		}
		if goal.Status != GoalActive && goal.Status != GoalWaiting && goal.Status != GoalInProgress && goal.Status != GoalBlocked {
			continue
		}
		if !goal.ExpiresAt.IsZero() && now.After(goal.ExpiresAt) && goal.Kind != GoalLongTerm {
			continue
		}
		list = append(list, *goal)
	}
	m.mu.RUnlock()
	sort.SliceStable(list, func(i, j int) bool {
		ri, rj := resumeKindRank(list[i].Kind), resumeKindRank(list[j].Kind)
		if ri != rj {
			return ri < rj
		}
		if list[i].Priority != list[j].Priority {
			return list[i].Priority > list[j].Priority
		}
		return list[i].UpdatedAt.After(list[j].UpdatedAt)
	})
	for i := range list {
		goal := list[i]
		if isResumeRequest(goal.Command) {
			continue
		}
		if g == nil {
			return &goal
		}
		if _, ok := calcExpr(goal.Command); ok {
			return &goal
		}
		if ResolveLocalCtx(g, goal.Command, ResolveContext{}) != nil {
			return &goal
		}
	}
	return nil
}

func resumeKindRank(kind string) int {
	switch kind {
	case GoalSubgoal:
		return 0
	case GoalTask:
		return 1
	case GoalShortTerm:
		return 2
	default:
		return 3
	}
}

// recompute parent progress from the children that are not abandoned; a
// parent whose children are all met is met itself (unless it failed or was
// abandoned), and a recurring long-term goal stays active.
func (m *ConceptMemory) refreshProgressLocked(id string) {
	seen := map[string]bool{}
	for id != "" && !seen[id] {
		seen[id] = true
		g, ok := m.goals[id]
		if !ok {
			return
		}
		total, met := 0, 0
		for _, k := range m.goals {
			if k.ParentID != id || k.Status == GoalAbandoned {
				continue
			}
			total++
			if k.Status == GoalMet {
				met++
			}
		}
		if total > 0 {
			p := round(float64(met)/float64(total), 3)
			if g.Progress != p {
				g.Progress = p
				g.UpdatedAt = time.Now()
				m.goalDirty[id] = true
				delete(m.goalRemoved, id)
			}
			if met == total && g.Status != GoalFailed && g.Status != GoalAbandoned && g.Status != GoalMet {
				if g.Kind != GoalLongTerm || !g.Recurring {
					g.Status = GoalMet
					g.CompletedAt = time.Now()
					m.goalDirty[id] = true
					delete(m.goalRemoved, id)
					if g.Kind == GoalLongTerm {
						m.appendEventLocked(WorldEvent{At: g.UpdatedAt, Kind: "goal-met", ConceptID: g.ConceptID, ConceptName: g.Title, Summary: "met: " + g.Title})
					}
				}
			}
		}
		id = g.ParentID
	}
}

// EnsureGoalMention creates a goal from a stated goal, or updates the one
// already there with the same words: horizons, priority and recurrence merge,
// and the task is linked to it. Returns the goal (nil when the mention is
// empty).
func (m *ConceptMemory) EnsureGoalMention(gm GoalMention, taskID string) *Goal {
	if m == nil {
		return nil
	}
	title := strings.TrimSpace(gm.Text)
	if title == "" {
		return nil
	}
	norm := strings.ToLower(strings.Join(Tokenize(title), " "))
	m.mu.RLock()
	var existingID string
	for _, g := range m.goals {
		if g.Kind != GoalLongTerm && g.Kind != GoalShortTerm {
			continue
		}
		if strings.EqualFold(strings.Join(Tokenize(g.Title), " "), norm) {
			existingID = g.ID
			break
		}
	}
	m.mu.RUnlock()
	if existingID != "" {
		updated := m.UpdateGoal(existingID, func(g *Goal) {
			if gm.Kind == GoalLongTerm {
				g.Kind = GoalLongTerm
				g.ExpiresAt = time.Time{}
			}
			g.Recurring = g.Recurring || gm.Recurring
			if gm.Horizon != "" {
				g.Horizon = gm.Horizon
			}
			if gm.Priority > g.Priority {
				g.Priority = gm.Priority
			}
			if taskID != "" {
				g.TaskIDs = mergeUnique(g.TaskIDs, []string{taskID})
			}
			if g.Status == GoalMet && g.Recurring {
				g.Status = GoalActive
				g.CompletedAt = time.Time{}
			}
		})
		return updated
	}
	status := GoalActive
	if gm.Horizon == "later" {
		status = GoalWaiting
	}
	cmd := ""
	if !gm.Stated {
		cmd = title
	}
	return m.CreateGoal(Goal{
		Kind: gm.Kind, Title: title, Command: cmd, Horizon: gm.Horizon, Recurring: gm.Recurring,
		Priority: gm.Priority, Importance: 0.75, Confidence: 0.75, Status: status, Source: "user",
		TaskIDs: []string{taskID},
	})
}

// ApplySemantics turns the semantic reading of a message into memory: stated
// goals become goals, preferences, constraints and requests to remember
// become durable semantic elements, feedback is kept, and the important
// elements of the message are remembered with their importance. It returns
// the goals it created or updated.
func (m *ConceptMemory) ApplySemantics(f *SemanticFrame, taskID, episodeID string) []*Goal {
	if m == nil || f == nil {
		return nil
	}
	var created []*Goal
	for _, gm := range f.Goals {
		if g := m.EnsureGoalMention(gm, taskID); g != nil {
			created = append(created, g)
		}
	}
	for _, pm := range f.Preferences {
		imp := 0.75 + 0.15*pm.Strength
		m.RememberElement(SemanticElement{
			Kind: ElemPreference, Text: pm.Text, Value: map[string]any{"kind": pm.Kind, "value": pm.Value, "alternative": pm.Alternative},
			Importance: imp, Confidence: 0.85, Source: "user", Tier: TierLong, TaskIDs: []string{taskID},
		})
	}
	for _, cm := range f.Constraints {
		tier := TierShort
		imp := 0.78
		if cm.Strict {
			tier, imp = TierLong, 0.92
		}
		m.RememberElement(SemanticElement{
			Kind: ElemConstraint, Text: cm.Text, ConceptID: cm.ConceptID,
			Value:      map[string]any{"actionId": cm.ActionID, "action": cm.Action, "conceptId": cm.ConceptID, "object": cm.Object, "strict": cm.Strict},
			Importance: imp, Confidence: 0.85, Source: "user", Tier: tier, TaskIDs: []string{taskID},
		})
	}
	if f.Remember != nil {
		switch {
		case f.Remember.Forgetting:
			m.ForgetElementsMatching(f.Remember.Value)
		case f.Remember.Value != "":
			tier := TierShort
			if f.Remember.Permanent {
				tier = TierLong
			}
			m.RememberElement(SemanticElement{
				Kind: ElemInstruction, Text: f.Remember.Value, Importance: 0.92, Confidence: 0.9,
				Source: "user", Tier: tier, TaskIDs: []string{taskID},
			})
			// "remember that my project folder is /root/projects" also names a
			// place: it is kept as a name → value fact, so a later request can
			// use it ("in my project folder" → "in /root/projects") and a
			// question about it can be answered ("what is my favorite
			// color?" → blue). Remembering the name again with another value
			// updates it and keeps the old value in its revisions.
			if phrase, value, ok := parseRememberedKV(f.Remember.Value); ok {
				key := "remembered:" + strings.Join(contentTokens(phrase), " ")
				if key != "remembered:" {
					m.RememberElement(SemanticElement{
						Kind: ElemRemembered, Key: key, Text: phrase, Value: value,
						Importance: 0.92, Confidence: 0.9, Source: "user", Tier: tier, TaskIDs: []string{taskID},
					})
				}
			}
		}
	}
	if f.Feedback != nil {
		m.RememberElement(SemanticElement{
			Kind: ElemFeedback, Text: f.Feedback.Text,
			Value:      map[string]any{"verdict": f.Feedback.Verdict, "correction": f.Feedback.Correction},
			Importance: 0.6, Confidence: 0.85, Source: "user", Tier: TierShort, TaskIDs: []string{taskID},
		})
	}
	for _, el := range f.Elements {
		switch el.Role {
		case RoleGoal, RolePreference, RoleConstraint, RoleRemember, RoleFeedback:
			continue // stored above with their structured meaning
		}
		tier := TierShort
		if el.Durable && el.Importance >= 0.6 {
			tier = TierLong
		}
		m.RememberElement(SemanticElement{
			Kind: elementKind(el.Role), Text: el.Text, ConceptID: el.ConceptID,
			Importance: el.Importance, Confidence: 0.8, Source: "user", Tier: tier, TaskIDs: []string{taskID},
		})
	}
	return created
}

// LinkTaskToGoals links a task to the long-term and short-term goals it works
// toward, by the concept and action it names or by the words it shares with
// the goal. The goal's task list grows and an active goal becomes in-progress
// (a recurring goal that was met opens again). It returns the goals matched.
func (m *ConceptMemory) LinkTaskToGoals(taskID, episodeID string, f *SemanticFrame) []Goal {
	if m == nil || f == nil {
		return nil
	}
	toks := contentTokens(f.Text)
	if f.Intent != nil {
		if c, ok := f.Intent.ConceptName, true; ok {
			toks = mergeUnique(toks, contentTokens(c))
		}
	}
	for _, s := range []string{f.Roles.Name, f.Roles.Path, f.Roles.Query, f.Roles.Text, f.Roles.Value} {
		toks = mergeUnique(toks, contentTokens(s))
	}
	textNorm := strings.ToLower(strings.Join(Tokenize(f.Text), " "))
	m.mu.Lock()
	defer m.mu.Unlock()
	var out []Goal
	for _, g := range m.goals {
		if g.Kind != GoalLongTerm && g.Kind != GoalShortTerm {
			continue
		}
		if g.Status == GoalAbandoned || g.Status == GoalFailed {
			continue
		}
		if !goalMatchesLocked(g, f, toks, textNorm) {
			continue
		}
		g.TaskIDs = mergeUnique(g.TaskIDs, []string{taskID})
		if episodeID != "" {
			g.EpisodeIDs = mergeUnique(g.EpisodeIDs, []string{episodeID})
		}
		if g.Status == GoalMet && g.Recurring {
			g.Status = GoalActive
			g.CompletedAt = time.Time{}
		}
		if g.Status == GoalActive || g.Status == GoalWaiting {
			g.Status = GoalInProgress
		}
		g.UpdatedAt = time.Now()
		m.goalDirty[g.ID] = true
		delete(m.goalRemoved, g.ID)
		out = append(out, *g)
	}
	return out
}

// goalMatchesLocked reports whether a task works toward a goal: the goal's
// content words are mostly in the task, or the task names the goal's words, or
// it does the goal's action on the goal's concept.
func goalMatchesLocked(g *Goal, f *SemanticFrame, taskToks []string, textNorm string) bool {
	titleNorm := strings.ToLower(strings.Join(Tokenize(g.Title), " "))
	if titleNorm == "" {
		return false
	}
	if textNorm != "" && (strings.Contains(textNorm, titleNorm) || strings.Contains(titleNorm, textNorm)) {
		return true
	}
	goalToks := contentTokens(g.Title)
	if len(goalToks) == 0 {
		return false
	}
	inTask := map[string]bool{}
	for _, w := range taskToks {
		inTask[w] = true
	}
	hits := 0
	for _, w := range goalToks {
		for t := range inTask {
			if w == t || len(w) >= 3 && (strings.Contains(t, w) || strings.Contains(w, t)) {
				hits++
				break
			}
		}
	}
	ratio := float64(hits) / float64(len(goalToks))
	if ratio >= 0.5 || (hits >= 2 && ratio >= 0.34) {
		return true
	}
	if f.Intent != nil {
		conceptMatch := g.ConceptID != "" && (f.Intent.ConceptID == g.ConceptID || f.Intent.ActOn == g.ConceptID)
		actionMatch := g.ActionID != "" && f.Intent.ActionID == g.ActionID
		if conceptMatch && (actionMatch || g.ActionID == "") {
			return true
		}
	}
	return false
}

// pruneGoalsLocked drops expired transient goals and, above the cap, the
// oldest finished ones first, then the least important.
func (m *ConceptMemory) pruneGoalsLocked(now time.Time) {
	for id, g := range m.goals {
		if g.Kind == GoalLongTerm {
			continue
		}
		if !g.ExpiresAt.IsZero() && now.After(g.ExpiresAt) {
			m.goalRemoved[id] = true
			delete(m.goals, id)
			delete(m.goalDirty, id)
		}
	}
	if len(m.goals) <= maxGoals {
		return
	}
	type entry struct {
		id    string
		done  bool
		score float64
	}
	list := make([]entry, 0, len(m.goals))
	for id, g := range m.goals {
		done := g.Status == GoalMet || g.Status == GoalFailed || g.Status == GoalAbandoned
		list = append(list, entry{id, done, g.Importance + g.Priority*0.2})
	}
	sort.SliceStable(list, func(i, j int) bool {
		if list[i].done != list[j].done {
			return list[i].done // finished goals go first
		}
		return list[i].score < list[j].score
	})
	for i := 0; i < len(list)-maxGoals; i++ {
		if _, ok := m.goals[list[i].id]; ok {
			m.goalRemoved[list[i].id] = true
		}
		delete(m.goals, list[i].id)
		delete(m.goalDirty, list[i].id)
	}
}

var reResume = regexp.MustCompile(`(?i)^\s*(?:please\s+)?(?:continue|resume|carry\s+on|keep\s+going|go\s+on|proceed|next(?:\s+step)?|do\s+the\s+next\s+(?:thing|step|task))(?:\s+(?:please|now|where\s+i\s+left\s+off))?\s*[?.!]*\s*$`)

// isResumeRequest reports whether a message asks to continue what was left
// undone ("continue", "resume", "what's next", "next step").
func isResumeRequest(text string) bool { return reResume.MatchString(strings.TrimSpace(text)) }
