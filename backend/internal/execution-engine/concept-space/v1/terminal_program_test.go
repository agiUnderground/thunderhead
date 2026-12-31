package conceptspace

import (
	"context"
	"encoding/json"
	"image"
	"image/color"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// setHostPrograms pins what the engine's host probes (commandWorksCached and
// findInstalledApp) say about a few programs for one test: the tests do not
// depend on which editors the machine running them happens to have.
func setHostPrograms(t *testing.T, state map[string]bool) {
	t.Helper()
	forgetCommandWorks()
	findAppCache.mu.Lock()
	findAppCache.at, findAppCache.cmd, findAppCache.ok = map[string]time.Time{}, map[string]string{}, map[string]bool{}
	for k, ok := range state {
		findAppCache.at[strings.ToLower(k)] = time.Now()
		findAppCache.cmd[strings.ToLower(k)] = k
		findAppCache.ok[strings.ToLower(k)] = ok
	}
	findAppCache.mu.Unlock()
	commandWorksCache.mu.Lock()
	if commandWorksCache.at == nil {
		commandWorksCache.at = map[string]time.Time{}
	}
	if commandWorksCache.good == nil {
		commandWorksCache.good = map[string]bool{}
	}
	for k, ok := range state {
		commandWorksCache.at[k] = time.Now()
		commandWorksCache.good[k] = ok
	}
	commandWorksCache.mu.Unlock()
	orig := terminalProgramProcessRunning
	terminalProgramProcessRunning = func(string) bool { return false }
	t.Cleanup(func() {
		terminalProgramProcessRunning = orig
		forgetCommandWorks()
	})
}

// terminalProgramTestWindows is the window list of a desktop holding one
// terminal window (id 2, rect r).
func terminalProgramTestWindows(r Rect) string {
	type win struct {
		ID         int            `json:"id"`
		Title      string         `json:"title"`
		Class      string         `json:"class"`
		Instance   string         `json:"instance"`
		Visible    bool           `json:"visible"`
		Active     bool           `json:"active"`
		Type       string         `json:"type"`
		Position   map[string]int `json:"position"`
		Size       map[string]int `json:"size"`
		WindowType string         `json:"windowType"`
	}
	out := struct {
		Windows []win `json:"windows"`
	}{Windows: []win{{
		ID: 2, Title: "Terminal - user@host: /tmp", Class: "Xfce4-terminal", Instance: "xfce4-terminal",
		Visible: true, Active: true, Type: "NORMAL", WindowType: "NORMAL",
		Position: map[string]int{"x": r.X0, "y": r.Y0}, Size: map[string]int{"width": r.W(), "height": r.H()},
	}}}
	b, _ := json.Marshal(out)
	return string(b)
}

// drawTerminalUI paints a terminal window on a synthetic screen: the editor's
// ~ column down the left edge and the program's own text where it draws it.
func drawTerminalUI(t *testing.T, d *textDrawer, r Rect, tui string) *Observation {
	t.Helper()
	img := image.NewRGBA(image.Rect(0, 0, 1920, 1080))
	fill(img, Rect{0, 0, 1920, 1080}, color.RGBA{30, 34, 40, 255})
	fill(img, r, color.RGBA{24, 24, 24, 255})
	white := color.RGBA{232, 232, 232, 255}
	switch tui {
	case "vim", "nvim":
		for i := 0; i < 9; i++ {
			d.draw(img, r.X0+8, r.Y0+60+i*46, "~", color.RGBA{90, 110, 200, 255})
		}
		cx := r.X0 + r.W()/2
		if tui == "nvim" {
			d.draw(img, cx-60, r.Y0+240, "NVIM v0.11.6", white)
			d.draw(img, cx-230, r.Y0+280, "Nvim is open source and freely distributable", white)
		} else {
			d.draw(img, cx-70, r.Y0+240, "VIM - Vi IMproved", white)
			d.draw(img, cx-100, r.Y0+280, "version 9.1.2141", white)
			d.draw(img, cx-220, r.Y0+320, "Vim is open source and freely distributable", white)
		}
	case "shell":
		d.draw(img, r.X0+16, r.Y0+40, "user@host:/tmp$ vim", white)
		d.draw(img, r.X0+16, r.Y0+62, "user@host:/tmp$ nvim", white)
		d.draw(img, r.X0+16, r.Y0+84, "bash: nvim: command not found", white)
		d.draw(img, r.X0+16, r.Y0+106, "user@host:/tmp$", white)
	}
	obs := NewObservation(1, img, nil)
	obs.Windows = terminalProgramTestWindows(r)
	return obs
}

// Neovim is a program of its own (its binary is nvim; its package is neovim),
// Vim is vim, and the two never resolve to one another. The TUI programs are
// known to run inside a terminal (no window of their own).
func TestTerminalProgramKnowledge(t *testing.T) {
	g := SeedGraph()
	for _, tc := range []struct{ text, concept, action string }{
		{"open neovim", "app.neovim", "act.open"},
		{"open nvim", "app.neovim", "act.open"},
		{"open vim", "app.vim", "act.open"},
		{"open vi", "app.vim", "act.open"},
		{"open nano", "app.nano", "act.open"},
		{"open htop", "app.htop", "act.open"},
		{"quit neovim", "app.neovim", "act.close"},
		{"close vim", "app.vim", "act.close"},
	} {
		res := ResolveLocalCtx(g, tc.text, ResolveContext{})
		if res == nil || res.ConceptID != tc.concept || res.ActionID != tc.action {
			t.Errorf("%q resolved to %+v, want %s/%s", tc.text, res, tc.concept, tc.action)
		}
	}
	// Vim's aliases never name Neovim and the other way round: "open vim"
	// cannot resolve to Neovim (whose screen would then satisfy it), and a
	// browser page titled after one is not the other.
	vim, _ := g.Get("app.vim")
	nvim, _ := g.Get("app.neovim")
	for _, a := range append([]string{vim.Name}, vim.Aliases...) {
		if strings.Contains(strings.ToLower(a), "nvim") || strings.Contains(strings.ToLower(a), "neovim") {
			t.Errorf("app.vim is named %q, which names Neovim", a)
		}
	}
	for _, a := range append([]string{nvim.Name}, nvim.Aliases...) {
		if a == "vim" || a == "vi" {
			t.Errorf("app.neovim is named %q, which names Vim", a)
		}
	}
	for _, id := range []string{"app.vim", "app.neovim", "app.nano", "app.htop"} {
		if !terminalHostedProgram(g, id) {
			t.Errorf("%s is not marked as running inside a terminal", id)
		}
		if len(g.Out(id, RelExpect)) > 0 {
			for _, e := range g.Out(id, RelExpect) {
				if e.To == "desktop.window" {
					t.Errorf("%s still expects a window of its own", id)
				}
			}
		}
	}
	for _, id := range []string{"app.firefox", "app.gedit", "desktop.text-editor"} {
		if terminalHostedProgram(g, id) {
			t.Errorf("%s is wrongly marked as a terminal program", id)
		}
	}
	// Neovim's install names its package (neovim), not its binary (nvim).
	found := false
	for _, e := range g.Out("app.neovim", RelDoneBy) {
		if e.MetaString("action") == "act.install" {
			if cmd := e.MetaString("cmd"); cmd == "{installer} install -y neovim" {
				found = true
			} else if strings.Contains(cmd, "install") {
				t.Errorf("neovim install way = %q, want the neovim package", cmd)
			}
		}
	}
	if !found {
		t.Fatal("no install way naming the neovim package")
	}
}

// The proof that vim or neovim is running in a terminal is its own screen:
// vim's "VIM - Vi IMproved", neovim's "NVIM v0.11.6" / "Nvim is open source",
// or the editor's ~ frame with its process running. A shell prompt showing
// the typed command (or "command not found") is never evidence.
func TestTerminalProgramEvidence(t *testing.T) {
	s := newTestSpace(t)
	d := newTextDrawer(t)
	r := NewRunner(RunnerDeps{Space: s})
	rect := Rect{40, 200, 1900, 880}
	term := &x11Window{ID: 2, Title: "Terminal - user@host: /tmp", Class: "Xfce4-terminal", Instance: "xfce4-terminal", X: rect.X0, Y: rect.Y0, Width: rect.W(), Height: rect.H()}

	// In the unit test the host may not be running the editor: the process
	// step of the evidence is stubbed (the screen text is the proof here).
	orig := terminalProgramProcessRunning
	terminalProgramProcessRunning = func(string) bool { return false }
	t.Cleanup(func() { terminalProgramProcessRunning = orig })

	vimObs := drawTerminalUI(t, d, rect, "vim")
	if _, ok := r.terminalProgramEvidence(vimObs, term, "app.vim"); !ok {
		t.Fatal("vim's own screen (VIM - Vi IMproved) was not recognized as Vim")
	}
	if _, ok := r.terminalProgramEvidence(vimObs, term, "app.neovim"); ok {
		t.Fatal("vim's screen was taken for Neovim")
	}
	nvimObs := drawTerminalUI(t, d, rect, "nvim")
	if _, ok := r.terminalProgramEvidence(nvimObs, term, "app.neovim"); !ok {
		t.Fatal("neovim's own screen (NVIM v0.11.6) was not recognized as Neovim")
	}
	if _, ok := r.terminalProgramEvidence(nvimObs, term, "app.vim"); ok {
		t.Fatal("neovim's screen was taken for Vim (nvim is not vim)")
	}
	shellObs := drawTerminalUI(t, d, rect, "shell")
	for _, prog := range []string{"app.vim", "app.neovim"} {
		if _, ok := r.terminalProgramEvidence(shellObs, term, prog); ok {
			t.Errorf("a shell prompt echoing %s was taken for the program running", prog)
		}
	}
	// A window title that names the program ("~ - NVIM") is evidence when the
	// terminal is not at a shell prompt.
	if !tuiProgramMatches("app.neovim", "~ - NVIM") || tuiProgramMatches("app.vim", "~ - NVIM") {
		t.Fatal("title matching mixes vim and neovim")
	}
	if !tuiProgramMatches("app.vim", "VIM - Vi IMproved") || !tuiProgramMatches("app.neovim", "NVIM v0.11.6") {
		t.Fatal("intro text matching failed")
	}
	if tuiProgramMatches("app.vim", "Nvim is open source and freely distributable") {
		t.Fatal(`"nvim" matched the word "vim"`)
	}
}

// The user's complaint: "open neovim" claimed success ("already so, vim is on
// the screen") with only a browser window on the desktop. A browser window —
// even one whose title carries "vim" or "neovim" — is not the editor on
// screen, and neither is a terminal sitting at a shell prompt.
func TestBrowserWindowIsNotEditorAlreadySo(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).img
	wj := func(title, class string) string {
		return `{"windows":[{"id":7,"title":"` + title + `","class":"` + class + `","instance":"` + class + `","type":"NORMAL","windowType":"NORMAL","visible":true,"active":true,"x":0,"y":0,"width":1200,"height":800}]}`
	}
	mk := func(title, class string) *Runner {
		return NewRunner(RunnerDeps{
			Space: s, TaskID: "t-1", Request: "open neovim",
			Capture:    func(context.Context) (image.Image, error) { return img, nil },
			Windows:    func(context.Context) (string, error) { return wj(title, class), nil },
			NoSentinel: true, PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond,
		})
	}
	for _, c := range []struct{ title, class string }{
		{"neovim - Google Search", "chromium-browser"},
		{"vim - Google Search", "chromium-browser"},
		{"Vim", "Thunar"},
		{"nvim", "Xfce4-terminal"}, // a terminal at a shell prompt whose title has the word
	} {
		r := mk(c.title, c.class)
		for _, prog := range []string{"app.neovim", "app.vim"} {
			res := &Resolution{ConceptID: prog, ConceptName: "Neovim", ActionID: "act.open", ActOn: prog}
			if prog == "app.vim" {
				res.ConceptName = "Vim"
			}
			if r.alreadySo(context.Background(), res, prog) {
				t.Errorf("window %q (%s) counted as %s on screen already", c.title, c.class, prog)
			}
		}
	}
}

