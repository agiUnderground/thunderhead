package conceptspace

import (
	"strings"
	"testing"
)

func TestSemanticCommandRoles(t *testing.T) {
	g := SeedGraph()
	cases := []struct {
		text string
		want func(f *SemanticFrame) bool
		name string
	}{
		{"create dir with name My_Project-1 in /tmp", func(f *SemanticFrame) bool {
			return f.Intent != nil && f.Intent.ActionID == "act.create" && f.Roles.Name == "My_Project-1" && f.Roles.Path == "/tmp"
		}, "create name+path"},
		{"create a folder called photos", func(f *SemanticFrame) bool {
			return f.Intent != nil && f.Intent.ActionID == "act.create" && f.Roles.Name == "photos"
		}, "create name"},
		{"close 3 windows", func(f *SemanticFrame) bool {
			return f.Intent != nil && f.Intent.ActionID == "act.close" && f.Roles.Quantity == 3 && f.Intent.ConceptID == CWindow
		}, "close count"},
		{"close two windows", func(f *SemanticFrame) bool { return f.Roles.Quantity == 2 }, "close two"},
		{"find config.json in file system", func(f *SemanticFrame) bool {
			return f.Roles.Query == "config.json" && f.Roles.Path == "/"
		}, "find query+path"},
		{"search for notes.txt in Documents", func(f *SemanticFrame) bool {
			return f.Roles.Query == "notes.txt" && f.Roles.Path == "~/Documents"
		}, "search query+path"},
		{"press ctrl+c", func(f *SemanticFrame) bool {
			return f.Intent != nil && f.Intent.ActionID == "act.key" && f.Roles.Key == "ctrl+c"
		}, "key combo"},
		{"type \"hello world\" in the terminal", func(f *SemanticFrame) bool {
			return f.Intent != nil && f.Intent.ActionID == "act.type" && f.Roles.Text == "hello world"
		}, "quoted text"},
		{"move the window to the top-left corner", func(f *SemanticFrame) bool {
			return f.Intent != nil && f.Intent.ActionID == "act.move" && f.Roles.Destination == "top-left" && f.Intent.Params["corner"] == "top-left"
		}, "hyphenated corner"},
		{"change the background to orange", func(f *SemanticFrame) bool {
			return f.Intent != nil && f.Intent.ActionID == "act.set" && f.Roles.Attribute == "color" && f.Roles.Value == "color.orange"
		}, "property value"},
		{"launch nonexistentapp123", func(f *SemanticFrame) bool {
			return f.Intent != nil && f.Roles.Name == "nonexistentapp123"
		}, "unknown program"},
	}
	for _, c := range cases {
		f := ParseSemantics(g, c.text)
		if f == nil {
			t.Fatalf("%s: nil frame", c.name)
		}
		if f.Kind != SemCommand {
			t.Errorf("%s: %q kind = %s, want command", c.name, c.text, f.Kind)
		}
		if !c.want(f) {
			t.Errorf("%s: %q frame = %+v roles=%+v", c.name, c.text, f.Intent, f.Roles)
		}
	}
}

func TestSemanticKinds(t *testing.T) {
	g := SeedGraph()
	cases := map[string]string{
		"open terminal":                                    SemCommand,
		"what time is it?":                                 SemQuestion,
		"my goal is to organize my files":                  SemGoal,
		"I want to organize my files":                      SemGoal,
		"later I need to update the system":                SemGoal,
		"remember to back up my documents every Friday":    SemGoal,
		"I prefer Firefox over Chrome":                     SemPreference,
		"don't close the terminal":                         SemConstraint,
		"never install edge":                               SemConstraint,
		"remember that my printer is on the second floor":  SemRemember,
		"that was wrong":                                   SemFeedback,
		"no, the left one":                                 SemFeedback,
		"perfect":                                          SemFeedback,
		"what are my goals?":                               SemQuestion,
		"what did I ask you to remember?":                  SemQuestion,
		"what was I doing?":                                SemQuestion,
		"do the same for firefox":                          SemCommand,
		"I want to open firefox":                           SemCommand,
		"click on the file system icon, it looks like little blue rectangle": SemCommand,
	}
	for text, want := range cases {
		if got := ParseSemantics(g, text).Kind; got != want {
			t.Errorf("%q kind = %s, want %s", text, got, want)
		}
	}
}

