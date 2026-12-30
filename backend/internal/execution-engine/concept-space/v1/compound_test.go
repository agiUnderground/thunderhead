package conceptspace

import (
	"context"
	"image"
	"os"
	"path/filepath"
	"strings"
	"testing"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Conditions and clause segmentation ------------------------------------

// "if X, do Y" and "do Y if X" are one conditional clause; a chain keeps its
// steps and only the clauses around a condition are joined.
func TestConditionalClauseSegmentation(t *testing.T) {
	cases := []struct {
		text string
		want []string
	}{
		{"if the terminal is open, close it", []string{"if the terminal is open, close it"}},
		{"if no terminal is open, open one", []string{"if no terminal is open, open one"}},
		{"if the terminal is open then close it", []string{"if the terminal is open, close it"}},
		{"close the terminal if it is open", []string{"close the terminal if it is open"}},
		{"open a terminal, then if the terminal is open, close it", []string{"open a terminal", "if the terminal is open, close it"}},
		{"create a folder called work in /root, then create a file called notes.txt in it", []string{"create a folder called work in /root", "create a file called notes.txt in it"}},
	}
	for _, c := range cases {
		got := Clauses(c.text)
		if len(got) != len(c.want) {
			t.Fatalf("%q → %q, want %q", c.text, got, c.want)
		}
		for i := range got {
			if got[i] != c.want[i] {
				t.Fatalf("%q → %q, want %q", c.text, got, c.want)
			}
		}
	}
}

func TestSplitConditionalClause(t *testing.T) {
	cases := []struct {
		text   string
		action string
		cond   string
		negate bool
		ok     bool
	}{
		{"if the terminal is open, close it", "close it", "the terminal is open", false, true},
		{"if no terminal is open, open one", "open one", "no terminal is open", false, true},
		{"if the terminal is not open, open it", "open it", "the terminal is not open", false, true},
		{"unless the terminal is open, open it", "open it", "the terminal is open", true, true},
		{"close the terminal if it is open", "close the terminal", "it is open", false, true},
		{"if the file manager is open, close it", "close it", "the file manager is open", false, true},
		{"if the terminal is open", "", "", false, false},
		{"open a terminal", "", "", false, false},
		{"if I am tired, close it", "", "", false, false},
	}
	for _, c := range cases {
		act, cond, neg, ok := splitConditionalClause(c.text)
		if ok != c.ok || act != c.action || cond != c.cond || neg != c.negate {
			t.Fatalf("splitConditionalClause(%q) = %q, %q, %v, %v; want %q, %q, %v, %v", c.text, act, cond, neg, ok, c.action, c.cond, c.negate, c.ok)
		}
	}
}

func TestCondStateOf(t *testing.T) {
	cases := []struct {
		cond string
		subj string
		open bool
		ok   bool
	}{
		{"the terminal is open", "terminal", true, true},
		{"no terminal is open", "terminal", false, true},
		{"the terminal is not open", "terminal", false, true},
		{"the terminal isn't open", "terminal", false, true},
		{"it is open", "it", true, true},
		{"the file manager is closed", "file manager", false, true},
		{"there is no terminal open", "terminal", false, true},
		{"the terminal is already open", "terminal", true, true},
		{"open the file manager", "", false, false},
	}
	for _, c := range cases {
		subj, open, ok := condStateOf(c.cond)
		if subj != c.subj || open != c.open || ok != c.ok {
			t.Fatalf("condStateOf(%q) = %q, %v, %v; want %q, %v, %v", c.cond, subj, open, ok, c.subj, c.open, c.ok)
		}
	}
}

// ---- Conditional execution on a fake desktop -------------------------------

// runTask runs a task through the engine on a fake desktop session.
func runTask(t *testing.T, s *Space, d *wdDesktop, act Actuator, task *executionengine.Task) *fakeReporter {
	t.Helper()
	SetDefault(s)
	defer SetDefault(nil)
	defer s.StopCrashWatch()
	defer s.StopSentinel()
	rep := &fakeReporter{}
	sess := &wdSession{d: d, act: act}
	if err := (Engine{}).Run(context.Background(), task, &executionengine.Dependencies{Reporter: rep, Session: sess}); err != nil {
		t.Fatalf("%s: %v", task.Message, err)
	}
	return rep
}

func wdTerminalRunning(t *testing.T, s *Space, d *wdDesktop) (*fakeReporter, *wdTermActuator) {
	t.Helper()
	act := &wdTermActuator{wdActuator: wdActuator{fakeActuator: fakeActuator{}, d: d}}
	// One terminal window, as after "open a terminal".
	act.addTerminal()
	return nil, act
}

// "if the terminal is open, close it": with the terminal open, it is closed;
// with no terminal open, nothing is done (and none is opened just to close it).
func TestConditionalClosesTerminalOnlyWhenOpen(t *testing.T) {
	// Open: closes it.
	{
		d := newWD()
		s := newTestSpace(t)
		_, act := wdTerminalRunning(t, s, d)
		rep := runTask(t, s, d, act, &executionengine.Task{ID: "c-open", Message: "if the terminal is open, close it"})
		if rep.status != executionengine.StatusCompleted {
			t.Fatalf("status = %q (%q)", rep.status, rep.detail)
		}
		if len(d.wins) != 0 {
			t.Fatalf("the terminal should be closed: windows = %+v", d.wins)
		}
		// The clause's own report (what it closed) or "done" — the step is
		// reported as done either way.
		if !strings.Contains(rep.detail, "done") && !strings.Contains(rep.detail, "closed 1 window") {
			t.Fatalf("detail = %q, want it to report the step done", rep.detail)
		}
	}
	// Closed: nothing is done, no error.
	{
		d := newWD()
		s := newTestSpace(t)
		act := &wdTermActuator{wdActuator: wdActuator{fakeActuator: fakeActuator{}, d: d}}
		rep := runTask(t, s, d, act, &executionengine.Task{ID: "c-closed", Message: "if the terminal is open, close it"})
		if rep.status != executionengine.StatusCompleted {
			t.Fatalf("status = %q (%q)", rep.status, rep.detail)
		}
		if len(d.wins) != 0 {
			t.Fatalf("no terminal should have been opened: windows = %+v", d.wins)
		}
		if !strings.Contains(rep.detail, "not open") {
			t.Fatalf("detail = %q, want it to say the terminal is not open", rep.detail)
		}
	}
}

// "close the terminal if it is open" (condition at the end).
func TestConditionalSuffixForm(t *testing.T) {
	// Open: closes it.
	{
		d := newWD()
		s := newTestSpace(t)
		_, act := wdTerminalRunning(t, s, d)
		rep := runTask(t, s, d, act, &executionengine.Task{ID: "cs-open", Message: "close the terminal if it is open"})
		if rep.status != executionengine.StatusCompleted || len(d.wins) != 0 {
			t.Fatalf("status=%q detail=%q windows=%+v", rep.status, rep.detail, d.wins)
		}
	}
	// Closed: completes, says not open, does not open one.
	{
		d := newWD()
		s := newTestSpace(t)
		act := &wdTermActuator{wdActuator: wdActuator{fakeActuator: fakeActuator{}, d: d}}
		rep := runTask(t, s, d, act, &executionengine.Task{ID: "cs-closed", Message: "close the terminal if it is open"})
		if rep.status != executionengine.StatusCompleted {
			t.Fatalf("status = %q (%q)", rep.status, rep.detail)
		}
		if len(d.wins) != 0 || !strings.Contains(rep.detail, "not open") {
			t.Fatalf("detail = %q windows = %+v", rep.detail, d.wins)
		}
	}
}

// "if no terminal is open, open one": opens one only when none is open.
func TestConditionalOpensTerminalOnlyWhenClosed(t *testing.T) {
	// Closed: opens one.
	{
		d := newWD()
		s := newTestSpace(t)
		act := &wdTermActuator{wdActuator: wdActuator{fakeActuator: fakeActuator{}, d: d}}
		rep := runTask(t, s, d, act, &executionengine.Task{ID: "co-closed", Message: "if no terminal is open, open one"})
		if rep.status != executionengine.StatusCompleted {
			t.Fatalf("status = %q (%q)", rep.status, rep.detail)
		}
		if len(d.wins) == 0 {
			t.Fatalf("a terminal should have been opened: %q", rep.detail)
		}
	}
	// Open: leaves it be (still one terminal).
	{
		d := newWD()
		s := newTestSpace(t)
		_, act := wdTerminalRunning(t, s, d)
		rep := runTask(t, s, d, act, &executionengine.Task{ID: "co-open", Message: "if no terminal is open, open one"})
		if rep.status != executionengine.StatusCompleted {
			t.Fatalf("status = %q (%q)", rep.status, rep.detail)
		}
		if len(d.wins) != 1 {
			t.Fatalf("windows = %+v, want the one terminal untouched", d.wins)
		}
		if !strings.Contains(rep.detail, "not done") {
			t.Fatalf("detail = %q, want it to say the step was not done", rep.detail)
		}
	}
}

// ---- Compound chains with files (fake file system desktop) ------------------

// fsSession exposes the fake file-system desktop as an engine Session.
type fsSession struct{ d *fakeFSDesktop }

func (s *fsSession) CaptureScreenshot(ctx context.Context) (image.Image, error) {
	return s.d.screen(), nil
}
func (s *fsSession) CursorPosition() (int, int)          { return 960, 540 }
func (s *fsSession) CursorPositionJSON() (string, error) { return `{"x":960,"y":540}`, nil }
func (s *fsSession) WindowsJSON(ctx context.Context) (string, error) {
	return s.d.windowsJSON(), nil
}
func (s *fsSession) PrepareArtifactsDir(taskID string) (string, error) {
	return os.MkdirTemp("", "fs-session-*")
}
func (s *fsSession) TaskActuator() Actuator { return s.d.actuator() }

func runFSTask(t *testing.T, s *Space, d *fakeFSDesktop, task *executionengine.Task) *fakeReporter {
	t.Helper()
	SetDefault(s)
	defer SetDefault(nil)
	defer s.StopCrashWatch()
	defer s.StopSentinel()
	rep := &fakeReporter{}
	deps := &executionengine.Dependencies{Reporter: rep, Session: &fsSession{d: d}}
	_ = (Engine{}).Run(context.Background(), task, deps)
	return rep
}

// "create a folder called work in <dir>, then create a file called notes.txt
// in it": "it" is the folder just made, so the file lands inside it.
func TestChainCreateFileInCreatedFolder(t *testing.T) {
	for _, second := range []string{
		"create a file called notes.txt in it",
		"create a file notes.txt in it",
	} {
		home := shortTempDir(t)
		d := newFakeFSDesktop(t, home)
		s := newTestSpace(t)
		msg := "create a folder called work in " + home + ", then " + second
		rep := runFSTask(t, s, d, &executionengine.Task{ID: "ch-1", Message: msg})
		if rep.status != executionengine.StatusCompleted {
			t.Fatalf("%q: status = %q (%q)", msg, rep.status, rep.detail)
		}
		dir := filepath.Join(home, "work")
		if st, err := os.Stat(dir); err != nil || !st.IsDir() {
			t.Fatalf("%q: the folder was not made: %v", msg, err)
		}
		file := filepath.Join(dir, "notes.txt")
		st, err := os.Stat(file)
		if err != nil || st.IsDir() {
			t.Fatalf("%q: the file is not in the folder (got %v): %s", msg, err, rep.detail)
		}
		if _, err := os.Stat(filepath.Join(home, "notes.txt")); err == nil {
			t.Fatalf("%q: notes.txt was made in %s instead of inside work", msg, home)
		}
	}
}

// "open a file manager and create a folder called alpha, then open a terminal
// and list it": the list step lists alpha (the thing the chain made), not the
// terminal's own folder.
func TestChainListCreatedFolderAfterOpeningTerminal(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	d := newFakeFSDesktop(t, home)
	s := newTestSpace(t)
	rep := runFSTask(t, s, d, &executionengine.Task{ID: "ch-list", Message: "open a file manager and create a folder called alpha, then open a terminal and list it"})
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if st, err := os.Stat(filepath.Join(home, "alpha")); err != nil || !st.IsDir() {
		t.Fatalf("the folder alpha was not made: %v (%s)", err, rep.detail)
	}
	joined := strings.Join(d.typed, " | ")
	if !strings.Contains(joined, filepath.Join(home, "alpha")) {
		t.Fatalf("the terminal did not list alpha: typed %q (detail %q)", joined, rep.detail)
	}
	if !strings.Contains(rep.detail, filepath.Join(home, "alpha")) {
		t.Fatalf("detail = %q, want the listed folder named", rep.detail)
	}
}

// After "open the file manager at <dir>" the terminal is no longer the
// context: "create a file called readme.txt" makes the file in the folder the
// file manager shows, not a folder at the terminal and not in /app.
func TestChainTerminalThenFileManagerCreateFile(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	d := newFakeFSDesktop(t, home)
	s := newTestSpace(t)
	mixed := filepath.Join(home, "mixed")
	msg := "open a terminal and create a folder called mixed in " + home + ", then open the file manager at " + mixed + " and create a file called readme.txt"
	rep := runFSTask(t, s, d, &executionengine.Task{ID: "ch-mix", Message: msg})
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	st, err := os.Stat(filepath.Join(mixed, "readme.txt"))
	if err != nil || st.IsDir() {
		t.Fatalf("readme.txt was not made in %s: %v (%s)", mixed, err, rep.detail)
	}
	// The chain knows how to take itself back: the file and folder it made,
	// and the two windows it opened (terminal and file manager).
	steps, skipped := s.inverseSteps("ch-mix")
	if len(skipped) != 0 {
		t.Fatalf("skipped = %q", skipped)
	}
	removes, closes := 0, map[string]bool{}
	for _, st := range steps {
		if st.removePath != "" {
			removes++
		}
		if strings.Contains(st.request, "close") {
			closes[strings.ToLower(st.request)] = true
		}
	}
	if removes != 2 {
		t.Fatalf("removes = %d (%+v), want the file and the folder", removes, steps)
	}
	hasTerm, hasFM := false, false
	for msg := range closes {
		if strings.Contains(msg, "terminal") {
			hasTerm = true
		}
		if strings.Contains(msg, "file manager") {
			hasFM = true
		}
	}
	if !hasTerm || !hasFM {
		t.Fatalf("close steps = %v, want both the terminal and the file manager closed (steps %+v)", closes, steps)
	}
}

// A failing middle step stops the chain: the report says which step failed
// and that the rest was not tried, and the last step does not run.
func TestChainMiddleStepFailureStopsChain(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	d := newFakeFSDesktop(t, home)
	s := newTestSpace(t)
	msg := "open a file manager, rename the file nosuchfile.txt to x.txt, then open a terminal"
	rep := runFSTask(t, s, d, &executionengine.Task{ID: "ch-fail", Message: msg})
	if rep.status != executionengine.StatusBroken {
		t.Fatalf("status = %q (%q), want broken", rep.status, rep.detail)
	}
	if !strings.Contains(rep.detail, "nosuchfile.txt") {
		t.Fatalf("detail = %q, want it to name the step that failed", rep.detail)
	}
	if !strings.Contains(rep.detail, "not tried") {
		t.Fatalf("detail = %q, want it to say the remaining step was not tried", rep.detail)
	}
	if d.term != nil {
		t.Fatalf("the terminal was opened although the step before it failed: %+v", d.term)
	}
}

// ---- Undo of a multi-step chain ---------------------------------------------

// "undo that" after a chain that made a folder and a file removes both, in
// reverse order, and reports what it removed.
func TestUndoRemovesCreatedFolderAndFile(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	d := newFakeFSDesktop(t, home)
	s := newTestSpace(t)
	msg := "create a folder called work in " + home + ", then create a file called notes.txt in " + filepath.Join(home, "work")
	rep := runFSTask(t, s, d, &executionengine.Task{ID: "ch-undo", Message: msg})
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("chain status = %q (%q)", rep.status, rep.detail)
	}
	if _, err := os.Stat(filepath.Join(home, "work", "notes.txt")); err != nil {
		t.Fatalf("setup: notes.txt missing: %v", err)
	}
	rep = runFSTask(t, s, d, &executionengine.Task{ID: "undo-ch-1", Message: "undo that", PreviousTaskID: "ch-undo"})
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("undo status = %q (%q)", rep.status, rep.detail)
	}
	if _, err := os.Stat(filepath.Join(home, "work", "notes.txt")); err == nil {
		t.Fatalf("notes.txt is still there after undo: %q", rep.detail)
	}
	if _, err := os.Stat(filepath.Join(home, "work")); err == nil {
		t.Fatalf("the folder work is still there after undo: %q", rep.detail)
	}
	if !strings.Contains(rep.detail, "notes.txt") || !strings.Contains(rep.detail, "work") {
		t.Fatalf("detail = %q, want it to say what was removed", rep.detail)
	}
}

