package conceptspace

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// ---- Reading a file's contents ------------------------------------------------

func TestResolveFileReadIsReadingThatFile(t *testing.T) {
	g := SeedGraph()
	cases := []struct {
		text string
		want string // the path the read is about ("" when it names no file)
	}{
		{"show me the contents of /root/greeting.txt", "/root/greeting.txt"},
		{"show the contents of /root/greeting.txt", "/root/greeting.txt"},
		{"what's in /root/greeting.txt", "/root/greeting.txt"},
		{"what is in /root/greeting.txt", "/root/greeting.txt"},
		{"read /root/greeting.txt", "/root/greeting.txt"},
		{"cat /root/greeting.txt", "/root/greeting.txt"},
		{"read the file notes.txt", "notes.txt"},
		{"what does the file say?", ""},
	}
	for _, c := range cases {
		res := ResolveLocal(g, c.text)
		if res == nil {
			t.Errorf("%q -> nil", c.text)
			continue
		}
		if res.ActionID != "act.read" || res.ConceptID != "file" || res.ConceptName != "file" {
			t.Errorf("%q -> %s/%s (actOn %s), want read/file: it must not list the file manager", c.text, res.ConceptID, res.ActionID, res.ActOn)
			continue
		}
		if res.Question == nil || res.Question.Kind != "file" {
			t.Errorf("%q -> question %+v, want kind file", c.text, res.Question)
			continue
		}
		if p, _ := res.Params["path"].(string); p != c.want {
			t.Errorf("%q -> path %q, want %q", c.text, p, c.want)
		}
	}
	// A folder's contents are listed, not read as a file.
	for _, text := range []string{"show me the contents of the Downloads folder", "list the contents of the Desktop folder"} {
		if q := fileAskQuestion(text); q != nil {
			t.Errorf("%q read as a file question %+v; a folder is listed instead", text, q)
		}
	}
}