func TestSemanticQuestions(t *testing.T) {
	cases := []struct {
		text, kind, query string
	}{
		{"what are my goals?", "goal", ""},
		{"what's next?", "goal", "next"},
		{"what did I ask you to remember?", "memory", ""},
		{"what was I doing?", "memory", ""},
		{"what did I just do?", "memory", ""},
		{"what do you know about firefox?", "memory", "firefox"},
		{"what time is it?", "time", ""},
		{"how many windows are open?", "count", ""},
		{"do the same for firefox", "", ""}, // a command, not a question
	}
	for _, c := range cases {
		q := parseQuestion(c.text, "", "")
		if c.kind == "" {
			if q != nil {
				t.Errorf("%q parsed as question %+v, want none", c.text, q)
			}
			continue
		}
		if q == nil {
			t.Errorf("%q parsed as no question, want %s", c.text, c.kind)
			continue
		}
		if q.Kind != c.kind {
			t.Errorf("%q kind = %s, want %s", c.text, q.Kind, c.kind)
		}
		if c.query != "" && q.Query != c.query {
			t.Errorf("%q query = %q, want %q", c.text, q.Query, c.query)
		}
	}
}

func TestSemanticGoalsPreferencesConstraints(t *testing.T) {
	g := SeedGraph()

	f := ParseSemantics(g, "my goal is to organize my files")
	if len(f.Goals) != 1 || f.Goals[0].Kind != GoalLongTerm || !f.Goals[0].Stated || !strings.Contains(f.Goals[0].Text, "organize") {
		t.Fatalf("explicit long-term goal = %+v", f.Goals)
	}
	f = ParseSemantics(g, "I want to organize my files")
	if len(f.Goals) != 1 || f.Goals[0].Kind != GoalShortTerm || !f.Goals[0].Stated {
		t.Fatalf("wish whose verb is unknown = %+v", f.Goals)
	}
	f = ParseSemantics(g, "I want to open firefox")
	if len(f.Goals) != 1 || f.Goals[0].Stated || f.Kind != SemCommand {
		t.Fatalf("actionable wish = %+v kind=%s", f.Goals, f.Kind)
	}
	f = ParseSemantics(g, "remember to back up my documents every Friday")
	if len(f.Goals) != 1 || f.Goals[0].Kind != GoalLongTerm || !f.Goals[0].Recurring {
		t.Fatalf("recurring reminder = %+v", f.Goals)
	}
	f = ParseSemantics(g, "later I need to update the system")
	if len(f.Goals) != 1 || f.Goals[0].Kind != GoalShortTerm || f.Goals[0].Horizon != "later" {
		t.Fatalf("later goal = %+v", f.Goals)
	}
	f = ParseSemantics(g, "I prefer Firefox over Chrome")
	if len(f.Preferences) != 1 || f.Preferences[0].Value != "Firefox" || f.Preferences[0].Alternative != "Chrome" {
		t.Fatalf("preference = %+v", f.Preferences)
	}
	f = ParseSemantics(g, "remember that my printer is on the second floor")
	if f.Remember == nil || !f.Remember.Permanent || !strings.Contains(f.Remember.Value, "printer") {
		t.Fatalf("remember = %+v", f.Remember)
	}

	f = ParseSemantics(g, "don't close the terminal")
	if len(f.Constraints) != 1 || f.Constraints[0].Kind != "prohibition" || f.Constraints[0].ActionID != "act.close" || f.Constraints[0].ConceptID != "desktop.terminal" || f.Constraints[0].Strict {
		t.Fatalf("prohibition = %+v", f.Constraints)
	}
	f = ParseSemantics(g, "never install edge")
	if len(f.Constraints) != 1 || !f.Constraints[0].Strict || f.Constraints[0].ActionID != "act.install" {
		t.Fatalf("strict prohibition = %+v", f.Constraints)
	}
	f = ParseSemantics(g, "close all windows without closing the terminal")
	if f.Kind != SemCommand || f.Intent == nil || f.Intent.ActionID != "act.close-all" {
		t.Fatalf("command with a limit: kind=%s intent=%+v", f.Kind, f.Intent)
	}
	if len(f.Constraints) != 1 || f.Constraints[0].Kind != "without" || f.Constraints[0].ActionID != "act.close" || f.Constraints[0].ConceptID != "desktop.terminal" {
		t.Fatalf("without constraint = %+v", f.Constraints)
	}
}

