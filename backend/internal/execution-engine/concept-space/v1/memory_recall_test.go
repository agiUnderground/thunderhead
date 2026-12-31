package conceptspace

import (
	"context"
	"fmt"
	"image"
	"os"
	"path/filepath"
	"strings"
	"testing"

	executionengine "thunderhead/internal/execution-engine"
)

// applyRemember reads a message and keeps what it states, as Engine.Run
// does for a message that only asks to remember something.
func applyRemember(t *testing.T, s *Space, text string) {
	t.Helper()
	frame := ParseSemantics(s.Graph(), text)
	if !semanticOnlyKind(frame) {
		t.Fatalf("%q is not a semantic-only message (kind %s)", text, frame.Kind)
	}
	s.Memory().ApplySemantics(frame, "t-remember", "")
}

// "remember that my project folder is /root/projects" names a place: a later
// task that says "in my project folder" is read with the real path in it.
func TestRememberedPlaceIsSubstitutedIntoTask(t *testing.T) {
	s := newTestSpace(t)
	applyRemember(t, s, "remember that my project folder is /root/projects")

	expanded, ok := s.Memory().ExpandRemembered("create a file called notes.txt in my project folder")
	if !ok {
		t.Fatal("the remembered place was not substituted into the task")
	}
	if expanded != "create a file called notes.txt in /root/projects" {
		t.Fatalf("expanded = %q", expanded)
	}
	// The task the engine would read resolves with the real path.
	res := ResolveLocalCtx(s.Graph(), expanded, ResolveContext{})
	if res == nil || res.Params["path"] != "/root/projects" {
		t.Fatalf("resolution = %+v", res)
	}
	if res.Params["name"] != "notes.txt" {
		t.Fatalf("name = %v, want notes.txt", res.Params["name"])
	}
	// A phrase that is only part of the remembered one is left alone: "my
	// project" does not mean /root/projects on its own.
	if _, ok := s.Memory().ExpandRemembered("create a folder in my project"); ok {
		t.Error("a partial phrase was substituted")
	}
	// Another remembered name is not touched by this one.
	if _, ok := s.Memory().ExpandRemembered("open the file manager"); ok {
		t.Error("an unrelated request was rewritten")
	}
	// A possessive is not the place itself.
	if got, ok := s.Memory().ExpandRemembered("show me my project folder's contents"); ok || strings.Contains(got, "/root/projects") {
		t.Errorf("possessive was expanded: %q", got)
	}
}

// A question about something the user asked to remember is answered from
// what was kept: "what is my favorite color?" → blue; "when is my meeting?"
// → at 3pm in room 4; "where is my project folder?" → /root/projects.
func TestRememberedFactsAnswered(t *testing.T) {
	s := newTestSpace(t)
	applyRemember(t, s, "remember that my favorite color is blue")
	applyRemember(t, s, "remember that my meeting is at 3pm in room 4")
	applyRemember(t, s, "remember that my project folder is /root/projects")

	cases := map[string]string{
		"what is my favorite color?":  "blue",
		"what's my favorite color?":   "blue",
		"when is my meeting?":         "3pm",
		"where is my project folder?": "/root/projects",
		"do you remember my meeting?": "meeting", // the question path answers (memoryAnswer)
	}
	for q, want := range cases {
		r := NewRunner(RunnerDeps{Space: s, TaskID: "q", Request: q, Reporter: &fakeReporter{}, NoSentinel: true})
		ans, ok := r.memoryRecallAnswer()
		if strings.HasPrefix(q, "do you remember") {
			// "do you remember ..." is a memory question of the question path,
			// not one of the recalled-fact questions.
			if ok {
				t.Errorf("%q was answered by the recall shortcut: %q", q, ans)
			}
			continue
		}
		if !ok {
			t.Errorf("%q: no answer from memory", q)
			continue
		}
		if !strings.Contains(strings.ToLower(ans), strings.ToLower(want)) {
			t.Errorf("%q → %q, want it to mention %q", q, ans, want)
		}
	}
	// A question about something never remembered is left to the question
	// path (the screen): it is not answered from an unrelated remembered name.
	r := NewRunner(RunnerDeps{Space: s, TaskID: "q", Request: "what is the background color?", Reporter: &fakeReporter{}, NoSentinel: true})
	if ans, ok := r.memoryRecallAnswer(); ok {
		t.Errorf("unrelated question answered from memory: %q", ans)
	}
	// "what did you do?" is answered from the task memory, not the screen.
	r = NewRunner(RunnerDeps{Space: s, TaskID: "q", Request: "what did you do so far?", Reporter: &fakeReporter{}, NoSentinel: true})
	if ans, ok := r.memoryRecallAnswer(); ok {
		t.Errorf("nothing was done yet, but got %q", ans)
	}
}

