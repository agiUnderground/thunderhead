package conceptspace

import (
	"context"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// The concept space knows Neovim's structure, modes and edit grammar, not
// just how to open the program: the screen/window/buffer/tab-page/split
// hierarchy, the statusline and command-line, modes and the operator +
// motion/text-object grammar, with the everyday key sequences as means edges.
func TestNeovimKnowledge(t *testing.T) {
	g := SeedGraph()
	for _, id := range []string{
		"neovim.screen", "neovim.window", "neovim.buffer", "neovim.tab-page",
		"neovim.split", "neovim.split.horizontal", "neovim.split.vertical",
		"neovim.command-line", "neovim.messages", "neovim.statusline",
		"neovim.filetype", "neovim.cwd", "neovim.modified-flag", "neovim.register",
		"neovim.count", "neovim.operator", "neovim.motion", "neovim.text-object",
		"neovim.mode", "neovim.mode.normal", "neovim.mode.insert", "neovim.mode.visual",
		"neovim.mode.visual-line", "neovim.mode.visual-block", "neovim.mode.replace",
		"neovim.mode.command-line", "neovim.mode.terminal", "neovim.mode.operator-pending",
	} {
		if _, ok := g.Get(id); !ok {
			t.Errorf("neovim concept %s missing from the seed graph", id)
		}
	}
	// The hierarchy: program shows screen; a tab page holds windows; a window
	// shows a buffer; a buffer is a file and carries statusline/filetype marks.
	isA := func(from, to string) bool { return g.IsA(from, to) }
	for _, c := range [][2]string{
		{"neovim.mode.normal", "neovim.mode"},
		{"neovim.mode.insert", "neovim.mode"},
		{"neovim.mode.visual", "neovim.mode"},
		{"neovim.mode.command-line", "neovim.mode"},
		{"neovim.split.horizontal", "neovim.split"},
		{"neovim.split.vertical", "neovim.split"},
	} {
		if !isA(c[0], c[1]) {
			t.Errorf("%s is not a %s", c[0], c[1])
		}
	}
	hasEdge := func(from, to, rel string) bool {
		for _, e := range g.Out(from, rel) {
			if e.To == to {
				return true
			}
		}
		return false
	}
	for _, c := range [][3]string{
		{"app.neovim", "neovim.screen", RelShows},
		{"neovim.screen", "neovim.window", RelHasPart},
		{"neovim.tab-page", "neovim.window", RelHasPart},
		{"neovim.window", "neovim.buffer", RelShows},
		{"neovim.window", "neovim.statusline", RelHasPart},
		{"neovim.screen", "neovim.command-line", RelHasPart},
		{"neovim.buffer", "file", RelIsA},
		{"neovim.operator", "neovim.motion", RelRequires},
		{"neovim.operator", "neovim.text-object", RelRequires},
	} {
		if !hasEdge(c[0], c[1], c[2]) {
			t.Errorf("missing %s -%s-> %s", c[0], c[2], c[1])
		}
	}
	// Key sequences are means edges scoped to Neovim, and the hotkey concepts
	// carry their keys: dd deletes a line, :wq saves and quits, gg goes to the
	// first line, ciw changes the word under the cursor.
	wantKeys := map[string][]string{
		"act.delete":  {"dd", "diw", "x"},
		"act.save":    {":w"},
		"act.close":   {":qa", ":qa!"},
		"act.replace": {"ciw"},
		"act.undo":    {"u"},
		"act.redo":    {"ctrl+r"},
	}
	for action, keys := range wantKeys {
		got := map[string]bool{}
		for _, e := range g.Out(action, RelMeans) {
			if e.MetaString("scope") == "app.neovim" && e.To == "act.key" {
				got[e.MetaString("keys")] = true
			}
		}
		for _, k := range keys {
			if !got[k] {
				t.Errorf("no Neovim means edge for %s with keys %q", action, k)
			}
		}
	}
	c, ok := g.Get("neovim.hotkey.dd")
	if !ok || !strings.Contains(c.Description, "dd") || !strings.Contains(c.Description, "operator") {
		t.Fatalf("neovim.hotkey.dd = %+v", c)
	}
	// The round-3 hotkeys: duplicate line (yyp) and comment line (I#) are
	// concepts with their keys, and the copy/type means edges carry them.
	for id, keys := range map[string]string{"neovim.hotkey.duplicate-line": "yyp", "neovim.hotkey.comment-line": "I#"} {
		hk, ok := g.Get(id)
		if !ok {
			t.Errorf("hotkey concept %s missing", id)
			continue
		}
		if got, _ := hk.Attributes["keys"].(string); got != keys {
			t.Errorf("%s keys = %q, want %q", id, got, keys)
		}
	}
	found := false
	for _, e := range g.Out("act.copy", RelMeans) {
		if e.MetaString("scope") == "app.neovim" && e.MetaString("keys") == "yyp" {
			found = true
		}
	}
	if !found {
		t.Error("no Neovim means edge for act.copy with keys \"yyp\"")
	}
	grep := false
	for _, e := range g.Out("act.type", RelMeans) {
		if e.MetaString("scope") == "app.neovim" && e.MetaString("keys") == "I#" {
			grep = true
		}
	}
	if !grep {
		t.Error("no Neovim means edge for act.type with keys \"I#\"")
	}
	sub, _ := g.Get("neovim.hotkey.substitute")
	if sub != nil {
		hasAlias := false
		for _, a := range sub.Aliases {
			if strings.Contains(a, "find and replace") {
				hasAlias = true
			}
		}
		if !hasAlias {
			t.Errorf("substitute hotkey has no \"find and replace\" alias: %v", sub.Aliases)
		}
	}
	if c, _ := g.Get("neovim.buffer"); !strings.Contains(c.Description, "[No Name]") || !strings.Contains(c.Description, "[+]") {
		t.Errorf("buffer knowledge does not mention the unnamed buffer or the modified flag: %q", c.Description)
	}
	if c, _ := g.Get("neovim.mode.normal"); !strings.Contains(c.Description, "Ctrl-[") && !strings.Contains(c.Description, "Esc") {
		t.Errorf("normal mode does not say Esc returns to it: %q", c.Description)
	}
}

// The "how to do X in Neovim" planner: a request's words become the key
// sequence a person would type in the Neovim terminal.
func TestNeovimPlanForKeyRequests(t *testing.T) {
	for _, tc := range []struct{ request, seq string }{
		{"delete this line", "dd"},
		{"delete a line in neovim", "dd"},
		{"delete the current word in neovim", "diw"},
		{"go to the first line and insert", "ggI"},
		{"insert at the top in neovim", "ggI"},
		{"insert hello at the top in neovim", "ggIhello<Esc>"},
		{"insert a new line below in neovim", "o"},
		{"append at the end of the line in neovim", "A"},
		{"search for foo", "/foo<Enter>"},
		{"search for foo in neovim", "/foo<Enter>"},
		{"next match in neovim", "n"},
		{"save the file and quit", ":wqa<Enter>"},
		{"save and quit in neovim", ":wqa<Enter>"},
		{"save the file in neovim", ":w<Enter>"},
		{"quit without saving in neovim", ":qa!<Enter>"},
		{"undo in neovim", "u"},
		{"redo in neovim", "<C-R>"},
		{"select the current word and replace it", "ciw"},
		{"select the current word and replace it with bar", "ciwbar<Esc>"},
		{"change the current word to baz in neovim", "ciwbaz<Esc>"},
		{"go to line 42 in neovim", "42G"},
		{"go to line 3 in neovim", "3G"},
		{"go to the last line in neovim", "G"},
		{"go to the end of the file in neovim", "G"},
		{"yank the current line in neovim", "yy"},
		{"yank this line in neovim", "yy"},
		{"duplicate this line in neovim", "yyp"},
		{"duplicate the current line in neovim", "yyp"},
		{"paste in neovim", "p"},
		{"search and replace foo with bar in neovim", ":%s/foo/bar/g<Enter>"},
		{"replace all foo with bar in neovim", ":%s/foo/bar/g<Enter>"},
		{"find and replace foo with bar in neovim", ":%s/foo/bar/g<Enter>"},
		{"replace foo with bar in neovim", ":%s/foo/bar/g<Enter>"},
		{"split vertically in neovim", ":vsplit<Enter>"},
		{"split horizontally in neovim", ":split<Enter>"},
		{"split the window in neovim", ":split<Enter>"},
		{"open a new tab in neovim", ":tabnew<Enter>"},
		{"next buffer in neovim", ":bn<Enter>"},
		{"go to the beginning of the line in neovim", "0"},
		{"delete to the end of the line in neovim", "D"},
		{"repeat the last change in neovim", "."},
		{"replace the current word with cat in neovim", "ciwcat<Esc>"},
		{"delete the current word in neovim", "diw"},
		{"comment this line in neovim", "I#<Esc>"},
		{"indent this line in neovim", ">>"},
		{"go to the first line and insert hello at the top in neovim", "ggIhello<Esc>"},
	} {
		p, ok := neovimPlanFor(tc.request)
		if !ok {
			t.Errorf("%q: no Neovim plan", tc.request)
			continue
		}
		if p.Seq != tc.seq {
			t.Errorf("%q -> %q (keys %q text %q), want %q", tc.request, p.Seq, p.Keys, p.Text, tc.seq)
		}
	}
	// A request that is not an edit has no plan (so the engine is not hijacked).
	for _, req := range []string{"open a browser", "take a screenshot", "what time is it"} {
		if p, ok := neovimPlanFor(req); ok {
			t.Errorf("%q was read as a Neovim edit: %+v", req, p)
		}
	}
}

// The new edit requests of round 3: the plan carries the keys, the insert
// text and whether Esc / Enter is pressed — every insert edit leaves insert
// mode again, every ex command ends with Enter, a pure move changes no text.
func TestNeovimPlanKeysTextAndModes(t *testing.T) {
	for _, tc := range []struct {
		request string
		keys    string
		text    string
		esc     bool
		enter   bool
		motion  bool
	}{
		{"go to line 3 in neovim", "3G", "", false, false, true},
		{"go to the end of the file in neovim", "G", "", false, false, true},
		{"replace the current word with cat in neovim", "ciw", "cat", true, false, false},
		{"delete the current word in neovim", "diw", "", false, false, false},
		{"undo in neovim", "u", "", false, false, false},
		{"redo in neovim", "ctrl+r", "", false, false, false},
		{"comment this line in neovim", "I#", "", true, false, false},
		{"indent this line in neovim", ">>", "", false, false, false},
		{"find and replace foo with bar in neovim", ":%s/foo/bar/g", "", false, true, false},
		{"split the window in neovim", ":split", "", false, true, false},
		{"open a new tab in neovim", ":tabnew", "", false, true, false},
		{"duplicate this line in neovim", "yyp", "", false, false, false},
	} {
		p, ok := neovimPlanFor(tc.request)
		if !ok {
			t.Errorf("%q: no Neovim plan", tc.request)
			continue
		}
		if p.Keys != tc.keys || p.Text != tc.text || p.Esc != tc.esc || p.Enter != tc.enter || p.Motion != tc.motion {
			t.Errorf("%q plan = keys %q text %q esc %v enter %v motion %v, want keys %q text %q esc %v enter %v motion %v",
				tc.request, p.Keys, p.Text, p.Esc, p.Enter, p.Motion, tc.keys, tc.text, tc.esc, tc.enter, tc.motion)
		}
	}
	// An insert-mode edit always ends with Esc in its reported sequence.
	for _, req := range []string{"replace the current word with cat in neovim", "comment this line in neovim", "insert hello at the top in neovim"} {
		p, ok := neovimPlanFor(req)
		if !ok || !p.Esc || !strings.HasSuffix(p.Seq, "<Esc>") {
			t.Errorf("%q leaves insert mode open: %+v", req, p)
		}
	}
}

// A Neovim edit whose words name no desktop concept of their own ("comment
// this line in neovim", "split the window in neovim") still resolves: the
// planner knows the keys, so the target is Neovim with the action they mean.
func TestNeovimEditResolution(t *testing.T) {
	s := newTestSpace(t)
	for _, tc := range []struct{ request, action string }{
		{"comment this line in neovim", "act.type"},
		{"duplicate this line in neovim", "act.copy"},
		{"indent this line in neovim", "act.set"},
		{"split the window in neovim", "act.tile"},
	} {
		res := ResolveLocalCtx(s.Graph(), tc.request, ResolveContext{})
		if res == nil {
			t.Errorf("%q did not resolve", tc.request)
			continue
		}
		if res.ConceptID != "app.neovim" || res.ActionID != tc.action || res.ActOn != "app.neovim" {
			t.Errorf("%q resolved to %s %s on %s, want app.neovim %s", tc.request, res.ConceptID, res.ActionID, res.ActOn, tc.action)
		}
	}
	// A request that does not mention Neovim is not read as a Neovim edit.
	if res := ResolveLocalCtx(s.Graph(), "comment this line", ResolveContext{}); res != nil && res.ConceptID == "app.neovim" {
		t.Errorf("\"comment this line\" (no Neovim named) resolved to app.neovim: %+v", res)
	}
}

// An edit in Neovim is typed in the terminal that shows nvim and confirmed
// by the screen: ":wq" leaves the editor, "/foo<Enter>" changes the screen.
func TestNeovimEditStepInTerminal(t *testing.T) {
	setHostPrograms(t, map[string]bool{"nvim": true, "neovim": false, "Neovim": true})
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "open neovim", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open: %v", err)
	}
	if d.term == nil || d.term.tui != "nvim" {
		t.Fatalf("nvim is not running: %+v (%s)", d.term, rep.detail)
	}
	// A search: /foo then Enter — the terminal shows nvim and the screen
	// changes (the search line is drawn).
	r2, rep2 := d.runner(s, "search for foo in neovim", false)
	if err := r2.Run(context.Background()); err != nil {
		t.Fatalf("search: %v", err)
	}
	if ep := r2.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("search outcome = %+v (%s)", r2.Episode(), rep2.detail)
	}
	if !strings.Contains(strings.Join(d.tuiTyped, "|"), "/foo") {
		t.Fatalf("the search keys were not typed in the Neovim terminal: %q (detail %s)", d.tuiTyped, rep2.detail)
	}
	// A normal-mode edit: "delete this line in neovim" types dd (no Enter).
	r3a, rep3a := d.runner(s, "delete this line in neovim", false)
	if err := r3a.Run(context.Background()); err != nil {
		t.Fatalf("delete line: %v", err)
	}
	if ep := r3a.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("delete line outcome = %+v (%s)", r3a.Episode(), rep3a.detail)
	}
	if !strings.Contains(strings.Join(d.tuiTyped, "|"), "dd") {
		t.Fatalf("dd was not typed in the Neovim terminal: %q (%s)", d.tuiTyped, rep3a.detail)
	}
	// Save and quit: :wq leaves Neovim and the terminal is at its shell prompt.
	r3, rep3 := d.runner(s, "save the file and quit in neovim", false)
	if err := r3.Run(context.Background()); err != nil {
		t.Fatalf("save and quit: %v", err)
	}
	if ep := r3.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("save and quit outcome = %+v (%s)", r3.Episode(), rep3.detail)
	}
	if d.term == nil || d.term.tui != "" {
		t.Fatalf("nvim is still running after :wq: %+v", d.term)
	}
	if !strings.Contains(rep3.detail, ":wq") {
		t.Fatalf("detail does not report the key sequence: %q", rep3.detail)
	}
}