func TestSemanticReferences(t *testing.T) {
	g := SeedGraph()
	find := func(f *SemanticFrame, kind string) *SemReference {
		for i := range f.Refs {
			if f.Refs[i].Kind == kind {
				return &f.Refs[i]
			}
		}
		return nil
	}
	f := ParseSemantics(g, "close it")
	if r := find(f, RefPronoun); r == nil || !strings.EqualFold(r.Text, "it") {
		t.Fatalf("pronoun ref = %+v", f.Refs)
	}
	f = ParseSemantics(g, "close the other window")
	if r := find(f, RefOther); r == nil || r.ConceptID != CWindow || r.Hint != "window" {
		t.Fatalf("other ref = %+v", f.Refs)
	}
	if f.Intent == nil || f.Intent.ActionID != "act.close" || f.Intent.ConceptID != CWindow {
		t.Fatalf("close the other window resolved as %+v", f.Intent)
	}
	if f2 := ParseSemantics(g, "close other windows"); f2.Intent == nil || f2.Intent.ActionID != "act.close-others" {
		t.Fatalf("close other windows must stay close-others: %+v", f2.Intent)
	}
	f = ParseSemantics(g, "open the second one")
	if r := find(f, RefOrdinal); r == nil || r.Ordinal != 2 {
		t.Fatalf("ordinal ref = %+v", f.Refs)
	}
	f = ParseSemantics(g, "close the folder I created")
	if r := find(f, RefMemory); r == nil || r.Hint != "created" || r.ConceptID != "folder" {
		t.Fatalf("memory ref = %+v", f.Refs)
	}
	f = ParseSemantics(g, "maximize the one on the left")
	if r := find(f, RefDefinite); r == nil || r.Hint != "left" {
		t.Fatalf("definite ref = %+v", f.Refs)
	}
	f = ParseSemantics(g, "do the same for firefox")
	if r := find(f, RefSameFor); r == nil || r.Target != "firefox" {
		t.Fatalf("same-for ref = %+v", f.Refs)
	}
	f = ParseSemantics(g, "again")
	if find(f, RefAgain) == nil {
		t.Fatalf("again ref = %+v", f.Refs)
	}
	// "the second floor" is an ordinal place, not a reference to a thing.
	f = ParseSemantics(g, "remember that my printer is on the second floor")
	if r := find(f, RefOrdinal); r != nil {
		t.Fatalf("unexpected ordinal ref in %q: %+v", f.Text, r)
	}
}

func TestSemanticImportance(t *testing.T) {
	g := SeedGraph()
	plain := ParseSemantics(g, "close 3 windows")
	remember := ParseSemantics(g, "remember that the backup password is in the blue notebook")
	goal := ParseSemantics(g, "my goal is to organize my files")
	pref := ParseSemantics(g, "I prefer Firefox over Chrome")
	if plain.Importance >= remember.Importance {
		t.Errorf("a plain command (%.2f) must rank below a remembered fact (%.2f)", plain.Importance, remember.Importance)
	}
	if remember.Importance < 0.7 || goal.Importance < 0.7 || pref.Importance < 0.7 {
		t.Errorf("kept things must rank high: remember=%.2f goal=%.2f pref=%.2f", remember.Importance, goal.Importance, pref.Importance)
	}
	// The literal name outranks the action word in the same command.
	f := ParseSemantics(g, "create a folder named Project_Zeta")
	var nameImp, actionImp float64
	for _, el := range f.Elements {
		if el.Role == RoleName {
			nameImp = el.Importance
		}
		if el.Role == RoleAction {
			actionImp = el.Importance
		}
	}
	if nameImp <= actionImp || nameImp < 0.8 {
		t.Errorf("name importance %.2f must exceed action %.2f", nameImp, actionImp)
	}
}