// A chain that opened a terminal and made a folder and a file has all three
// inverses, reversed: the file, the folder, and closing the terminal.
func TestUndoStepsOfChainWithTerminalAndFiles(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	d := newFakeFSDesktop(t, home)
	s := newTestSpace(t)
	work := filepath.Join(home, "work")
	msg := "open a terminal, create a folder called work in " + home + ", then create a file called notes.txt in " + work
	rep := runFSTask(t, s, d, &executionengine.Task{ID: "ch-undo2", Message: msg})
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("chain status = %q (%q)", rep.status, rep.detail)
	}
	if _, err := os.Stat(filepath.Join(work, "notes.txt")); err != nil {
		t.Fatalf("setup: notes.txt missing: %v (%s)", err, rep.detail)
	}
	steps, skipped := s.inverseSteps("ch-undo2")
	if len(skipped) != 0 {
		t.Fatalf("skipped = %q", skipped)
	}
	var removes []string
	closesTerminal := false
	for _, st := range steps {
		if st.removePath != "" {
			removes = append(removes, st.removePath)
		}
		if strings.Contains(st.request, "close") && strings.Contains(strings.ToLower(st.request), "terminal") {
			closesTerminal = true
		}
	}
	if len(removes) != 2 || removes[0] != filepath.Join(work, "notes.txt") || removes[1] != work {
		t.Fatalf("removes = %q, want the file first then the folder (steps %+v)", removes, steps)
	}
	if !closesTerminal {
		t.Fatalf("no step closes the terminal the chain opened: %+v", steps)
	}
}