// The round-3 edits typed in the Neovim terminal: a word change types ciw and
// the new text and leaves insert mode with Esc; a comment types I# and Esc;
// find-and-replace and :split/:tabnew run on the command line with Enter; a
// line move changes no text and still completes because the keys reached the
// terminal.
func TestNeovimEditStepNewEdits(t *testing.T) {
	setHostPrograms(t, map[string]bool{"nvim": true, "neovim": false, "Neovim": true})
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "open neovim", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("open: %v", err)
	}
	if d.term == nil || d.term.tui != "nvim" {
		t.Fatalf("nvim is not running: %+v (%s)", d.term, rep.detail)
	}
	// Replace the current word with cat: ciw, the text, then Esc.
	d.tuiTyped, d.keys = nil, nil
	r2, rep2 := d.runner(s, "replace the current word with cat in neovim", false)
	if err := r2.Run(context.Background()); err != nil {
		t.Fatalf("change word: %v", err)
	}
	if ep := r2.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("change word outcome = %+v (%s)", r2.Episode(), rep2.detail)
	}
	typed := strings.Join(d.tuiTyped, "|")
	if !strings.Contains(typed, "ciw") || !strings.Contains(typed, "cat") {
		t.Fatalf("ciw and the new word were not typed: %q (%s)", d.tuiTyped, rep2.detail)
	}
	if len(d.keys) < 2 || d.keys[len(d.keys)-1] != "esc" {
		t.Fatalf("insert mode was not left with Esc after typing the word: keys %q", d.keys)
	}
	if !strings.Contains(rep2.detail, "ciwcat<Esc>") {
		t.Fatalf("detail does not report ciwcat<Esc>: %q", rep2.detail)
	}
	// Comment the line: I#, then Esc.
	d.tuiTyped, d.keys = nil, nil
	r3, rep3 := d.runner(s, "comment this line in neovim", false)
	if err := r3.Run(context.Background()); err != nil {
		t.Fatalf("comment: %v", err)
	}
	if ep := r3.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("comment outcome = %+v (%s)", r3.Episode(), rep3.detail)
	}
	if !strings.Contains(strings.Join(d.tuiTyped, "|"), "I#") {
		t.Fatalf("I# was not typed: %q (%s)", d.tuiTyped, rep3.detail)
	}
	if len(d.keys) == 0 || d.keys[len(d.keys)-1] != "esc" {
		t.Fatalf("comment did not leave insert mode with Esc: keys %q", d.keys)
	}
	// Find and replace: :%s/foo/bar/g on the command line, then Enter.
	d.tuiTyped, d.keys = nil, nil
	r4, rep4 := d.runner(s, "find and replace foo with bar in neovim", false)
	if err := r4.Run(context.Background()); err != nil {
		t.Fatalf("find and replace: %v", err)
	}
	if ep := r4.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("find and replace outcome = %+v (%s)", r4.Episode(), rep4.detail)
	}
	if !strings.Contains(strings.Join(d.tuiTyped, "|"), "%s/foo/bar/g") {
		t.Fatalf("the substitute command was not typed: %q (%s)", d.tuiTyped, rep4.detail)
	}
	// :split and :tabnew.
	for _, tc := range []struct{ req, keys string }{
		{"split the window in neovim", "split"},
		{"open a new tab in neovim", "tabnew"},
	} {
		d.tuiTyped, d.keys = nil, nil
		rx, repx := d.runner(s, tc.req, false)
		if err := rx.Run(context.Background()); err != nil {
			t.Fatalf("%s: %v", tc.req, err)
		}
		if ep := rx.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
			t.Fatalf("%s outcome = %+v (%s)", tc.req, rx.Episode(), repx.detail)
		}
		if !strings.Contains(strings.Join(d.tuiTyped, "|"), tc.keys) {
			t.Fatalf("%s: %q was not typed: %q (%s)", tc.req, tc.keys, d.tuiTyped, repx.detail)
		}
	}
	// Go to line 3: 3G is a move (no text changes) and completes.
	d.tuiTyped, d.keys = nil, nil
	r5, rep5 := d.runner(s, "go to line 3 in neovim", false)
	if err := r5.Run(context.Background()); err != nil {
		t.Fatalf("goto line: %v", err)
	}
	if ep := r5.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("goto line outcome = %+v (%s)", r5.Episode(), rep5.detail)
	}
	if !strings.Contains(strings.Join(d.tuiTyped, "|"), "3G") {
		t.Fatalf("3G was not typed: %q (%s)", d.tuiTyped, rep5.detail)
	}
}