// "open vim" on a desktop with a terminal already open types vim at its
// prompt and confirms it from the editor's own screen — not from a window
// titled after it, and never as "already so".
func TestOpenVimInTerminal(t *testing.T) {
	setHostPrograms(t, map[string]bool{"vim": true, "vi": true, "Vim": true, "nvim": false, "neovim": false, "Neovim": false})
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "open vim", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if d.term == nil || d.term.tui != "vim" {
		t.Fatalf("vim is not running in the terminal: %+v (typed %q)", d.term, d.typed)
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "vim") {
		t.Fatalf("vim was not typed at the terminal prompt: %q", d.typed)
	}
	if strings.Contains(strings.ToLower(rep.detail), "already so") {
		t.Fatalf("detail claims already so: %q", rep.detail)
	}
	low := strings.ToLower(rep.detail)
	if !strings.Contains(low, "vim") || strings.Contains(low, "neovim") {
		t.Fatalf("detail = %q, want vim (not neovim)", rep.detail)
	}
}

// "open neovim" over an idle terminal: nvim is typed there, and the Neovim
// screen (NVIM v0.11.6) is the confirmation. "quit neovim" then leaves nvim
// with :q and the terminal back at its shell prompt.
func TestOpenNeovimReusesTerminalThenQuit(t *testing.T) {
	setHostPrograms(t, map[string]bool{"nvim": true, "neovim": false, "Neovim": true, "vim": false, "vi": false, "Vim": false})
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "open neovim", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if d.term == nil || d.term.tui != "nvim" {
		t.Fatalf("nvim is not running in the terminal: %+v (typed %q)", d.term, d.typed)
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "nvim") {
		t.Fatalf("nvim was not typed at the terminal prompt: %q", d.typed)
	}
	low := strings.ToLower(rep.detail)
	if !strings.Contains(low, "neovim") || strings.Contains(low, "already so") {
		t.Fatalf("detail = %q, want the Neovim screen as confirmation", rep.detail)
	}
	// The terminal already open was reused: no second terminal was started.
	n := 0
	for _, c := range d.commands {
		if strings.Contains(c, "terminal") {
			n++
		}
	}
	if n != 0 {
		t.Fatalf("a new terminal was opened for open neovim over an idle one: %q", d.commands)
	}

	// Quitting the editor: :q is typed in its terminal; the terminal stays
	// open at its shell prompt.
	r2, rep2 := d.runner(s, "quit neovim", false)
	if err := r2.Run(context.Background()); err != nil {
		t.Fatalf("quit run: %v", err)
	}
	if ep := r2.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("quit outcome = %+v (%s)", r2.Episode(), rep2.detail)
	}
	if d.term == nil || d.term.tui != "" {
		t.Fatalf("nvim is still running in the terminal: %+v", d.term)
	}
	if !strings.Contains(strings.Join(d.typed, "|"), ":q") {
		t.Fatalf(":q was not typed to quit nvim: %q", d.typed)
	}
	if !strings.Contains(strings.ToLower(rep2.detail), "neovim") {
		t.Fatalf("quit detail = %q", rep2.detail)
	}
}

