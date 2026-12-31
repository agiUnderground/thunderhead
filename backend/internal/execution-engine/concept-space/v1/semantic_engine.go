package conceptspace

import (
	"fmt"
	"strings"

	executionengine "thunderhead/internal/execution-engine"
)

// semanticOnlyKind reports whether a message only states something to keep —
// a goal, a preference, a constraint, a request to remember, feedback. Such
// a message is applied to semantic memory and answered; nothing is done on
// the desktop for it.
func semanticOnlyKind(f *SemanticFrame) bool {
	if f == nil {
		return false
	}
	switch f.Kind {
	case SemGoal, SemPreference, SemConstraint, SemRemember, SemFeedback:
		return true
	}
	return false
}

// semanticConfirmation is the answer to a message that was kept, not done:
// it says what was remembered so the user knows it took.
func semanticConfirmation(f *SemanticFrame, created []*Goal) string {
	if f == nil {
		return "Noted."
	}
	switch f.Kind {
	case SemRemember:
		if f.Remember != nil {
			if f.Remember.Forgetting {
				return fmt.Sprintf("Forgotten: %s", f.Remember.Value)
			}
			if f.Remember.Value != "" {
				return fmt.Sprintf("Remembered: %s", f.Remember.Value)
			}
		}
		return "Noted."
	case SemPreference:
		if len(f.Preferences) > 0 {
			return "Preference remembered: " + f.Preferences[0].Text + "."
		}
		return "Preference remembered."
	case SemConstraint:
		if len(f.Constraints) > 0 {
			return "Understood — I will not do that: " + f.Constraints[0].Text + "."
		}
		return "Understood; that is noted as a constraint."
	case SemFeedback:
		if f.Feedback != nil && f.Feedback.Verdict == "right" {
			return "Glad that was right."
		}
		if f.Feedback != nil && f.Feedback.Verdict == "stop" {
			return "Stopped."
		}
		return "Feedback noted."
	case SemGoal:
		var items []string
		for i, g := range created {
			if i >= 4 {
				break
			}
			label := "short-term"
			if g.Kind == GoalLongTerm {
				label = "long-term"
			}
			if g.Recurring {
				label += ", recurring"
			}
			items = append(items, fmt.Sprintf("%s (%s)", g.Title, label))
		}
		if len(items) == 0 {
			for i, gm := range f.Goals {
				if i >= 4 {
					break
				}
				label := "short-term"
				if gm.Kind == GoalLongTerm {
					label = "long-term"
				}
				items = append(items, fmt.Sprintf("%s (%s)", gm.Text, label))
			}
		}
		if len(items) == 0 {
			return "Goal noted."
		}
		return "Goal noted: " + strings.Join(items, "; ") + "."
	}
	return "Noted."
}

// finishSemanticTask records a task that only deposited something in memory:
// it is bracketed on the world timeline like any task, applied to semantic
// memory between the brackets, and ends completed with the confirmation.
func finishSemanticTask(s *Space, task *executionengine.Task, deps *executionengine.Dependencies, request string, frame *SemanticFrame, msg string) error {
	r := NewRunner(RunnerDeps{Space: s, TaskID: task.ID, Request: request, Context: request, Reporter: deps.Reporter, NoSentinel: true})
	r.ep.Semantics = frame
	r.s.Memory().RecordEvent("task-start", "", "", fmt.Sprintf("request: %s", request), 0)
	created := s.Memory().ApplySemantics(frame, task.ID, r.ep.ID)
	if msg == "" {
		msg = semanticConfirmation(frame, created)
	}
	return r.finish(executionengine.StatusCompleted, msg)
}

// resumeRequest returns the command a "continue"/"resume" message stands
// for: the command of the next goal left undone (marked in-progress). When
// there is none, ok is false and msg says what the remembered goals are.
func resumeRequest(s *Space) (cmd string, goal *Goal, ok bool, msg string) {
	m := s.Memory()
	if g := m.ResumableGoal(s.graph); g != nil {
		updated := m.UpdateGoal(g.ID, func(gg *Goal) { gg.Status = GoalInProgress })
		if updated == nil {
			updated = g
		}
		return g.Command, updated, true, ""
	}
	return "", nil, false, goalSummaryText(m)
}

// goalSummaryText is the plain-text answer to "what are my goals?".
func goalSummaryText(m *ConceptMemory) string {
	if m == nil {
		return "No goals are remembered yet."
	}
	long := m.LongTermGoals()
	short := m.ShortTermGoals()
	var parts []string
	if len(long) > 0 {
		var items []string
		for i, g := range long {
			if i >= 6 {
				break
			}
			items = append(items, fmt.Sprintf("%s (%s%s)", g.Title, g.Status, goalProgressSuffix(g)))
		}
		parts = append(parts, "Long-term goals: "+strings.Join(items, "; ")+".")
	}
	if len(short) > 0 {
		var items []string
		for i, g := range short {
			if i >= 6 {
				break
			}
			items = append(items, fmt.Sprintf("%s (%s)", g.Title, g.Status))
		}
		parts = append(parts, "Short-term goals: "+strings.Join(items, "; ")+".")
	}
	if len(parts) == 0 {
		return "No goals are remembered yet."
	}
	return strings.Join(parts, " ")
}

func goalProgressSuffix(g Goal) string {
	if g.Progress > 0 && g.Progress < 1 {
		return fmt.Sprintf(", %d%% done", int(g.Progress*100+0.5))
	}
	if g.Progress >= 1 && g.Status != GoalMet {
		return ", all steps done"
	}
	return ""
}

