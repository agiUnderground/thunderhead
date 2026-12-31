package conceptspace

import (
	"context"
	"strings"
	"testing"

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
		"act.close":   {":q", ":q!"},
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
		{"save the file and quit", ":wq<Enter>"},
		{"save and quit in neovim", ":wq<Enter>"},
		{"save the file in neovim", ":w<Enter>"},
		{"quit without saving in neovim", ":q!<Enter>"},
		{"undo in neovim", "u"},
		{"redo in neovim", "<C-R>"},
		{"select the current word and replace it", "ciw"},
		{"select the current word and replace it with bar", "ciwbar<Esc>"},
		{"change the current word to baz in neovim", "ciwbaz<Esc>"},
		{"go to line 42 in neovim", "42G"},
		{"go to the last line in neovim", "G"},
		{"yank the current line in neovim", "yy"},
		{"paste in neovim", "p"},
		{"search and replace foo with bar in neovim", ":%s/foo/bar/g<Enter>"},
		{"replace all foo with bar in neovim", ":%s/foo/bar/g<Enter>"},
		{"split vertically in neovim", ":vsplit<Enter>"},
		{"split horizontally in neovim", ":split<Enter>"},
		{"open a new tab in neovim", ":tabnew<Enter>"},
		{"next buffer in neovim", ":bn<Enter>"},
		{"go to the beginning of the line in neovim", "0"},
		{"delete to the end of the line in neovim", "D"},
		{"repeat the last change in neovim", "."},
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
