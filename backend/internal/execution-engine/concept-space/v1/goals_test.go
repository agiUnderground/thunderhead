package conceptspace

import (
	"context"
	"path/filepath"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

func TestGoalTreeAndProgress(t *testing.T) {
	m := NewConceptMemory()
	parent := m.CreateGoal(Goal{Kind: GoalTask, Title: "tidy the desktop", Command: "tidy the desktop", Status: GoalInProgress, Source: "engine"})
	if parent == nil || parent.ID == "" || parent.Progress != 0 {
		t.Fatalf("parent = %+v", parent)
	}
	sub1 := m.CreateGoal(Goal{Kind: GoalSubgoal, ParentID: parent.ID, Title: "close the terminal", Command: "close the terminal", Status: GoalInProgress, Source: "engine"})
	sub2 := m.CreateGoal(Goal{Kind: GoalSubgoal, ParentID: parent.ID, Title: "minimize the browser", Command: "minimize the browser", Status: GoalInProgress, Source: "engine"})
	if subs := m.ChildGoals(parent.ID); len(subs) != 2 {
		t.Fatalf("children = %+v", subs)
	}
	m.CompleteGoal(sub1.ID, "terminal closed")
	if p := m.GetGoal(parent.ID); p.Progress != 0.5 || p.Status != GoalInProgress {
		t.Fatalf("parent after one child = %+v", p)
	}
	m.CompleteGoal(sub2.ID, "browser minimized")
	if p := m.GetGoal(parent.ID); p.Progress != 1 || p.Status != GoalMet || p.CompletedAt.IsZero() {
		t.Fatalf("parent after both children = %+v", p)
	}
}

func TestLongTermGoalLinkingAndProgress(t *testing.T) {
	g := SeedGraph()
	m := NewConceptMemory()
	f := ParseSemantics(g, "my goal is to organize my files")
	created := m.ApplySemantics(f, "t1", "")
	if len(created) != 1 || created[0].Kind != GoalLongTerm {
		t.Fatalf("long-term goal = %+v", created)
	}
	lt := created[0]
	taskFrame := ParseSemantics(g, "search for files in Documents")
	linked := m.LinkTaskToGoals("t1", "ep-1", taskFrame)
	if len(linked) != 1 || linked[0].ID != lt.ID || linked[0].Status != GoalInProgress {
		t.Fatalf("linked = %+v (task frame intent %+v)", linked, taskFrame.Intent)
	}
	if !containsString(linked[0].TaskIDs, "t1") {
		t.Fatalf("task id not recorded: %+v", linked[0].TaskIDs)
	}
	// The task goal becomes a subgoal of the long-term one: completing it
	// finishes the long-term goal.
	sub := m.CreateGoal(Goal{Kind: GoalTask, ParentID: lt.ID, Title: "search for files in Documents", Command: "search for files in Documents", Status: GoalInProgress, Source: "engine", TaskIDs: []string{"t1"}})
	m.CompleteGoal(sub.ID, "found 2 files")
	got := m.GetGoal(lt.ID)
	if got == nil || got.Status != GoalMet || got.Progress != 1 {
		t.Fatalf("long-term goal after its task = %+v", got)
	}
	// An unrelated task does not link to it.
	if l := m.LinkTaskToGoals("t2", "", ParseSemantics(g, "open the calculator")); len(l) != 0 {
		t.Fatalf("unrelated task linked to %+v", l)
	}
}

func TestRecurringGoalStaysActive(t *testing.T) {
	g := SeedGraph()
	m := NewConceptMemory()
	created := m.ApplySemantics(ParseSemantics(g, "remember to back up my documents every Friday"), "t1", "")
	if len(created) != 1 || !created[0].Recurring || created[0].Kind != GoalLongTerm {
		t.Fatalf("recurring goal = %+v", created)
	}
	lt := created[0]
	linked := m.LinkTaskToGoals("t2", "", ParseSemantics(g, "copy my documents to the backup drive"))
	if len(linked) != 1 {
		t.Fatalf("recurring goal not linked: %+v", linked)
	}
	sub := m.CreateGoal(Goal{Kind: GoalTask, ParentID: lt.ID, Title: "copy my documents", Status: GoalInProgress, Source: "engine"})
	m.CompleteGoal(sub.ID, "copied")
	got := m.GetGoal(lt.ID)
	if got.Status == GoalMet {
		t.Fatalf("a recurring goal must not be done forever: %+v", got)
	}
	if got.Progress != 1 {
		t.Fatalf("recurring progress = %v", got.Progress)
	}
	// Next week's task is linked again and the goal is in progress.
	if again := m.LinkTaskToGoals("t3", "", ParseSemantics(g, "copy my documents to the backup drive")); len(again) != 1 || again[0].Status != GoalInProgress {
		t.Fatalf("next occurrence = %+v", again)
	}
}

func TestGoalMentionDedupe(t *testing.T) {
	g := SeedGraph()
	m := NewConceptMemory()
	m.ApplySemantics(ParseSemantics(g, "my goal is to organize my files"), "t1", "")
	created := m.ApplySemantics(ParseSemantics(g, "my goal is to organize my files"), "t2", "")
	if len(created) != 1 {
		t.Fatalf("created = %+v", created)
	}
	if long := m.LongTermGoals(); len(long) != 1 {
		t.Fatalf("the same goal stored twice: %+v", long)
	} else if len(long[0].TaskIDs) != 2 {
		t.Fatalf("task ids = %+v", long[0].TaskIDs)
	}
}

func TestResumableGoal(t *testing.T) {
	g := SeedGraph()
	m := NewConceptMemory()
	waiting := m.CreateGoal(Goal{Kind: GoalShortTerm, Title: "open firefox later", Command: "open firefox", Status: GoalWaiting, Source: "user"})
	if got := m.ResumableGoal(g); got == nil || got.ID != waiting.ID {
		t.Fatalf("resumable = %+v, want %+v", got, waiting)
	}
	// A goal whose command the resolver cannot map is not resumable.
	m2 := NewConceptMemory()
	m2.CreateGoal(Goal{Kind: GoalShortTerm, Title: "organize my life", Command: "organize my life", Status: GoalWaiting, Source: "user"})
	if got := m2.ResumableGoal(g); got != nil {
		t.Fatalf("unresolvable command resumed: %+v", got)
	}
	for _, text := range []string{"continue", "resume", "carry on", "keep going", "next step"} {
		if !isResumeRequest(text) {
			t.Errorf("%q should ask to resume", text)
		}
	}
	for _, text := range []string{"continue reading", "open the next window", "resume the download", "what's next?", "what should I do next?"} {
		if isResumeRequest(text) {
			t.Errorf("%q is not a resume request", text)
		}
	}
	// "what's next?" asks about the next goal instead of running it.
	if q := parseQuestion("what's next?", "", ""); q == nil || q.Kind != "goal" || q.Query != "next" {
		t.Errorf("what's next? question = %+v", q)
	}
}

func TestResumeRequestPicksGoalAndLinksIt(t *testing.T) {
	s := newTestSpace(t)
	s.Memory().ApplySemantics(ParseSemantics(s.Graph(), "remember to update the system later"), "t1", "")
	// The reminder is a waiting short-term goal with a runnable command.
	cmd, goal, ok, _ := resumeRequest(s)
	if !ok || goal == nil || cmd == "" {
		t.Fatalf("resumeRequest = %q %+v ok=%v", cmd, goal, ok)
	}
	if goal.Status != GoalInProgress {
		t.Errorf("resumed goal status = %s, want in-progress", goal.Status)
	}
	// With nothing left to resume the message says what goals there are.
	s2 := newTestSpace(t)
	_, _, ok, msg := resumeRequest(s2)
	if ok || !strings.Contains(msg, "No goals") {
		t.Errorf("empty resume = ok=%v msg=%q", ok, msg)
	}
}

func TestGoalPersistenceAndResumeAcrossRestart(t *testing.T) {
	g := SeedGraph()
	path := filepath.Join(t.TempDir(), "space.db")
	s, err := Open(path, "")
	if err != nil {
		t.Fatal(err)
	}
	m := s.Memory()
	created := m.ApplySemantics(ParseSemantics(g, "my goal is to organize my files"), "t1", "")
	if len(created) != 1 {
		t.Fatalf("created = %+v", created)
	}
	waiting := m.CreateGoal(Goal{Kind: GoalShortTerm, Title: "update the system later", Command: "update the system", Status: GoalWaiting, Source: "user"})
	if err := s.Close(); err != nil {
		t.Fatal(err)
	}
	s2, err := Open(path, "")
	if err != nil {
		t.Fatal(err)
	}
	defer s2.Close()
	m2 := s2.Memory()
	long := m2.LongTermGoals()
	if len(long) != 1 || long[0].ID != created[0].ID {
		t.Fatalf("long-term goals after restart = %+v", long)
	}
	got := m2.ResumableGoal(s2.Graph())
	if got == nil || got.ID != waiting.ID || got.Command != "update the system" {
		t.Fatalf("resumable after restart = %+v", got)
	}
}

func TestGoalAndMemoryQuestionsAnswered(t *testing.T) {
	s := newTestSpace(t)
	m := s.Memory()
	g := s.Graph()
	m.ApplySemantics(ParseSemantics(g, "my goal is to organize my files"), "t1", "")
	m.ApplySemantics(ParseSemantics(g, "remember that the spare key is under the blue pot"), "t1", "")
	m.ApplySemantics(ParseSemantics(g, "never close the terminal"), "t1", "")
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "q1", Request: "what are my goals?", Reporter: rep, NoSentinel: true})

	ans := r.goalAnswer(&Question{Kind: "goal"})
	if !strings.Contains(ans, "organize my files") || !strings.Contains(ans, "Long-term goals") {
		t.Fatalf("goal answer = %q", ans)
	}
	ans = r.memoryAnswer(&Question{Kind: "memory", Text: "what did I ask you to remember?"})
	if !strings.Contains(ans, "spare key") || !strings.Contains(ans, "never close the terminal") {
		t.Fatalf("memory answer = %q", ans)
	}
	ans = r.memoryAnswer(&Question{Kind: "memory", Text: "what do you know about the spare key?"})
	if !strings.Contains(ans, "spare key") {
		t.Fatalf("recall answer = %q", ans)
	}
	// After a task, "what was I doing?" reports it.
	r.ep.Request = "open the calculator"
	r.ep.Target = &Resolution{ConceptID: "desktop.calculator", ActionID: "act.open"}
	r.ep.Outcome = executionengine.StatusCompleted
	r.ep.Summary = "calculator opened"
	r.recordTaskMemory()
	ans = r.memoryAnswer(&Question{Kind: "memory", Text: "what was I doing?"})
	if !strings.Contains(ans, "open the calculator") || !strings.Contains(ans, "calculator opened") {
		t.Fatalf("last task answer = %q", ans)
	}
	ans = r.goalAnswer(&Question{Kind: "goal", Query: "next"})
	if !strings.Contains(ans, "Next:") && !strings.Contains(ans, "goals") && !strings.Contains(ans, "No goals") {
		t.Fatalf("next answer = %q", ans)
	}
}