// A terminal running an editor is not a shell to type into: "open neovim"
// with vim open in the only terminal opens a second terminal instead of
// typing the command into vim.
func TestTerminalRunningEditorIsNotAShell(t *testing.T) {
	setHostPrograms(t, map[string]bool{"nvim": true, "neovim": false, "Neovim": true, "vim": true, "vi": true, "Vim": true})
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	d.term.tui = "vim"
	d.newTerminalOnRun = true
	r, rep := d.runner(s, "open neovim", false)
	ctx := context.Background()
	if term := r.shellTerminal(ctx); term != nil {
		t.Fatalf("a terminal running vim was taken for a shell: %+v", term)
	}
	r2, rep2 := d.runner(s, "open neovim", false)
	_ = r
	_ = rep
	if err := r2.Run(ctx); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r2.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r2.Episode(), rep2.detail)
	}
	if d.term == nil || d.term.tui != "nvim" {
		t.Fatalf("the new terminal's nvim is not running: %+v (typed %q)", d.term, d.typed)
	}
}

// "open neovim" when nvim is not installed leaves the engine's own path to
// install it first (the neovim package), rather than running a missing
// binary in a terminal.
func TestOpenNeovimWithoutBinaryIsLeftToInstall(t *testing.T) {
	setHostPrograms(t, map[string]bool{"nvim": false, "neovim": false, "Neovim": false})
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	r, rep := d.runner(s, "open neovim", false)
	res := ResolveLocalCtx(s.Graph(), "open neovim", ResolveContext{})
	if res == nil || res.ActOn != "app.neovim" {
		t.Fatalf("resolve = %+v", res)
	}
	did, err := r.terminalProgramStep(context.Background(), res)
	if err != nil || did {
		t.Fatalf("terminalProgramStep = (%v, %v), want (false, nil) so the install path runs", did, err)
	}
	_ = rep
}