// Remembering a name again with another value updates it and keeps the old
// value in its revisions.
func TestRememberedFactRevisionOnUpdate(t *testing.T) {
	s := newTestSpace(t)
	applyRemember(t, s, "remember that my favorite color is blue")
	applyRemember(t, s, "remember that my favorite color is red")

	r := NewRunner(RunnerDeps{Space: s, TaskID: "q", Request: "what is my favorite color?", Reporter: &fakeReporter{}, NoSentinel: true})
	ans, ok := r.memoryRecallAnswer()
	if !ok || !strings.Contains(ans, "red") || strings.Contains(ans, "blue") {
		t.Fatalf("answer = %q ok=%v, want the latest value (red)", ans, ok)
	}
	revs := s.Memory().Revisions().List(RevScopeElement, "remembered:favorite color")
	if len(revs) < 2 {
		t.Fatalf("revisions = %+v, want the creation and the update", revs)
	}
	foundOld := false
	for _, rv := range revs {
		for _, c := range rv.Changes {
			if c.Field == "value" && c.Old == "blue" && c.New == "red" {
				foundOld = true
			}
		}
	}
	if !foundOld {
		t.Fatalf("no revision records blue → red: %+v", revs)
	}
}

// "what did you do?" / "what was I doing?" are answered from the world
// timeline: the requests that were done and what came of them; questions are
// not counted as work.
func TestWhatDidYouDoFromTimeline(t *testing.T) {
	s := newTestSpace(t)
	m := s.Memory()
	m.RecordEvent("task-start", "", "", "request: what time is it?", 0)
	m.RecordEvent("task-end", "display", "display", "completed: The clock shows 12:00.", 10)
	m.RecordEvent("task-start", "", "", "request: open a terminal", 0)
	m.RecordEvent("task-end", "desktop.terminal", "terminal", "completed: open a terminal: xfce4-terminal started, window confirmed", 1500)

	ans := m.recentWorkAnswer(false)
	if !strings.Contains(ans, "open a terminal") || !strings.Contains(ans, "xfce4-terminal") {
		t.Fatalf("what did you do = %q", ans)
	}
	if strings.Contains(ans, "what time") {
		t.Fatalf("a question was reported as work: %q", ans)
	}
	ans = m.recentWorkAnswer(true)
	if !strings.Contains(ans, "You asked me to open a terminal") {
		t.Fatalf("what was I doing = %q", ans)
	}
	// The runner answers it from memory without looking at the screen.
	r := NewRunner(RunnerDeps{Space: s, TaskID: "q", Request: "what did you do?", Reporter: &fakeReporter{}, NoSentinel: true})
	got, ok := r.memoryRecallAnswer()
	if !ok || !strings.Contains(got, "open a terminal") {
		t.Fatalf("memoryRecallAnswer = %q ok=%v", got, ok)
	}

	// In a fresh memory (no timeline) the last task kept in semantic memory
	// is the answer.
	m2 := NewConceptMemory()
	m2.RememberElement(SemanticElement{Kind: ElemTask, Key: "last.task", Text: "open the file manager",
		Value: map[string]any{"outcome": "completed", "summary": "open the file manager: thunar window on screen"}, Importance: 0.5, Source: "engine", Tier: TierShort})
	got = m2.recentWorkAnswer(false)
	if !strings.Contains(got, "open the file manager") || !strings.Contains(got, "thunar") {
		t.Fatalf("last task answer = %q", got)
	}
}

// A question is not a task the user gave: answering it does not overwrite
// the last task that "what was I doing?" / "what did you do?" report.
func TestQuestionDoesNotReplaceLastTask(t *testing.T) {
	s := newTestSpace(t)
	rep := &fakeReporter{}
	done := NewRunner(RunnerDeps{Space: s, TaskID: "t1", Request: "open a terminal", Reporter: rep, NoSentinel: true})
	done.ep.Outcome = executionengine.StatusCompleted
	done.ep.Summary = "open a terminal: window confirmed"
	done.ep.Target = &Resolution{ConceptID: "desktop.terminal", ActionID: "act.open"}
	done.recordTaskMemory()

	q := NewRunner(RunnerDeps{Space: s, TaskID: "t2", Request: "what is my favorite color?", Reporter: rep, NoSentinel: true})
	q.ep.Target = &Resolution{ConceptID: "display", ActionID: "act.ask"}
	q.ep.Outcome = executionengine.StatusCompleted
	q.ep.Summary = "My favorite color is blue."
	q.recordTaskMemory()

	el, ok := s.Memory().RecentElement("last.task")
	if !ok || el.Text != "open a terminal" {
		t.Fatalf("last.task = %q (%v), want the task before the question", el.Text, ok)
	}
	// The last task is durable: it survives a restart (drained to SQLite).
	els, _, _, _ := s.Memory().DrainSemanticDirty()
	durable := false
	for _, e := range els {
		if e.Key == "last.task" && e.Text == "open a terminal" {
			durable = true
		}
	}
	if !durable {
		t.Fatalf("last.task was not durable: drained %+v", els)
	}
	// ... and a restored memory answers from it when the timeline is empty.
	restored := NewConceptMemory()
	restored.RestoreSemantic(els, nil)
	q2 := NewRunner(RunnerDeps{Space: s, TaskID: "q", Request: "what was I doing?", Reporter: &fakeReporter{}, NoSentinel: true})
	if ans := restored.recentWorkAnswer(true); !strings.Contains(ans, "open a terminal") {
		t.Fatalf("restored memory answer = %q", ans)
	}
	_ = q2
}