func TestFileContentsAnswer(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "greeting.txt")
	if err := os.WriteFile(path, []byte("hello world\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "show me the contents of " + path})
	got := r.fileContentsAnswer(nil, &Question{Kind: "file", About: "file", Query: path})
	if !strings.Contains(got, "hello world") {
		t.Errorf("answer = %q, want it to hold the file's contents", got)
	}
	if !strings.Contains(got, path) {
		t.Errorf("answer = %q, want the file named", got)
	}
	// A bare name is looked for in the folder shown / the terminal's folder / home.
	r.s.Memory().SetFact("fm.folder", "folder", dir, 0.9, "action", time.Hour)
	if got := r.fileContentsAnswer(nil, &Question{Kind: "file", About: "file", Query: "greeting.txt"}); !strings.Contains(got, "hello world") {
		t.Errorf("bare-name answer = %q, want the file read from the folder shown", got)
	}
	// A file that is not there is said so, not answered with an inventory.
	missing := filepath.Join(dir, "nope.txt")
	if got := r.fileContentsAnswer(nil, &Question{Kind: "file", About: "file", Query: missing}); !strings.Contains(got, "not there") {
		t.Errorf("missing-file answer = %q, want it to say the file is not there", got)
	}
	// "what does the file say?": the file named last (a remembered path).
	s.Memory().RememberElement(SemanticElement{Kind: ElemValue, Text: path, Importance: 0.7, Tier: TierShort})
	if got := r.fileContentsAnswer(nil, &Question{Kind: "file", About: "file"}); !strings.Contains(got, "hello world") {
		t.Errorf("recent-file answer = %q, want the file named last", got)
	}
}

// ---- File actions name the file, never the file manager -----------------------

func TestResolveFileActionsWithPaths(t *testing.T) {
	g := SeedGraph()
	cases := []struct {
		text    string
		concept string
		action  string
		path    string
		name    string
		to      string
	}{
		{"delete the file junk.txt", "file", "act.delete", "", "junk.txt", ""},
		{"delete the file /root/junk.txt", "file", "act.delete", "/root/junk.txt", "", ""},
		{"rename the file /root/oldname.txt to /root/newname.txt", "file", "act.rename", "/root/oldname.txt", "", "/root/newname.txt"},
		{"copy /root/keep.txt to /root/backup/", "file", "act.copy", "/root/keep.txt", "", "/root/backup/"},
	}
	for _, c := range cases {
		res := ResolveLocal(g, c.text)
		if res == nil {
			t.Errorf("%q -> nil", c.text)
			continue
		}
		if res.ConceptID != c.concept || res.ActionID != c.action {
			t.Errorf("%q -> %s/%s, want %s/%s (the file, not the file manager)", c.text, res.ConceptID, res.ActionID, c.concept, c.action)
			continue
		}
		if p, _ := res.Params["path"].(string); p != c.path {
			t.Errorf("%q -> path %q, want %q", c.text, p, c.path)
		}
		if n, _ := res.Params["name"].(string); n != c.name {
			t.Errorf("%q -> name %q, want %q", c.text, n, c.name)
		}
		if to, _ := res.Params["to"].(string); to != c.to {
			t.Errorf("%q -> to %q, want %q", c.text, to, c.to)
		}
	}
}

// ---- "create ... called X in <place>" keeps the destination -------------------

func TestResolveCreateKeepsPlaceAndName(t *testing.T) {
	g := SeedGraph()
	cases := []struct {
		text    string
		concept string
		name    string
		path    string
	}{
		{"create a new folder called work in your home folder", "folder", "work", "~"},
		{"create a folder called work in my home folder", "folder", "work", "~"},
		{"create a new folder called reports", "folder", "reports", ""},
		{"create a folder called photos on the Desktop", "folder", "photos", "~/Desktop"},
		{"create a folder called data in Documents", "folder", "data", "~/Documents"},
		{"create a new file called todo.txt", "file", "todo.txt", ""},
	}
	for _, c := range cases {
		res := ResolveLocal(g, c.text)
		if res == nil {
			t.Errorf("%q -> nil", c.text)
			continue
		}
		if res.ActionID != "act.create" {
			t.Errorf("%q -> action %s, want act.create", c.text, res.ActionID)
		}
		if res.ConceptID != c.concept {
			t.Errorf("%q -> concept %s, want %s", c.text, res.ConceptID, c.concept)
		}
		if n, _ := res.Params["name"].(string); n != c.name {
			t.Errorf("%q -> name %q, want %q (the place is not part of the name)", c.text, n, c.name)
		}
		if p, _ := res.Params["path"].(string); p != c.path {
			t.Errorf("%q -> path %q, want %q", c.text, p, c.path)
		}
	}
	// The place is a role of the message too (not dropped from the reading).
	f := ParseSemantics(g, "create a new folder called work in your home folder")
	if f.Roles.Name != "work" || f.Roles.Path != "~" || f.Roles.Destination != "~" {
		t.Errorf("roles = %+v, want name=work path=~ destination=~", f.Roles)
	}
}

// ---- Opening a file in the text editor, saving it -----------------------------

func TestResolveOpenFileInEditorAndSave(t *testing.T) {
	g := SeedGraph()
	res := ResolveLocal(g, "open /root/shopping.txt in a text editor")
	if res == nil || res.ConceptID != "desktop.text-editor" || res.ActionID != "act.open" {
		t.Fatalf("open file in editor -> %+v, want desktop.text-editor / act.open", res)
	}
	if p, _ := res.Params["path"].(string); p != "/root/shopping.txt" {
		t.Errorf("open file in editor -> path %q, want /root/shopping.txt", p)
	}
	// "save the file" is saving the document in the editor, not a file manager
	// action (the editor affords saving; the file manager does not).
	res = ResolveLocal(g, "save the file")
	if res == nil || res.ConceptID != "desktop.text-editor" || res.ActionID != "act.save" {
		t.Errorf("save the file -> %+v, want desktop.text-editor / act.save", res)
	}
	res = ResolveLocal(g, "save the file as /root/notes.txt")
	if res == nil || res.ConceptID != "desktop.text-editor" || res.ActionID != "act.save" {
		t.Errorf("save as -> %+v, want desktop.text-editor / act.save", res)
	} else if p, _ := res.Params["path"].(string); p != "/root/notes.txt" {
		t.Errorf("save as -> path %q, want /root/notes.txt", p)
	}
	// Typing the text after a colon is the text to type.
	res = ResolveLocal(g, "type: buy milk and eggs")
	if res == nil || res.ActionID != "act.type" {
		t.Errorf("type: text -> %+v, want act.type", res)
	} else if txt, _ := res.Params["text"].(string); txt != "buy milk and eggs" {
		t.Errorf("type: text -> %q, want %q", txt, "buy milk and eggs")
	}
}

// ---- Switching to a window ---------------------------------------------------

func TestResolveSwitchToWindow(t *testing.T) {
	g := SeedGraph()
	for _, text := range []string{"switch to the terminal window", "switch to the file manager window", "focus the terminal window"} {
		res := ResolveLocal(g, text)
		if res == nil {
			t.Errorf("%q -> nil", text)
			continue
		}
		if res.ActionID != "act.switch-window" {
			t.Errorf("%q -> action %s, want act.switch-window (not act.enable)", text, res.ActionID)
		}
		if !g.IsA(res.ConceptID, "program") && res.ConceptID != CWindow {
			t.Errorf("%q -> concept %s, want the program whose window is switched to", text, res.ConceptID)
		}
	}
}

// ---- Questions about a named thing -------------------------------------------

func TestQuestionKindsForThingValues(t *testing.T) {
	g := SeedGraph()
	// The calculator's display value: a question about the calculator.
	res := ResolveLocal(g, "what does the calculator show?")
	if res == nil || res.Question == nil || res.Question.Kind != "what" || res.Question.About != "app.calculator" {
		t.Errorf("calculator question -> %+v", res)
	}
	// The desktop background's colour.
	res = ResolveLocal(g, "what color is the desktop background?")
	if res == nil || res.Question == nil || res.Question.Kind != "color" {
		t.Errorf("colour question -> %+v", res)
	}
	res = ResolveLocal(g, "what is the desktop background color?")
	if res == nil || res.Question == nil || res.Question.Kind != "color" {
		t.Errorf("colour question (other word order) -> %+v", res)
	}
	// "#ffc0cb" is pink among the colours the space knows.
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "what color is the desktop background?"})
	if name := r.colorNameForHex("#ffc0cb"); name != "pink" {
		t.Errorf("colorNameForHex(#ffc0cb) = %q, want pink", name)
	}
	if name := r.colorNameForHex("#ffc0c8"); name != "pink" {
		t.Errorf("colorNameForHex(#ffc0c8) = %q, want pink (quantized pink)", name)
	}
}