// taskGoalFor creates the goal of a task. A task that works toward a
// long-term goal becomes one of its subgoals (so the long-term goal's
// progress follows), and a recurring goal that was met opens again.
func taskGoalFor(s *Space, taskID, request string, frame *SemanticFrame) *Goal {
	if frame != nil && frame.Kind == SemQuestion {
		return nil // a question is not a task to achieve
	}
	m := s.Memory()
	parent := ""
	if frame != nil {
		for _, g := range m.LinkTaskToGoals(taskID, "", frame) {
			if g.Kind == GoalLongTerm {
				parent = g.ID
				break
			}
		}
	}
	imp, prio := 0.5, 0.5
	if frame != nil {
		imp = round(clamp(frame.Importance, 0.3, 1.0), 3)
		prio = imp
	}
	g := Goal{Kind: GoalTask, ParentID: parent, Title: request, Command: request, Status: GoalInProgress, Priority: prio, Importance: imp, Source: "engine", TaskIDs: []string{taskID}}
	if frame != nil && frame.Intent != nil {
		g.ActionID, g.ConceptID, g.ActOn = frame.Intent.ActionID, frame.Intent.ConceptID, frame.Intent.ActOn
	}
	return m.CreateGoal(g)
}

// subgoalFor makes one clause of a task a subgoal of the task goal. A clause
// that states a goal already known by its words reuses that goal instead of
// storing the same intent twice.
func subgoalFor(s *Space, taskID string, taskGoal *Goal, clause string, frame *SemanticFrame) *Goal {
	if taskGoal == nil {
		return nil
	}
	m := s.Memory()
	normClause := strings.ToLower(strings.Join(Tokenize(clause), " "))
	if frame != nil {
		for _, gm := range frame.Goals {
			normGoal := strings.ToLower(strings.Join(Tokenize(gm.Text), " "))
			if normGoal == "" || !(normGoal == normClause || strings.Contains(normClause, normGoal)) {
				continue
			}
			for _, g := range m.ShortTermGoals() {
				if strings.ToLower(strings.Join(Tokenize(g.Title), " ")) != normGoal {
					continue
				}
				m.UpdateGoal(g.ID, func(gg *Goal) {
					gg.ParentID = taskGoal.ID
					if gg.Status == GoalActive || gg.Status == GoalWaiting {
						gg.Status = GoalInProgress
					}
				})
				if u := m.GetGoal(g.ID); u != nil {
					return u
				}
			}
		}
	}
	g := Goal{Kind: GoalSubgoal, ParentID: taskGoal.ID, Title: clause, Command: clause, Status: GoalInProgress, Priority: 0.5, Importance: 0.5, Source: "engine", TaskIDs: []string{taskID}}
	if frame != nil && frame.Intent != nil {
		g.ActionID, g.ConceptID, g.ActOn = frame.Intent.ActionID, frame.Intent.ConceptID, frame.Intent.ActOn
	}
	return m.CreateGoal(g)
}

// completeGoalIf marks a goal met or failed (nil-safe: a question has no
// goal).
func completeGoalIf(m *ConceptMemory, g *Goal, evidence string) {
	if m != nil && g != nil {
		m.CompleteGoal(g.ID, evidence)
	}
}

func failGoalIf(m *ConceptMemory, g *Goal, evidence string) {
	if m != nil && g != nil {
		m.FailGoal(g.ID, evidence)
	}
}

// recordTaskMemory keeps what the task was and what it named in semantic
// memory: "what was I doing?" and "the folder I created" have something to
// read afterwards.
func (r *Runner) recordTaskMemory() {
	m := r.s.Memory()
	if m == nil {
		return
	}
	target, action := "", ""
	if r.ep.Target != nil {
		target, action = r.ep.Target.ConceptID, r.ep.Target.ActionID
	}
	// A question is not a task the user gave: "what was I doing?" / "what
	// did you do?" still have the last thing that was asked of the engine.
	// The last task is durable (one element, always under the same key), so
	// the question is answered after a restart too.
	isQuestion := (r.ep.Semantics != nil && r.ep.Semantics.Kind == SemQuestion) || (r.ep.Target != nil && r.ep.Target.ActionID == "act.ask")
	if !isQuestion {
		m.RememberElement(SemanticElement{
			Kind: ElemTask, Key: "last.task", Text: r.ep.Request,
			Value:      map[string]any{"outcome": r.ep.Outcome, "summary": r.ep.Summary, "conceptId": target, "actionId": action},
			Importance: 0.5, Confidence: 0.9, Source: "engine", Tier: TierLong, TaskIDs: []string{r.deps.TaskID},
		})
	}
	if res := r.ep.Target; res != nil {
		for _, k := range []string{"name", "path", "query", "text", "value"} {
			v, ok := res.Params[k].(string)
			if !ok || strings.TrimSpace(v) == "" {
				continue
			}
			tier := TierLong
			imp := 0.75
			switch k {
			case "text", "value":
				tier, imp = TierShort, 0.55
			}
			m.RememberElement(SemanticElement{
				Kind: ElemValue, Text: v, ConceptID: res.ConceptID, Importance: imp, Confidence: 0.85,
				Source: "action", Tier: tier, TaskIDs: []string{r.deps.TaskID},
				Evidence: []string{res.ActionID + " " + k},
			})
		}
	}
}

// hostPointer reports whether the runner drives the real pointer: only a host
// actuator has a pointer to park. A fake actuator (tests) has none, and
// moving the host's X pointer for it would drive the real desktop.
func hostPointer(a Actuator) bool {
	switch a.(type) {
	case HostActuator, *HostActuator:
		return true
	}
	return false
}