func TestFinishSemanticTask(t *testing.T) {
	s := newTestSpace(t)
	rep := &fakeReporter{}
	task := &executionengine.Task{ID: "t-remember", Message: "remember that the printer is on the second floor"}
	deps := &executionengine.Dependencies{Reporter: rep}
	msg := task.Message
	frame := ParseSemantics(s.Graph(), msg)
	if !semanticOnlyKind(frame) {
		t.Fatalf("frame kind = %s, want semantic-only", frame.Kind)
	}
	if err := finishSemanticTask(s, task, deps, msg, frame, ""); err != nil {
		t.Fatalf("finishSemanticTask: %v", err)
	}
	if rep.status != executionengine.StatusCompleted || !strings.Contains(rep.detail, "Remembered") {
		t.Fatalf("reporter status=%q detail=%q", rep.status, rep.detail)
	}
	ins := s.Memory().ElementsOfKind(ElemInstruction)
	if len(ins) != 1 || !strings.Contains(ins[0].Text, "printer") || ins[0].Tier != TierLong {
		t.Fatalf("remembered elements = %+v", ins)
	}
	tl := s.Memory().Snapshot().Timeline
	if len(tl) < 2 || tl[len(tl)-1].Kind != "task-end" || tl[0].Kind != "task-start" {
		t.Fatalf("timeline not bracketed: %+v", tl)
	}

	// A goal statement creates a goal and answers without acting.
	rep2 := &fakeReporter{}
	task2 := &executionengine.Task{ID: "t-goal", Message: "my goal is to organize my files"}
	frame2 := ParseSemantics(s.Graph(), task2.Message)
	if err := finishSemanticTask(s, task2, &executionengine.Dependencies{Reporter: rep2}, task2.Message, frame2, ""); err != nil {
		t.Fatalf("finishSemanticTask(goal): %v", err)
	}
	if rep2.status != executionengine.StatusCompleted || !strings.Contains(rep2.detail, "Goal noted") {
		t.Fatalf("goal status=%q detail=%q", rep2.status, rep2.detail)
	}
	if long := s.Memory().LongTermGoals(); len(long) != 1 || !strings.Contains(long[0].Title, "organize my files") {
		t.Fatalf("long-term goals = %+v", long)
	}
}