// ---- Finding files: the pattern, not the phrase around it ---------------------

func TestExtractSearchQueryPattern(t *testing.T) {
	cases := map[string]string{
		"find all .txt files in /root/docs": "*.txt",
		"find .txt files in /root/docs":     "*.txt",
		"find text files in /root/docs":     "*.txt",
		"find *.txt in /root/docs":          "*.txt",
		"find notes.txt in /root/docs":      "notes.txt",
		"search for config.json in /etc":    "config.json",
		"search for notes.txt in Documents": "notes.txt",
	}
	for text, want := range cases {
		if got := extractSearchQuery(text); got != want {
			t.Errorf("extractSearchQuery(%q) = %q, want %q", text, got, want)
		}
	}
	// The folder is the path, and a glob query finds the files there.
	g := SeedGraph()
	res := ResolveLocal(g, "find all .txt files in /root/docs")
	if res == nil {
		t.Fatal("find -> nil")
	}
	if q, _ := res.Params["query"].(string); q != "*.txt" {
		t.Errorf("find query = %q, want *.txt", q)
	}
	if p, _ := res.Params["path"].(string); p != "/root/docs" {
		t.Errorf("find path = %q, want /root/docs", p)
	}
}

// ---- Calculations: two-word operators and "then add 6 to the result" ---------

func TestCalcExprTwoWordOperators(t *testing.T) {
	cases := map[string]string{
		"compute 144 divided by 12":   "144/12",
		"calculate 6 multiplied by 7": "6*7",
		"what is 20 divided by 4":     "20/4",
		"compute 23 times 7":          "23*7",
	}
	for text, want := range cases {
		got, ok := calcExpr(text)
		if !ok || got != want {
			t.Errorf("calcExpr(%q) = %q, %v; want %q, true", text, got, ok, want)
		}
	}
}

func TestCalcFollowupFromResult(t *testing.T) {
	g := SeedGraph()
	m := NewConceptMemory()
	m.SetFact("last.calc", "calc.series", "12", 0.95, "action", time.Hour)
	cases := []struct {
		text string
		want string
	}{
		{"then add 6 to the result", "compute 12 + 6"},
		{"add 6 to the result", "compute 12 + 6"},
		{"subtract 2 from the result", "compute 12 - 2"},
		{"multiply the result by 3", "compute 12 * 3"},
		{"divide the result by 4", "compute 12 / 4"},
	}
	for _, c := range cases {
		got, ok := CompleteFollowupWith(g, m, c.text, "compute 144 divided by 12")
		if !ok || got != c.want {
			t.Errorf("follow-up %q -> %q, %v; want %q, true", c.text, got, ok, c.want)
		}
	}
	// Without a remembered calculation it is not a calculation follow-up.
	m2 := NewConceptMemory()
	if got, ok := CompleteFollowupWith(g, m2, "then add 6 to the result", "open the calculator"); ok {
		t.Errorf("follow-up with no calculation -> %q, want not completed", got)
	}
}

// ---- Artifacts vs. a folder the request names ---------------------------------

func TestArtifactStepDoesNotHijackNamedFolder(t *testing.T) {
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "open the Downloads folder in the file manager"})
	if r.isArtifactFolder("~/Downloads") {
		t.Error("~/Downloads taken for an unpacked artifact: a named folder is the file manager's own step")
	}
	s.Memory().SetFact("last.extracted", "folder", "/root/linux-7.3", 0.95, "action", time.Hour)
	if !r.isArtifactFolder("/root/linux-7.3") {
		t.Error("the unpacked folder is an artifact")
	}
	if r.isArtifactFolder("~/Downloads") {
		t.Error("a named folder is not the unpacked artifact")
	}
}

// A way written with no modifiers may spell its key "+delete" (older data):
// the key is still delete, a key the host knows.
func TestNormalizeKeyBareLeadingPlus(t *testing.T) {
	for _, in := range []string{"+delete", "delete", " delete"} {
		k, mods, ok := normalizeKey(in)
		if !ok || k != "delete" || len(mods) != 0 {
			t.Errorf("normalizeKey(%q) = %q, %v, %v; want delete, [], true", in, k, mods, ok)
		}
	}
	if k, mods, ok := normalizeKey("ctrl+shift+n"); !ok || k != "n" || strings.Join(mods, "+") != "ctrl+shift" {
		t.Errorf("normalizeKey(ctrl+shift+n) = %q, %v, %v", k, mods, ok)
	}
}