// A command that exits 0 may have installed a program: the cached command
// probes are dropped before the done-check reads them (a stale "not
// installed" answer cached before the install otherwise failed the fresh
// install with "finished without doing it").
func TestRunVisibleForgetsCommandCacheBeforeDone(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, _ := d.runner(s, "echo hello", false)
	commandWorksCache.mu.Lock()
	if commandWorksCache.at == nil {
		commandWorksCache.at, commandWorksCache.good = map[string]time.Time{}, map[string]bool{}
	}
	commandWorksCache.at["sh"] = time.Now()
	commandWorksCache.good["sh"] = false
	commandWorksCache.mu.Unlock()
	defer forgetCommandWorks()
	did, err := r.runVisible(context.Background(), "echo hello", "testing the command cache", func() bool {
		return commandWorksCached("sh")
	})
	if !did || err != nil {
		t.Fatalf("runVisible = (%v, %v), want the done-check to see the fresh probe", did, err)
	}
}

// A Neovim edit request is not run in a different editor's window, and the
// key sequence is only typed when nvim is actually on screen in a terminal.
func TestNeovimEditStepNeedsNeovimOnScreen(t *testing.T) {
	setHostPrograms(t, map[string]bool{"nvim": true, "neovim": false, "Neovim": true})
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	r, _ := d.runner(s, "delete this line in neovim", false)
	res := ResolveLocalCtx(s.Graph(), "delete this line in neovim", ResolveContext{})
	if res == nil {
		t.Fatal("delete this line in neovim did not resolve")
	}
	did, err := r.neovimEditStep(context.Background(), res)
	if err != nil || did {
		t.Fatalf("neovimEditStep with no Neovim on screen = (%v, %v), want (false, nil)", did, err)
	}
	if len(d.tuiTyped) != 0 || len(d.typed) != 0 {
		t.Fatalf("keys were typed with no Neovim on screen: %q %q", d.typed, d.tuiTyped)
	}
}