func TestStoredConstraintBlocksForbiddenAction(t *testing.T) {
	s := newTestSpace(t)
	g := s.Graph()
	s.Memory().ApplySemantics(ParseSemantics(g, "never close the terminal"), "t1", "")
	if c := s.Memory().ConstraintBlocks("act.close", "desktop.terminal"); c == nil || !strings.Contains(c.Text, "terminal") {
		t.Fatalf("constraint should block closing the terminal: %+v", c)
	}
	if c := s.Memory().ConstraintBlocks("act.close", "desktop.window"); c != nil {
		t.Fatalf("constraint must not block closing another window: %+v", c)
	}
	if c := s.Memory().ConstraintBlocks("act.open", "desktop.terminal"); c != nil {
		t.Fatalf("constraint must not block opening the terminal: %+v", c)
	}
	// The runner refuses the forbidden command before touching the screen.
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "t2", Request: "close the terminal", Reporter: rep, NoSentinel: true})
	_ = r.Run(context.Background())
	if rep.status != executionengine.StatusBroken || !strings.Contains(rep.detail, "never close the terminal") {
		t.Fatalf("status=%q detail=%q", rep.status, rep.detail)
	}
	// Forgetting the constraint lets the command through again (to the point
	// where it needs a screen).
	if n := s.Memory().ForgetElementsMatching("terminal"); n == 0 {
		t.Fatal("constraint not forgotten")
	}
	if c := s.Memory().ConstraintBlocks("act.close", "desktop.terminal"); c != nil {
		t.Fatalf("constraint still blocks after forgetting: %+v", c)
	}
}

func TestGoalExpiryPrunesTransientOnly(t *testing.T) {
	m := NewConceptMemory()
	old := m.CreateGoal(Goal{Kind: GoalSubgoal, Title: "old step", Status: GoalFailed, Source: "engine"})
	long := m.CreateGoal(Goal{Kind: GoalLongTerm, Title: "forever goal", Status: GoalActive, Source: "user"})
	m.mu.Lock()
	m.goals[old.ID].ExpiresAt = time.Now().Add(-time.Hour)
	m.goals[long.ID].ExpiresAt = time.Now().Add(-time.Hour) // even if set, a long-term goal never expires
	m.pruneGoalsLocked(time.Now())
	m.mu.Unlock()
	if m.GetGoal(old.ID) != nil {
		t.Fatal("expired transient goal was kept")
	}
	if m.GetGoal(long.ID) == nil {
		t.Fatal("long-term goal was pruned")
	}
}