// A deleted file's content is not kept: undo says clearly it cannot be
// restored instead of claiming the task was taken back.
func TestUndoSaysDeletedFileCannotBeRestored(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	victim := filepath.Join(home, "gone.txt")
	if err := os.WriteFile(victim, []byte("important"), 0o644); err != nil {
		t.Fatal(err)
	}
	d := newFakeFSDesktop(t, home)
	s := newTestSpace(t)
	rep := runFSTask(t, s, d, &executionengine.Task{ID: "del-1", Message: "delete the file " + victim})
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("delete status = %q (%q)", rep.status, rep.detail)
	}
	rep = runFSTask(t, s, d, &executionengine.Task{ID: "undo-del-1", Message: "undo the last task", PreviousTaskID: "del-1"})
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("undo status = %q (%q), want completed with what cannot be undone", rep.status, rep.detail)
	}
	if !strings.Contains(rep.detail, "cannot be restored") && !strings.Contains(rep.detail, "not kept") {
		t.Fatalf("detail = %q, want it to say the deleted file cannot be restored", rep.detail)
	}
}

// "then ..." and "also ..." lead-ins are not part of the step.
func TestFollowupLeadInsSegmentation(t *testing.T) {
	for _, text := range []string{"then open a file manager", "also open a file manager", "next open a file manager"} {
		got := Clauses(text)
		if len(got) != 1 || got[0] != "open a file manager" {
			t.Fatalf("Clauses(%q) = %q, want one step 'open a file manager'", text, got)
		}
	}
}