// "remember that my favorite color is blue" is a statement, not a follow-up:
// its "that" is not the previous request's window ("file manager"), even
// right after a task about the file manager.
func TestRememberStatementIsNotAFollowup(t *testing.T) {
	s := newTestSpace(t)
	SetDefault(s)
	defer SetDefault(nil)
	defer s.StopCrashWatch()
	d := newWD()
	sess := &wdSession{d: d, act: &wdActuator{fakeActuator: fakeActuator{}, d: d}}
	rep := &fakeReporter{}
	task := &executionengine.Task{ID: "t-rem", Message: "remember that my favorite color is blue",
		PreviousMessage: "create a file called notes.txt in my project folder"}
	if err := (Engine{}).Run(context.Background(), task, &executionengine.Dependencies{Reporter: rep, Session: sess}); err != nil {
		t.Fatalf("Run: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status=%q detail=%q", rep.status, rep.detail)
	}
	if !strings.Contains(rep.detail, "my favorite color is blue") || strings.Contains(rep.detail, "file manager") {
		t.Fatalf("remember confirmation = %q, want the statement kept as asked", rep.detail)
	}
	if el := s.Memory().ElementsOfKind(ElemRemembered); len(el) == 0 || el[0].Value != "blue" {
		t.Fatalf("remembered facts = %+v", s.Memory().ElementsOfKind(ElemRemembered))
	}
}

// wdSession exposes a fake window-manager desktop as an execution-engine
// Session (the engine's Run reads the screen and the window list through it).
type wdSession struct {
	d   *wdDesktop
	act Actuator
}

func (s *wdSession) CaptureScreenshot(ctx context.Context) (image.Image, error) {
	return s.d.screen(), nil
}
func (s *wdSession) CursorPosition() (int, int)          { return 0, 0 }
func (s *wdSession) CursorPositionJSON() (string, error) { return `{"x":0,"y":0}`, nil }
func (s *wdSession) WindowsJSON(ctx context.Context) (string, error) {
	return s.d.windowsJSON(), nil
}
func (s *wdSession) PrepareArtifactsDir(taskID string) (string, error) {
	return os.MkdirTemp("", "wd-session-*")
}
func (s *wdSession) TaskActuator() Actuator { return s.act }

// A finished task's goals and what it kept are written before the task ends:
// a restart right after it does not bring the goal back "in-progress" nor
// lose a remembered fact.
func TestTaskMemoryPersistsAcrossRestart(t *testing.T) {
	path := filepath.Join(t.TempDir(), "space.db")
	s, err := Open(path, "1920x1080")
	if err != nil {
		t.Fatal(err)
	}
	SetDefault(s)
	defer SetDefault(nil)
	defer s.StopCrashWatch()

	run := func(task *executionengine.Task, d *wdDesktop, act Actuator) {
		t.Helper()
		sess := &wdSession{d: d, act: act}
		rep := &fakeReporter{}
		if err := (Engine{}).Run(context.Background(), task, &executionengine.Dependencies{Reporter: rep, Session: sess}); err != nil {
			t.Fatalf("%s: %v", task.Message, err)
		}
		if rep.status != executionengine.StatusCompleted {
			t.Fatalf("%s: status=%q detail=%q", task.Message, rep.status, rep.detail)
		}
	}
	d := newWD()
	act := &wdTermActuator{wdActuator: wdActuator{fakeActuator: fakeActuator{}, d: d}}
	run(&executionengine.Task{ID: "p1", Message: "never close the terminal window"}, d, act)
	run(&executionengine.Task{ID: "p2", Message: "remember that my favorite color is blue"}, d, act)
	run(&executionengine.Task{ID: "p3", Message: "open a terminal"}, d, act)

	if err := s.Close(); err != nil {
		t.Fatalf("close: %v", err)
	}
	s2, err := Open(path, "1920x1080")
	if err != nil {
		t.Fatal(err)
	}
	defer s2.Close()
	// The task goal and its subgoal are met, not left in-progress.
	goals := s2.Memory().GoalsList()
	if len(goals) == 0 {
		t.Fatal("no goals after restart")
	}
	for _, g := range goals {
		if g.Kind == GoalTask || g.Kind == GoalSubgoal {
			if g.Title == "open a terminal" && g.Status != GoalMet {
				t.Errorf("goal %s %q is %s after restart, want met", g.ID, g.Title, g.Status)
			}
		}
	}
	// The constraint and the remembered fact survived and are used.
	if c := s2.Memory().ConstraintBlocks("act.close", "desktop.terminal"); c == nil {
		t.Error("the constraint was lost across the restart")
	}
	r := NewRunner(RunnerDeps{Space: s2, TaskID: "q", Request: "what is my favorite color?", Reporter: &fakeReporter{}, NoSentinel: true})
	if ans, ok := r.memoryRecallAnswer(); !ok || !strings.Contains(ans, "blue") {
		t.Errorf("remembered fact after restart = %q ok=%v", ans, ok)
	}
}