func TestSemanticTokens(t *testing.T) {
	g := SeedGraph()
	text := "type \"hello world\" in /tmp and press ctrl+shift+n 3 times"
	toks := semTokens(g, text)
	kinds := map[string]string{}
	for _, tk := range toks {
		kinds[tk.Text] = tk.Kind
		if tk.End <= tk.Start {
			t.Errorf("token %q has no span: %+v", tk.Text, tk)
		}
	}
	for text, kind := range map[string]string{
		"hello world": TokQuoted,
		"/tmp":        TokPath,
		"ctrl+shift+n": TokKey,
		"3":           TokNumber,
	} {
		if kinds[text] != kind {
			t.Errorf("token %q kind = %q, want %q (tokens %+v)", text, kinds[text], kind, toks)
		}
	}
	f := ParseSemantics(g, "type \"hello world\" in /tmp")
	if f.Roles.Text != "hello world" || f.Roles.Path != "/tmp" {
		t.Errorf("quoted text/path roles = %+v", f.Roles)
	}
}

func TestSemanticClauses(t *testing.T) {
	g := SeedGraph()
	f := ParseSemantics(g, "open terminal, then type ls and press enter")
	if len(f.Clauses) != 3 {
		t.Fatalf("clauses = %+v", f.Clauses)
	}
	for i, c := range f.Clauses {
		if c.Kind != SemCommand {
			t.Errorf("clause %d %q kind = %s, want command", i, c.Text, c.Kind)
		}
	}
	if f.Clauses[0].Connector != "" || f.Clauses[2].Connector != "and" {
		t.Errorf("connectors = %q %q %q", f.Clauses[0].Connector, f.Clauses[1].Connector, f.Clauses[2].Connector)
	}
	f = ParseSemantics(g, "open firefox and remember that I prefer it")
	if len(f.Clauses) != 2 || f.Clauses[0].Kind != SemCommand || f.Clauses[1].Kind != SemRemember {
		t.Fatalf("mixed clauses = %+v", f.Clauses)
	}
	if f.Kind != SemCommand {
		t.Errorf("a command followed by a remember is a command: %s", f.Kind)
	}
}

func TestResolutionCarriesSemantics(t *testing.T) {
	g := SeedGraph()
	res := ResolveLocalCtx(g, "click on the file system icon, it looks like little blue rectangle", ResolveContext{})
	if res == nil || res.Semantics == nil {
		t.Fatalf("resolution has no semantics: %+v", res)
	}
	if res.Semantics.Kind != SemCommand || res.Semantics.Visual == nil {
		t.Fatalf("semantics = %+v visual=%+v", res.Semantics, res.Semantics.Visual)
	}
	v := res.Semantics.Visual
	if len(v.Shapes) == 0 || v.Shapes[0].Shape != "rectangle" || len(v.Colors) == 0 || v.Colors[0].Family != "blue" || len(v.Sizes) == 0 || v.Sizes[0].Size != "small" {
		t.Fatalf("visual hints = %+v", v)
	}
	if !v.Approx || !v.Qualified {
		t.Errorf("a described look must be approximate (approx=%v qualified=%v)", v.Approx, v.Qualified)
	}
	if res.Semantics.Intent == nil || res.Semantics.Intent.ActionID != "act.click" || res.Semantics.Intent.ActOn != "desktop.fs-icon" {
		t.Errorf("intent = %+v", res.Semantics.Intent)
	}
	// The resolver attaches semantics on every path, including a plain one.
	if plain := ResolveLocalCtx(g, "close 3 windows", ResolveContext{}); plain == nil || plain.Semantics == nil || plain.Semantics.Roles.Quantity != 3 {
		t.Errorf("plain resolution semantics = %+v", plain)
	}
}