// "do the same for X" carries the previous step over to X.
func TestDoTheSameForFollowup(t *testing.T) {
	g := SeedGraph()
	m := NewConceptMemory()
	eff, ok := CompleteFollowupWith(g, m, "do the same for the file manager", "open a terminal")
	if !ok || !strings.Contains(eff, "file manager") || !strings.HasPrefix(eff, "open") {
		t.Fatalf("do the same for the file manager after open a terminal = %q (%v)", eff, ok)
	}
}

// A chain's clauses become subgoals of the task goal: met when the chain
// succeeds, and the task goal failed when a middle step fails (the clause
// after the failure is not turned into a done goal).
func TestChainGoalsMeetOrFail(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	d := newFakeFSDesktop(t, home)
	s := newTestSpace(t)
	msg := "create a folder called work in " + home + ", then create a file called notes.txt in " + filepath.Join(home, "work")
	if rep := runFSTask(t, s, d, &executionengine.Task{ID: "g-ok", Message: msg}); rep.status != executionengine.StatusCompleted {
		t.Fatalf("chain status = %q (%q)", rep.status, rep.detail)
	}
	var taskGoal *Goal
	for _, g := range s.Memory().GoalsList() {
		if g.Kind == GoalTask && g.Title == msg {
			c := g
			taskGoal = &c
		}
	}
	if taskGoal == nil {
		t.Fatal("no task goal for the chain")
	}
	if taskGoal.Status != GoalMet {
		t.Fatalf("task goal status = %q, want met (%+v)", taskGoal.Status, taskGoal)
	}
	if subs := s.Memory().ChildGoals(taskGoal.ID); len(subs) != 2 {
		t.Fatalf("subgoals = %+v, want one per clause", subs)
	}

	failMsg := "open a file manager, rename the file nosuchfile.txt to x.txt, then open a terminal"
	if rep := runFSTask(t, s, d, &executionengine.Task{ID: "g-fail", Message: failMsg}); rep.status != executionengine.StatusBroken {
		t.Fatalf("failing chain status = %q (%q)", rep.status, rep.detail)
	}
	var failedTask *Goal
	for _, g := range s.Memory().GoalsList() {
		if g.Kind == GoalTask && g.Title == failMsg {
			c := g
			failedTask = &c
		}
	}
	if failedTask == nil {
		t.Fatal("no task goal for the failing chain")
	}
	if failedTask.Status != GoalFailed {
		t.Fatalf("failing chain task goal status = %q, want failed", failedTask.Status)
	}
	subs := s.Memory().ChildGoals(failedTask.ID)
	if len(subs) != 2 {
		t.Fatalf("subgoals of the failing chain = %+v, want the failed step and not the step after it", subs)
	}
	if subs[0].Status != GoalMet || subs[1].Status != GoalFailed {
		t.Fatalf("subgoal statuses = %q, %q; want met then failed", subs[0].Status, subs[1].Status)
	}
}