// A long session ("what did you do?" after a workday of browser, terminal
// and editor tasks) is told as a whole since the question was last asked:
// every task one compact line, the failed ones named as such — not only
// the last three, and the current question does not erase the account.
func TestWhatDidYouDoTellsTheWholeSession(t *testing.T) {
	s := newTestSpace(t)
	m := s.Memory()
	m.RecordEvent("task-start", "", "", "request: open a browser and go to example.com", 0)
	m.RecordEvent("task-end", "web.site", "website", "completed: go to example.com: open by run a command (chromium https://example.com); website confirmed after 262ms", 26000)
	m.RecordEvent("task-start", "", "", "request: open a new tab", 0)
	m.RecordEvent("task-end", "desktop.web-browser", "web browser", "broken: new tab web browser did not succeed: no window of the web browser on screen for key", 18000)
	m.RecordEvent("task-start", "", "", "request: what time is it?", 0)
	m.RecordEvent("task-end", "display", "display", "completed: The clock shows 14:32.", 10)
	for i, req := range []string{"open a terminal", "list the files in the terminal", "open a text editor", "save the file as /root/meeting.txt"} {
		m.RecordEvent("task-start", "", "", "request: "+req, 0)
		m.RecordEvent("task-end", "program", "program", fmt.Sprintf("completed: %s: done in %d ms; window confirmed", req, 100+i), 100)
	}
	// The question being answered now is already started (its task-start
	// is recorded before the answer is looked up) but not ended.
	m.RecordEvent("task-start", "", "", "request: what did you do?", 0)

	ans := m.recentWorkAnswer(false)
	for _, want := range []string{"open a browser and go to example.com", "open a new tab — did not work (new tab web browser did not succeed", "open a terminal", "list the files in the terminal", "open a text editor", "save the file as /root/meeting.txt"} {
		if !strings.Contains(ans, want) {
			t.Fatalf("what did you do = %q, want it to tell %q", ans, want)
		}
	}
	if strings.Contains(ans, "what time is it") {
		t.Fatalf("a question was reported as work: %q", ans)
	}
	if strings.Contains(ans, "website confirmed after 262ms") {
		t.Fatalf("a long session's lines should be compact: %q", ans)
	}
	// Once answered, the account starts again: the next "what did you do?"
	// tells what was done since.
	m.RecordEvent("task-end", "display", "display", "completed: "+ans, 5)
	m.RecordEvent("task-start", "", "", "request: close the calculator", 0)
	m.RecordEvent("task-end", "desktop.calculator", "calculator", "completed: close the calculator: closed 1 window(s)", 3000)
	ans = m.recentWorkAnswer(false)
	if !strings.Contains(ans, "close the calculator") || strings.Contains(ans, "open a terminal") {
		t.Fatalf("after the question was answered the account should start afresh: %q", ans)
	}
	// Very long accounts drop their oldest tasks and say so.
	for i := 0; i < 20; i++ {
		m.RecordEvent("task-start", "", "", fmt.Sprintf("request: task number %d", i), 0)
		m.RecordEvent("task-end", "program", "program", fmt.Sprintf("completed: task number %d: done", i), 10)
	}
	ans = m.recentWorkAnswer(false)
	if !strings.Contains(ans, "earlier task(s)") || !strings.Contains(ans, "task number 19") || strings.Contains(ans, "task number 0 —") {
		t.Fatalf("a very long account should drop its oldest tasks and say so: %q", ans)
	}
}