// The semantic reading of a conditional clause is the step it guards, not
// the condition's state word ("if the terminal is open, close it" closes).
func TestConditionalSemanticsReadsTheGuardedStep(t *testing.T) {
	g := SeedGraph()
	for _, c := range []struct{ text, action string }{
		{"if the terminal is open, close it", "act.close"},
		{"if no terminal is open, open one", "act.open"},
		{"close the terminal if it is open", "act.close"},
	} {
		f := ParseSemantics(g, c.text)
		if f.Intent == nil || f.Intent.ActionID != c.action {
			t.Fatalf("%q: intent = %+v, want action %s", c.text, f.Intent, c.action)
		}
		if len(f.Clauses) != 1 || f.Clauses[0].Intent == nil || f.Clauses[0].Intent.ActionID != c.action {
			t.Fatalf("%q: clause intent = %+v, want action %s", c.text, f.Clauses, c.action)
		}
		if f.Clauses[0].Kind != SemCommand || !f.Clauses[0].Conditional {
			t.Fatalf("%q: clause kind=%q conditional=%v", c.text, f.Clauses[0].Kind, f.Clauses[0].Conditional)
		}
	}
}

// With two file manager windows open (one left by an earlier task), the
// active/topmost one is worked in — not merely the first or largest one.
func TestFileManagerWindowPrefersActiveAndTopmost(t *testing.T) {
	d := newWD()
	old := d.add(&wdWin{id: 11, title: "root - Thunar", class: "Thunar", instance: "Thunar", rect: Rect{100, 100, 1000, 800}, stackRank: 2})
	cur := d.add(&wdWin{id: 12, title: "projects - Thunar", class: "Thunar", instance: "thunar", rect: Rect{100, 100, 800, 600}, active: true, stackRank: 3})
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{
		Space: s, NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows: func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
	})
	fm := r.fileManagerWindow(context.Background())
	if fm == nil || fm.ID != cur.id {
		t.Fatalf("fileManagerWindow = %+v, want the active/topmost window %d (not %d)", fm, cur.id, old.id)
	}
}
