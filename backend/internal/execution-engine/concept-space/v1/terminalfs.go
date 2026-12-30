package conceptspace

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- The file system through a terminal (or a file manager) ---------------
//
// A terminal reaches the file system from its prompt: cd changes the folder
// the shell is in, ls shows what a folder holds, mkdir makes a folder in it.
// The request says which folder and what to do there; a person does it in
// the terminal that is open (or opens one), and the result is read off the
// screen — pwd and the prompt after cd, the listing after ls, the exit status
// and the folder on disk after mkdir.
//
// Without a terminal the file manager does the same: it is walked to the
// folder through its location bar (Ctrl+L, the path, Enter), what it shows
// is verified from its title and its location bar before anything is made
// in it, and the folder made is checked to exist and to appear there.

// filesystemStep runs a request about a folder (go to it, list it, make a
// folder in it) the way a person would. It reports whether the request was
// such a step (false: the usual ways).
func (r *Runner) filesystemStep(ctx context.Context, res *Resolution) (bool, error) {
	if res == nil || r.deps.Actuator == nil {
		return false, nil
	}
	term := r.terminalFS()
	switch res.ActionID {
	case "act.cd":
		path := r.fsPath(res)
		if path == "" {
			return true, r.fail(ctx, "no folder was named to go to")
		}
		if term {
			return true, r.terminalChangeDir(ctx, path)
		}
		return true, r.fileManagerGoTo(ctx, path)
	case "act.list":
		path := r.fsPath(res)
		dirsOnly := r.requestNamesDirectories()
		if term {
			return true, r.terminalList(ctx, path, dirsOnly)
		}
		return true, r.fileManagerList(ctx, path, dirsOnly)
	case "act.create":
		name, _ := res.Params["name"].(string)
		if name == "" {
			return false, nil
		}
		path := r.fsPath(res)
		if term {
			return true, r.terminalCreateFolder(ctx, path, name)
		}
		return true, r.fileManagerCreateFolder(ctx, path, name)
	case "act.type":
		// "type ls" in a terminal: typed at its prompt, where a person sees
		// it (the terminal's own content is what changes).
		text, _ := res.Params["text"].(string)
		if text == "" {
			return false, nil
		}
		if !isTerminalConcept(r.s.graph, res.ActOn) && !isTerminalConcept(r.s.graph, res.ConceptID) {
			return false, nil
		}
		return true, r.terminalTypeText(ctx, text)
	case "act.open":
		// "go to /etc" kept its act.open shape when no terminal is named
		// (desktop.file-manager / act.open on a folder), and "open file
		// manager at /etc" opens it at the folder.
		path := r.fsPath(res)
		if path == "" {
			return false, nil
		}
		if isFolderConcept(r.s.graph, res.ActOn) {
			if term {
				return true, r.terminalChangeDir(ctx, path)
			}
			return true, r.fileManagerGoTo(ctx, path)
		}
		if res.ActOn == "desktop.file-manager" && res.ConceptID == "desktop.file-manager" {
			return true, r.fileManagerGoTo(ctx, path)
		}
	}
	return false, nil
}

// terminalFS reports whether the file system work is done in a terminal: the
// task opened one for it (an earlier step), or the request names one.
func (r *Runner) terminalFS() bool {
	return r.deps.PreferTerminal || requestNamesTerminal(r.s, r.deps.Request)
}

// requestNamesDirectories reports whether the request asks for folders only
// ("list all directories", "list the folders").
func (r *Runner) requestNamesDirectories() bool {
	for _, w := range Tokenize(strings.ToLower(r.deps.Request)) {
		switch w {
		case "directory", "directories", "folder", "folders", "dir", "dirs", "subdirectory", "subdirectories", "subfolder", "subfolders":
			return true
		}
	}
	return false
}

// fsPath is the absolute host path a resolution's folder stands for: its
// path parameter, or the path the folder concept is ("/etc" for dir.etc).
// "" when it names no folder.
func (r *Runner) fsPath(res *Resolution) string {
	p, _ := res.Params["path"].(string)
	if p == "" {
		p = folderPathFor(r.s.graph, res.ActOn)
	}
	if p == "" && !isTerminalConcept(r.s.graph, res.ConceptID) && res.ConceptID != "desktop.file-manager" {
		p = folderPathFor(r.s.graph, res.ConceptID)
	}
	if p == "" {
		return ""
	}
	return filepath.Clean(expandPath(p))
}

func homeDir() string {
	if h, err := os.UserHomeDir(); err == nil && h != "" {
		return h
	}
	return os.Getenv("HOME")
}

// ---- The terminal's side ---------------------------------------------------

// terminalTail reads the last n lines the terminal on screen shows, with the
// geometric letter reader.
func (r *Runner) terminalTail(ctx context.Context, n int) (string, *x11Window, *Observation) {
	obs := r.observe(ctx, false)
	if obs == nil {
		return "", nil, nil
	}
	term := r.visibleTerminalIn(obs)
	if term == nil {
		return "", nil, obs
	}
	return strings.Join(terminalLastLines(obs, term.rect(), n), " "), term, obs
}

// terminalTailLines reads the last n lines the terminal shows.
func (r *Runner) terminalTailLines(ctx context.Context, n int) []string {
	obs := r.observe(ctx, false)
	if obs == nil {
		return nil
	}
	term := r.visibleTerminalIn(obs)
	if term == nil {
		return nil
	}
	return terminalLastLines(obs, term.rect(), n)
}

// terminalLastLines reads the last n lines the terminal shows (the prompt is
// the last of them).
func terminalLastLines(obs *Observation, r Rect, n int) []string {
	if obs == nil {
		return nil
	}
	r = r.Clamp(obs.W, obs.H)
	if r.W() < 40 || r.H() < 20 {
		return nil
	}
	px := &Pixels{obs: obs, prober: "desktop.output"}
	bg := lineBackground(px, r)
	bands := textBands(px, r, bg)
	if len(bands) > n {
		bands = bands[len(bands)-n:]
	}
	var out []string
	for _, b := range bands {
		if rd := readLine(px, b, nil); strings.TrimSpace(rd.Text) != "" {
			out = append(out, strings.TrimSpace(rd.Text))
		}
	}
	return out
}

// replPromptLine reads the last line at the left edge of the terminal — the
// prompt line where Python shows ">>>" — from the pixels. Terminal lines are
// close together (a line's descenders almost touch the next), so the line is
// cut out of the terminal's bottom-left corner instead of by text bands: the
// bottom-most ink row of a narrow left slice is the line's bottom, and the
// glyphs of ">>>" are read from the box just above it.
func replPromptLine(obs *Observation, term *x11Window) string {
	if obs == nil || term == nil {
		return ""
	}
	r := term.rect().Clamp(obs.W, obs.H)
	if r.W() < 60 || r.H() < 40 {
		return ""
	}
	px := &Pixels{obs: obs, prober: "desktop.output"}
	bg := regionColor(px, r)
	scanX1 := r.X0 + min(44, r.W()/4)
	bottom := -1
	for y := r.Y1 - min(14, r.H()/8); y > r.Y0; y-- {
		ink := false
		for x := r.X0; x < scanX1; x++ {
			if dist(px.At(x, y), bg) > 48 {
				ink = true
				break
			}
		}
		if ink {
			bottom = y
			break
		}
	}
	if bottom < 0 {
		return ""
	}
	// The line is read in a few boxes around its bottom row: a narrow one
	// leaves the block cursor out, a wider one catches larger fonts; the
	// block cursor can be taller than the text, so the box ends at the row
	// itself.
	for _, w := range []int{40, 80, 120} {
		x1 := min(r.X1, r.X0+min(w, r.W()/4))
		for _, h := range []int{11, 17} {
			band := Rect{r.X0 + 1, bottom - h, x1, bottom + 1}.Clamp(obs.W, obs.H)
			if rd := readLine(px, band, nil); strings.Contains(rd.Text, ">>>") {
				return rd.Text
			}
		}
	}
	return ""
}

// replErrorAbove reads the line above the prompt (a shell's "command not
// found"): "" when nothing readable is there.
func replErrorAbove(obs *Observation, term *x11Window) string {
	if obs == nil || term == nil {
		return ""
	}
	r := term.rect().Clamp(obs.W, obs.H)
	if r.W() < 60 || r.H() < 60 {
		return ""
	}
	px := &Pixels{obs: obs, prober: "desktop.output"}
	bg := regionColor(px, r)
	scanX1 := r.X0 + min(44, r.W()/4)
	bottom := -1
	for y := r.Y1 - min(14, r.H()/8); y > r.Y0; y-- {
		ink := false
		for x := r.X0; x < scanX1; x++ {
			if dist(px.At(x, y), bg) > 48 {
				ink = true
				break
			}
		}
		if ink {
			bottom = y
			break
		}
	}
	if bottom < 0 {
		return ""
	}
	band := Rect{r.X0 + 1, bottom - 33, min(r.X1, r.X0+700), bottom - 15}.Clamp(obs.W, obs.H)
	return strings.TrimSpace(readLine(px, band, nil).Text)
}

// visibleTerminalIn is the terminal window of an observation (nil when none):
// on the desktop shown now (a window on another virtual desktop is not on
// screen — a click meant for it would land on the desktop).
func (r *Runner) visibleTerminalIn(obs *Observation) *x11Window {
	if obs == nil {
		return nil
	}
	curDesktop, _ := x11Desktops(obs)
	for _, w := range r.x11ProgramWindows(obs, "desktop.terminal") {
		if w.Minimized || w.Width <= 80 || w.Height <= 60 {
			continue
		}
		if curDesktop >= 0 && w.Desktop >= 0 && w.Desktop != curDesktop {
			continue // on another virtual desktop, not on screen
		}
		ww := w
		return &ww
	}
	return nil
}

// terminalByID is the terminal window with the given window-manager id.
func (r *Runner) terminalByID(ctx context.Context, id uint32) *x11Window {
	if id == 0 {
		return nil
	}
	obs := r.observe(ctx, false)
	if obs == nil {
		return nil
	}
	for _, w := range r.x11ProgramWindows(obs, "desktop.terminal") {
		if w.ID == id && !w.Minimized {
			ww := w
			return &ww
		}
	}
	return nil
}

// shellPromptLine reports whether a line read off a terminal is a shell
// waiting for a command: a prompt ending in "$", "#" or "%" ("user@host:~$",
// "[user@host ~]$", "root@host:/app#", fish's "user@host:~>"). A program's
// prompt is not one: Python's ">>> " and a continuation "... ".
func shellPromptLine(line string) bool {
	line = strings.TrimSpace(line)
	if len(line) < 2 || len(line) > 240 {
		return false
	}
	// A block cursor at the end of the prompt is read as a letter (I, l, B…):
	// the prompt is what is left without it.
	core := strings.TrimRight(line, "|IlB1 ")
	if len(core) < 2 {
		return false
	}
	if strings.HasPrefix(core, ">>>") || strings.HasPrefix(core, "...") || strings.HasPrefix(core, ">") {
		return false
	}
	switch core[len(core)-1] {
	case '$', '#':
		return true
	case '%', '>':
		// zsh's "%" and fish's ">" prompts read as user@host … or [user@host …]:
		// a bare "100%" is output, not a prompt.
		return strings.Contains(core, "@") || strings.Contains(core, "[") || strings.Contains(core, ":")
	}
	return false
}

// isProgramPromptLine reports whether a line is a running program's input
// prompt rather than a shell's: Python's ">>> " and continuation "... ",
// IPython's "In [1]:".
func isProgramPromptLine(line string) bool {
	l := strings.TrimSpace(line)
	return strings.HasPrefix(l, ">>>") || strings.HasPrefix(l, "...") || strings.HasPrefix(l, "In [") || strings.HasPrefix(l, "Out[")
}

// terminalAtShellPrompt reports whether the terminal shows a shell prompt on
// its last readable line. ok is false when no line can be read at all.
func terminalAtShellPrompt(obs *Observation, term *x11Window) (atPrompt, ok bool) {
	if obs == nil || term == nil {
		return false, false
	}
	// The last few lines are read: a scrollbar edge or the cursor block can
	// make a small band below the prompt (Konsole draws one).
	lines := terminalLastLines(obs, term.rect(), 3)
	if len(lines) == 0 {
		return false, false
	}
	for i := len(lines) - 1; i >= 0; i-- {
		line := strings.TrimSpace(lines[i])
		if len(line) < 2 {
			continue
		}
		// A program's prompt below any shell prompt is the one that counts:
		// a terminal running a REPL is not a shell.
		if isProgramPromptLine(line) {
			return false, true
		}
		if shellPromptLine(line) {
			return true, true
		}
	}
	return false, true
}

// looksLikeShellScript reports whether a command line is a shell script
// (compound commands, redirection, substitution, a cd/export) rather than a
// program and its arguments: a desktop's run dialog (KRunner, xfce4-appfinder)
// starts one program and is not a shell, so such a line is never typed there.
func looksLikeShellScript(cmd string) bool {
	c := strings.TrimSpace(cmd)
	if c == "" {
		return false
	}
	for _, pre := range []string{"cd ", "export ", "eval ", "if ", "for ", "while ", "mkdir ", "rm ", "cp ", "mv ", "chmod "} {
		if strings.HasPrefix(c, pre) {
			return true
		}
	}
	return strings.ContainsAny(c, ";&|$`<>\n")
}

// shellTerminal is a visible terminal at a shell prompt: a place a shell
// command can be typed into. A terminal running a program (a Python REPL)
// is not one — typing a shell line there runs it in the wrong program.
//
// The frame is captured fresh (not the sentinel's cached one): whether a
// window that just came to the front shows a prompt must be read from what
// is on screen now.
func (r *Runner) shellTerminal(ctx context.Context) *x11Window {
	obs := r.observe(ctx, false, time.Now())
	if obs == nil {
		return nil
	}
	return r.shellTerminalIn(obs)
}

// terminalCovered reports whether another application window may lie over the
// terminal: the pixels inside the terminal's rect would then be that window's,
// not the terminal's — a prompt read there would be the wrong window's.
// With stacking reported it is the window above; without it, any other window
// over a terminal that does not have the keyboard focus counts (a covered
// terminal cannot be judged from its pixels).
func terminalCovered(w x11Window, all []x11Window) bool {
	if w.Width <= 0 || w.Height <= 0 {
		return false
	}
	wr := w.rect()
	for _, o := range all {
		if o.ID == w.ID || !o.app() || o.Minimized {
			continue
		}
		ov := wr.Intersection(o.rect())
		if ov.Area() <= wr.Area()/5 {
			continue
		}
		if w.StackRank > 0 && o.StackRank > 0 {
			if o.StackRank > w.StackRank {
				return true
			}
			continue
		}
		if !w.Active {
			return true
		}
	}
	return false
}

// shellTerminalIn is shellTerminal on an observation already taken.
func (r *Runner) shellTerminalIn(obs *Observation) *x11Window {
	if obs == nil {
		return nil
	}
	curDesktop, _ := x11Desktops(obs)
	all := x11WindowsOf(obs)
	for _, w := range r.x11ProgramWindows(obs, "desktop.terminal") {
		if w.Minimized || w.Width <= 80 || w.Height <= 60 {
			continue
		}
		if curDesktop >= 0 && w.Desktop >= 0 && w.Desktop != curDesktop {
			continue
		}
		if terminalCovered(w, all) {
			continue // its pixels are another window's
		}
		ww := w
		if atPrompt, ok := terminalAtShellPrompt(obs, &ww); ok && atPrompt {
			return &ww
		}
	}
	return nil
}

// terminalWindows lists the visible terminal windows of an observation.
func (r *Runner) terminalWindows(ctx context.Context) []x11Window {
	obs := r.observe(ctx, false)
	if obs == nil {
		return nil
	}
	curDesktop, _ := x11Desktops(obs)
	var out []x11Window
	for _, w := range r.x11ProgramWindows(obs, "desktop.terminal") {
		if w.Minimized || w.Width <= 80 || w.Height <= 60 {
			continue
		}
		if curDesktop >= 0 && w.Desktop >= 0 && w.Desktop != curDesktop {
			continue
		}
		out = append(out, w)
	}
	return out
}

// terminalFocused reports whether the keyboard focus is on the terminal: the
// window manager's active window lies over it. A snapshot with no active
// window at all (no focus information) cannot tell and returns true.
func (r *Runner) terminalFocused(ctx context.Context, tr Rect) bool {
	obs := r.observe(ctx, false)
	if obs == nil {
		return true
	}
	anyActive := false
	cx, cy := tr.Center()
	for _, w := range x11WindowsOf(obs) {
		if !w.Active {
			continue
		}
		anyActive = true
		wr := w.rect()
		if wr.ContainsPoint(cx, cy) || wr.IoU(tr) >= 0.5 {
			return true
		}
	}
	return !anyActive
}

// raiseTerminal brings the terminal window to the front when another window
// overlaps it: what is typed at its prompt would otherwise go to the window
// in front, and what is read off its pixels would be that window's.
func (r *Runner) raiseTerminal(ctx context.Context, term *x11Window) *x11Window {
	if term == nil {
		return nil
	}
	obs := r.observe(ctx, false)
	if obs == nil {
		return term
	}
	tr := term.rect()
	covered := false
	for _, w := range x11WindowsOf(obs) {
		if w.ID == term.ID || !w.app() || w.Minimized {
			continue
		}
		wr := w.rect()
		if wr.IoU(tr) < 0.2 && wr.ContainmentOf(tr) < 0.3 {
			continue
		}
		if tagRank(w.StackRank) >= tagRank(term.StackRank) {
			covered = true
			break
		}
	}
	if !covered || r.deps.Actuator == nil || term.ID == 0 {
		return term
	}
	r.event("act", "desktop.terminal", "", fmt.Sprintf("bring the terminal to the front (another window covers it): window %d", term.ID))
	_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("wmctrl -i -a 0x%x 2>/dev/null || xdotool windowactivate %d", term.ID, term.ID))
	sleepCtx(ctx, 400*time.Millisecond)
	if cur := r.terminalByID(ctx, term.ID); cur != nil {
		return cur
	}
	return term
}

// tagRank orders stacking ranks: 0 means unknown, and an unknown rank counts
// as being in front (the window list without stacking cannot tell).
func tagRank(n int) int {
	if n == 0 {
		return 1 << 30
	}
	return n
}

// ensureTerminalFront brings the visible terminal to the front, if there is
// one, before something is typed in it or read from it.
func (r *Runner) ensureTerminalFront(ctx context.Context) {
	if term := r.visibleTerminal(ctx); term != nil {
		r.raiseTerminal(ctx, term)
	}
}

// terminalChangeDir changes the folder the terminal's shell is in, the way a
// person does: cd typed at the prompt, checked with pwd and seen on the
// prompt line.
func (r *Runner) terminalChangeDir(ctx context.Context, path string) error {
	st, err := os.Stat(path)
	if err != nil || !st.IsDir() {
		return r.fail(ctx, fmt.Sprintf("the folder %s is not there: the terminal cannot go into it", path))
	}
	r.ensureTerminalFront(ctx)
	q := shellQuote(path)
	// pwd must print exactly the folder asked for: the shell is in it.
	cmd := fmt.Sprintf("cd %s && pwd | grep -Fxq %s", q, q)
	what := fmt.Sprintf("going to %s in the terminal", path)
	r.event("act", "desktop.terminal", "desktop.terminal", fmt.Sprintf("%s: %s", what, cmd))
	r.subtask(3, fmt.Sprintf("%s: cd %s (typed in the terminal)", what, path), true, nil)
	done := func() bool { return r.terminalShowsFolder(ctx, path) }
	ran, err := r.runVisible(ctx, cmd, what, done)
	if !ran {
		return r.fail(ctx, fmt.Sprintf("no terminal window could be opened to go to %s", path))
	}
	if err != nil {
		return r.fail(ctx, err.Error())
	}
	r.s.Memory().SetFact("terminal.cwd", "folder", path, 0.95, "action", 30*time.Minute)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("the terminal is in %s (cd %s ran there, pwd confirmed it, and the prompt shows it)", path, path))
}

// terminalShowsFolder reports whether the terminal on screen shows the folder
// it went to: the window's title or the prompt line (the last line) names it.
func (r *Runner) terminalShowsFolder(ctx context.Context, path string) bool {
	obs := r.observe(ctx, false)
	if obs == nil {
		return true // nothing to read: the pwd check already proved it
	}
	base := filepath.Base(path)
	home := homeDir()
	for _, w := range x11WindowsOf(obs) {
		if !w.app() {
			continue
		}
		t := strings.ToLower(w.Title)
		if base != "" && base != "/" && strings.Contains(t, strings.ToLower(base)) {
			return true
		}
		if path != "" && strings.Contains(t, strings.ToLower(path)) {
			return true
		}
	}
	term := r.visibleTerminalIn(obs)
	if term == nil {
		return true
	}
	// The prompt is the last line the terminal shows.
	lines := terminalLastLines(obs, term.rect(), 1)
	if len(lines) == 0 {
		return true // the prompt cannot be read: the pwd check is the proof
	}
	last := strings.ToLower(lines[0])
	if base != "" && base != "/" && strings.Contains(last, strings.ToLower(base)) {
		return true
	}
	if home != "" && path == filepath.Clean(home) && strings.Contains(last, "~") {
		return true
	}
	// The prompt names a folder: it must be the one asked for.
	return strings.Contains(last, strings.ToLower(path))
}

// terminalTypeText types text at the terminal's prompt the way a person does
// — the terminal focused, the cursor in it, the text typed — and runs it when
// it is a shell command ("ls", "pwd", "cat notes.txt"). The terminal showing
// the text is the confirmation.
func (r *Runner) terminalTypeText(ctx context.Context, text string) error {
	term := r.visibleTerminal(ctx)
	if term == nil {
		if !r.openTerminal(ctx) {
			return r.fail(ctx, "no terminal window could be opened to type into")
		}
		term = r.visibleTerminal(ctx)
		if term == nil {
			return r.fail(ctx, "the terminal window did not appear to type into")
		}
	}
	term = r.raiseTerminal(ctx, term)
	tr := term.rect()
	before := r.observe(ctx, false)
	tx, ty := tr.X0+tr.W()/2, tr.Y1-max(24, tr.H()/10)
	r.event("act", "desktop.terminal", "desktop.terminal", fmt.Sprintf("type %q in the terminal at (%d,%d)", text, tx, ty))
	r.subtask(3, fmt.Sprintf("type %q in the terminal", text), true, nil)
	if err := r.deps.Actuator.Click(ctx, tx, ty); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not focus the terminal: %v", err))
	}
	sleepCtx(ctx, 150*time.Millisecond)
	if err := r.deps.Actuator.TypeText(ctx, text); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not type %q into the terminal: %v", text, err))
	}
	run := r.terminalLooksLikeCommand(text)
	if run {
		sleepCtx(ctx, 100*time.Millisecond)
		if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
			return r.fail(ctx, fmt.Sprintf("could not run %q in the terminal: %v", text, err))
		}
	}
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 200*time.Millisecond)
		cur := r.observe(ctx, false)
		if cur != nil && before != nil && regionDiffRatio(cur, before, tr) > 0.0005 {
			if run {
				return r.finish(executionengine.StatusCompleted, fmt.Sprintf("typed %q in the terminal and ran it: the terminal shows the result", text))
			}
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("typed %q in the terminal: it shows on the command line", text))
		}
	}
	return r.fail(ctx, fmt.Sprintf("typing %q did not show in the terminal", text))
}

// terminalLooksLikeCommand reports whether text typed in a terminal is a
// shell command to run (its first word is a program on this computer) and not
// just text.
func (r *Runner) terminalLooksLikeCommand(text string) bool {
	f := strings.Fields(strings.TrimSpace(text))
	if len(f) == 0 {
		return false
	}
	word := strings.Trim(f[0], "\"'")
	switch word {
	case "cd", "ls", "pwd", "mkdir", "rmdir", "rm", "cp", "mv", "cat", "echo", "touch", "clear", "exit", "python3", "python", "bash", "sh":
		return true
	}
	return word != "" && commandWorksCached(word)
}

// terminalList lists what a folder holds in the terminal (ls at its prompt):
// the folders only ("list all directories") or everything in it.
func (r *Runner) terminalList(ctx context.Context, path string, dirsOnly bool) error {
	dir := path
	if dir == "" {
		if f, ok := r.s.Memory().GetFact("terminal.cwd"); ok {
			if p, ok := f.Value.(string); ok {
				dir = p
			}
		}
	}
	if dir != "" {
		st, err := os.Stat(dir)
		if err != nil || !st.IsDir() {
			return r.fail(ctx, fmt.Sprintf("the folder %s is not there: the terminal cannot list it", dir))
		}
	}
	r.ensureTerminalFront(ctx)
	listCmd := "ls"
	if dirsOnly {
		listCmd = "ls -d */ 2>/dev/null || echo '(no directories)'"
	}
	outFile := filepath.Join(os.TempDir(), fmt.Sprintf(".thunderhead-list-%d-%d", os.Getpid(), time.Now().UnixNano()))
	defer os.Remove(outFile)
	cmd := listCmd
	if dir != "" {
		cmd = fmt.Sprintf("cd %s && { %s; }", shellQuote(dir), listCmd)
	} else {
		cmd = fmt.Sprintf("{ %s; }", listCmd)
	}
	// tee shows the listing in the terminal and keeps a copy to read it.
	cmd = fmt.Sprintf("%s 2>&1 | tee %s", cmd, shellQuote(outFile))
	what := "listing"
	if dir != "" {
		what = "listing " + dir
	}
	if dirsOnly {
		what += " (the folders in it)"
	}
	r.event("act", "desktop.terminal", "desktop.terminal", fmt.Sprintf("%s in the terminal: %s", what, cmd))
	r.subtask(3, fmt.Sprintf("%s: %s (typed in the terminal)", what, cmd), true, nil)
	count := func() int { return len(readListFile(outFile)) }
	before := count()
	done := func() bool { return count() > 0 || dir != "" && len(expectedNames(dir, dirsOnly)) == 0 }
	ran, err := r.runVisible(ctx, cmd, what, done)
	if !ran {
		return r.fail(ctx, fmt.Sprintf("no terminal window could be opened to list %s", dirLabel(dir)))
	}
	if err != nil {
		return r.fail(ctx, err.Error())
	}
	_ = before
	names := readListFile(outFile)
	if dir != "" {
		r.s.Memory().SetFact("terminal.cwd", "folder", dir, 0.95, "action", 30*time.Minute)
	}
	// The listing is what the terminal printed (tee kept a copy of it).
	msg := fmt.Sprintf("%s listed in the terminal", dirLabel(dir))
	if len(names) > 0 {
		msg += ": " + strings.Join(names, ", ")
	} else if dirsOnly {
		msg += ": no directories in it"
	} else {
		msg += ": it is empty"
	}
	return r.finish(executionengine.StatusCompleted, msg)
}

func dirLabel(dir string) string {
	if dir == "" {
		return "the folder the terminal is in"
	}
	return dir
}

// readListFile reads the listing the shell wrote (one name per field).
func readListFile(path string) []string {
	raw, err := os.ReadFile(path)
	if err != nil {
		return nil
	}
	var out []string
	for _, line := range strings.Split(string(raw), "\n") {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "total ") {
			continue
		}
		for _, f := range strings.Fields(line) {
			f = strings.TrimSuffix(strings.TrimSpace(f), "/")
			if f != "" && f != "(no" && f != "directories)" {
				out = append(out, f)
			}
		}
	}
	return uniqStrings(out)
}

// expectedNames are the names a listing of dir should show (its
// subdirectories when dirsOnly, else its entries).
func expectedNames(dir string, dirsOnly bool) []string {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil
	}
	var out []string
	for _, e := range entries {
		if strings.HasPrefix(e.Name(), ".") {
			continue
		}
		if dirsOnly && !e.IsDir() {
			continue
		}
		out = append(out, e.Name())
	}
	return out
}

// terminalCreateFolder makes a folder in the terminal: mkdir at its prompt,
// its exit status and the folder on disk the proof it worked.
func (r *Runner) terminalCreateFolder(ctx context.Context, path, name string) error {
	dir := path
	if dir == "" {
		if f, ok := r.s.Memory().GetFact("terminal.cwd"); ok {
			if p, ok := f.Value.(string); ok {
				dir = p
			}
		}
	}
	target := name
	if dir != "" {
		target = filepath.Join(dir, name)
		if !filepath.IsAbs(target) {
			target = filepath.Join(expandPath(dir), name)
		}
		if st, err := os.Stat(target); err == nil && st.IsDir() {
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("the folder %s already exists in %s", name, dir))
		}
	}
	r.ensureTerminalFront(ctx)
	q := shellQuote(target)
	cmd := fmt.Sprintf("mkdir -p -- %s && ls -d -- %s", q, q)
	what := fmt.Sprintf("making the folder %s in the terminal", target)
	r.event("act", "desktop.terminal", "desktop.terminal", fmt.Sprintf("%s: %s", what, cmd))
	r.subtask(3, fmt.Sprintf("%s: %s (typed in the terminal)", what, cmd), true, nil)
	done := func() bool {
		if dir == "" {
			return true // the shell's own folder: the exit status is the proof
		}
		st, err := os.Stat(target)
		return err == nil && st.IsDir()
	}
	ran, err := r.runVisible(ctx, cmd, what, done)
	if !ran {
		return r.fail(ctx, fmt.Sprintf("no terminal window could be opened to make %s", target))
	}
	if err != nil {
		return r.fail(ctx, err.Error())
	}
	r.s.Memory().SetFact("last.created", "folder", name, 0.95, "action", 0)
	if dir != "" {
		r.s.Memory().SetFact("last.folder", "folder", dir, 0.95, "action", 30*time.Minute)
	}
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("made the folder %s in %s (mkdir at the terminal, and it is there)", name, dirLabel(dir)))
}

// ---- The file manager's side -----------------------------------------------

// ensureFileManagerAt puts the file manager on a folder — opening it there
// when it is not open, typing the path into its location bar (Ctrl+L) when
// it shows another folder — and verifies from the window's title and its
// location bar that it really shows the folder. It returns the window and
// what was read off the screen, or an error when the folder is not shown.
func (r *Runner) ensureFileManagerAt(ctx context.Context, path string) (*x11Window, string, error) {
	st, err := os.Stat(path)
	if err != nil || !st.IsDir() {
		return nil, "", fmt.Errorf("the folder %s is not there", path)
	}
	fm := r.fileManagerWindow(ctx)
	if fm == nil {
		cmd := r.fileManagerLaunch(path)
		if cmd == "" {
			return nil, "", fmt.Errorf("no file manager command is known to open %s", path)
		}
		r.event("act", "desktop.file-manager", "", "open the file manager at the folder: "+cmd)
		if err := r.deps.Actuator.Run(ctx, cmd); err != nil {
			return nil, "", fmt.Errorf("could not start the file manager: %v", err)
		}
		deadline := time.Now().Add(10 * time.Second)
		for time.Now().Before(deadline) && fm == nil {
			sleepCtx(ctx, 300*time.Millisecond)
			fm = r.fileManagerWindow(ctx)
		}
		if fm == nil {
			return nil, "", fmt.Errorf("the file manager window did not appear")
		}
	} else if ok, _ := r.fileManagerShows(ctx, *fm, path); !ok {
		// It is open at another folder: the path is typed into its location
		// bar (Ctrl+L), as a person does.
		r.focusWindow(ctx, *fm)
		r.event("act", "desktop.file-manager", "", fmt.Sprintf("go to the folder in the file manager: Ctrl+L, type %s, Enter", path))
		r.subtask(3, fmt.Sprintf("go to %s in the file manager: Ctrl+L, type it, Enter", path), true, nil)
		_ = r.deps.Actuator.TapKey(ctx, "l", []string{"ctrl"})
		sleepCtx(ctx, 350*time.Millisecond)
		if err := r.deps.Actuator.TypeText(ctx, path); err != nil {
			return nil, "", fmt.Errorf("could not type the folder into the location bar: %v", err)
		}
		sleepCtx(ctx, 150*time.Millisecond)
		_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
		sleepCtx(ctx, 600*time.Millisecond)
	}
	// What the file manager shows now: its title and its location bar are
	// read (and polled a moment: a folder with many files takes a moment).
	deadline := time.Now().Add(4 * time.Second)
	var evidence string
	for {
		cur := r.fileManagerWindow(ctx)
		if cur != nil {
			fm = cur
			ok, ev := r.fileManagerShows(ctx, *fm, path)
			evidence = ev
			if ok {
				return fm, ev, nil
			}
		}
		if time.Now().After(deadline) || ctx.Err() != nil {
			break
		}
		sleepCtx(ctx, 250*time.Millisecond)
	}
	if evidence == "" {
		evidence = "no file manager window"
	}
	return nil, evidence, fmt.Errorf("the file manager did not go to %s: it shows %s", path, evidence)
}

// fileManagerShows reads the file manager window and reports whether it
// shows the folder: its title names it, or its location bar reads it.
// The evidence is what was read (title and location bar text).
func (r *Runner) fileManagerShows(ctx context.Context, fm x11Window, path string) (bool, string) {
	base := filepath.Base(path)
	title := fm.Title
	lowTitle := strings.ToLower(title)
	evidence := fmt.Sprintf("title %q", title)
	// The window's title names the folder in most file managers: that is
	// the window manager's own word for it (no pixels to read).
	if base != "" && base != "/" && strings.Contains(lowTitle, strings.ToLower(base)) {
		return true, evidence
	}
	if strings.Contains(lowTitle, strings.ToLower(path)) {
		return true, evidence
	}
	obs := r.observe(ctx, false)
	if obs == nil {
		return false, evidence
	}
	// Else the location bar (the path bar at the top of the window) is read.
	loc := fmTopText(obs, fm)
	lowLoc := strings.ToLower(loc)
	if loc != "" {
		evidence += fmt.Sprintf(", location bar %q", loc)
	}
	if base != "" && base != "/" && strings.Contains(lowLoc, strings.ToLower(base)) {
		return true, evidence
	}
	if strings.Contains(lowLoc, strings.ToLower(path)) {
		return true, evidence
	}
	if path == "/" && (strings.Contains(lowTitle, "file system") || strings.Contains(lowLoc, "/")) {
		return true, evidence
	}
	if home := homeDir(); home != "" && filepath.Clean(path) == filepath.Clean(home) && strings.Contains(lowLoc, "~") {
		return true, evidence
	}
	return false, evidence
}

// fmTopText reads the text of the top of a file manager window: its title
// bar, its menu and its path/location bar.
func fmTopText(obs *Observation, w x11Window) string {
	wr := w.rect().Clamp(obs.W, obs.H)
	if wr.W() < 80 || wr.H() < 40 {
		return ""
	}
	top := Rect{wr.X0, wr.Y0, wr.X1, min(wr.Y1, wr.Y0+130)}
	px := &Pixels{obs: obs, prober: "pixel.fm-location"}
	bg := regionColor(px, top)
	var parts []string
	for _, b := range textBands(px, top, bg) {
		if rd := readLine(px, b, nil); strings.TrimSpace(rd.Text) != "" {
			parts = append(parts, strings.TrimSpace(rd.Text))
		}
	}
	return strings.Join(parts, " ")
}

// pathFromText finds an absolute path written in text read off the screen
// ("(b m /etc/ cl" → /etc): the first path-like word that is a folder here.
func pathFromText(text string) string {
	for _, f := range strings.Fields(text) {
		f = strings.Trim(f, "\"'.,;:!?()[]{}")
		if !strings.HasPrefix(f, "/") && !strings.HasPrefix(f, "~/") {
			continue
		}
		f = strings.TrimRight(f, "/")
		if f == "" {
			f = "/"
		}
		p := expandPath(f)
		if st, err := os.Stat(p); err == nil && st.IsDir() {
			return filepath.Clean(p)
		}
	}
	return ""
}

// folderNamedInTitle maps a file manager window's title ("etc - Thunar") to
// the folder it is named after: the home folder, or a folder of the concept
// space whose path ends in that name.
func (r *Runner) folderNamedInTitle(title string) string {
	seg := strings.TrimSpace(strings.ToLower(title))
	if i := strings.Index(seg, " - "); i >= 0 {
		seg = strings.TrimSpace(seg[:i])
	}
	if seg == "" {
		return ""
	}
	if home := homeDir(); home != "" && strings.EqualFold(seg, filepath.Base(home)) {
		return home
	}
	for _, c := range r.s.graph.Concepts() {
		if c.Attributes == nil {
			continue
		}
		p, _ := c.Attributes["path"].(string)
		if p == "" {
			continue
		}
		abs := filepath.Clean(expandPath(p))
		if abs == "/" {
			continue
		}
		if strings.EqualFold(seg, filepath.Base(abs)) {
			return abs
		}
	}
	return ""
}

// fileManagerGoTo walks the file manager to a folder and verifies it shows
// it. Nothing is made in a folder that has not been seen there.
func (r *Runner) fileManagerGoTo(ctx context.Context, path string) error {
	fm, ev, err := r.ensureFileManagerAt(ctx, path)
	if err != nil {
		return r.fail(ctx, err.Error())
	}
	r.rememberFolder(path)
	names := dirNames(path)
	msg := fmt.Sprintf("%s is open in the file manager (%s)", path, fm.Title)
	if ev != "" && strings.Contains(ev, "location bar") {
		msg += " and its location bar reads it"
	}
	if len(names) > 0 {
		msg += fmt.Sprintf("; %d entries there", len(names))
	}
	return r.finish(executionengine.StatusCompleted, msg)
}

func (r *Runner) rememberFolder(path string) {
	r.s.Memory().SetFact("fm.folder", "folder", path, 0.95, "action", 30*time.Minute)
	r.s.Memory().SetFact("last.folder", "folder", path, 0.95, "action", 30*time.Minute)
}

// fileManagerList shows a folder in the file manager and reports what is in
// it (its folders only when dirsOnly), read from the folder on disk.
func (r *Runner) fileManagerList(ctx context.Context, path string, dirsOnly bool) error {
	if path == "" {
		if f, ok := r.s.Memory().GetFact("fm.folder"); ok {
			if p, ok := f.Value.(string); ok {
				path = p
			}
		}
	}
	if path == "" {
		path = homeDir()
	}
	fm, _, err := r.ensureFileManagerAt(ctx, path)
	if err != nil {
		return r.fail(ctx, err.Error())
	}
	r.rememberFolder(path)
	names := expectedNames(path, dirsOnly)
	msg := fmt.Sprintf("%s is open in the file manager (%s); ", path, fm.Title)
	if dirsOnly {
		msg += "folders there"
	} else {
		msg += "files there"
	}
	if len(names) == 0 {
		msg += ": none"
	} else {
		msg += ": " + strings.Join(names, ", ")
	}
	return r.finish(executionengine.StatusCompleted, msg)
}

// fmCurrentFolder works out the folder the open file manager shows: what an
// earlier step of the task went to, else the path in its location bar read
// from pixels, else the folder its title names. "" when it cannot be told.
func (r *Runner) fmCurrentFolder(ctx context.Context, fm *x11Window) string {
	if f, ok := r.s.Memory().GetFact("fm.folder"); ok {
		if p, ok := f.Value.(string); ok && p != "" {
			if st, err := os.Stat(p); err == nil && st.IsDir() {
				return p
			}
		}
	}
	if fm == nil {
		return ""
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return ""
	}
	if p := pathFromText(fmTopText(obs, *fm)); p != "" {
		return p
	}
	if p := r.folderNamedInTitle(fm.Title); p != "" {
		return p
	}
	return ""
}

// fileManagerCreateFolder makes a folder the way a person does in the file
// manager: the folder shown is verified first (by an earlier navigation, the
// location bar or the title), Ctrl+Shift+N opens the name field, the name is
// typed and Enter is pressed, and the folder is checked to exist in the
// folder shown. When the file manager shows no folder that can be verified
// nothing is created anywhere else: the task fails and says why.
func (r *Runner) fileManagerCreateFolder(ctx context.Context, path, name string) error {
	fm := r.fileManagerWindow(ctx)
	if fm == nil {
		// No file manager on screen to make it in: mkdir on the host, in the
		// folder named (or the home folder), verified on disk.
		dir := path
		if dir == "" {
			dir = homeDir()
		}
		return r.mkdirOnHost(ctx, dir, name)
	}
	dir := path
	if dir == "" {
		dir = r.fmCurrentFolder(ctx, fm)
	}
	if dir == "" {
		return r.fail(ctx, fmt.Sprintf("the file manager is open but the folder it shows cannot be read (title %q): %s was not created anywhere else", fm.Title, name))
	}
	// The folder has to be the one shown before anything is made in it.
	if path != "" {
		if cur, ev, err := r.ensureFileManagerAt(ctx, path); err != nil {
			return r.fail(ctx, err.Error())
		} else {
			fm = cur
			_ = ev
		}
	} else if ok, ev := r.fileManagerShows(ctx, *fm, dir); !ok {
		return r.fail(ctx, fmt.Sprintf("the file manager is not showing %s (%s): %s was not created elsewhere", dir, ev, name))
	}
	r.rememberFolder(dir)
	target := filepath.Join(dir, name)
	if st, err := os.Stat(target); err == nil && st.IsDir() {
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("the folder %s already exists in %s", name, dir))
	}
	// A person: click into the window, Ctrl+Shift+N, type the name, Enter.
	r.focusWindow(ctx, *fm)
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("make the folder %s in the file manager (shown: %s): Ctrl+Shift+N, type the name, Enter", name, dir))
	r.subtask(3, fmt.Sprintf("make the folder %s in the file manager (in %s)", name, dir), true, nil)
	_ = r.deps.Actuator.TapKey(ctx, "n", []string{"ctrl", "shift"})
	sleepCtx(ctx, 500*time.Millisecond)
	if err := r.deps.Actuator.TypeText(ctx, name); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not type the folder name %s: %v", name, err))
	}
	sleepCtx(ctx, 150*time.Millisecond)
	_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
	// It is there when it is on disk; a moment is given for the entry to
	// land, with one more Enter if a name field is still waiting.
	deadline := time.Now().Add(6 * time.Second)
	retried := false
	exists := false
	for time.Now().Before(deadline) && ctx.Err() == nil {
		if st, err := os.Stat(target); err == nil && st.IsDir() {
			exists = true
			break
		}
		if !retried && time.Since(deadline.Add(-6*time.Second)) > 2*time.Second {
			retried = true
			_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
		}
		sleepCtx(ctx, 250*time.Millisecond)
	}
	if !exists {
		return r.fail(ctx, fmt.Sprintf("the folder %s did not appear in %s: the file manager did not make it", name, dir))
	}
	r.s.Memory().SetFact("last.created", "folder", name, 0.95, "action", 0)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("made the folder %s in %s: it is there on disk and in the folder the file manager shows (%s)", name, dir, fm.Title))
}

// mkdirOnHost makes a folder on disk when no file manager is on screen to
// make it in: the command runs through the actuator and the folder is
// checked to exist afterwards.
func (r *Runner) mkdirOnHost(ctx context.Context, dir, name string) error {
	target := filepath.Join(dir, name)
	if st, err := os.Stat(target); err == nil && st.IsDir() {
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("the folder %s already exists in %s", name, dir))
	}
	cmd := fmt.Sprintf("mkdir -p -- %s", shellQuote(target))
	r.event("act", "folder", "", fmt.Sprintf("make the folder %s (no file manager on screen): %s", name, cmd))
	if err := r.deps.Actuator.RunSync(ctx, cmd); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not make the folder %s in %s: %v", name, dir, err))
	}
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		if st, err := os.Stat(target); err == nil && st.IsDir() {
			r.s.Memory().SetFact("last.created", "folder", name, 0.95, "action", 0)
			r.s.Memory().SetFact("last.folder", "folder", dir, 0.95, "action", 30*time.Minute)
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("made the folder %s in %s (mkdir succeeded and the folder is there)", name, dir))
		}
		sleepCtx(ctx, 100*time.Millisecond)
	}
	return r.fail(ctx, fmt.Sprintf("the folder %s was not found in %s after mkdir", name, dir))
}

// isInterpreter reports whether a concept is something run at an interactive
// prompt (an interpreter: Python here).
func (r *Runner) isInterpreter(id string) bool {
	if id == "" {
		return false
	}
	if r.s.graph.IsA(id, "code.interpreter") {
		return true
	}
	for _, e := range r.s.graph.Out(id, RelIs) {
		if e.To == "code.interpreter" {
			return true
		}
	}
	return false
}

// ---- A REPL (Python): a terminal running the interpreter --------------------

// interpreterStep opens a language interpreter's interactive prompt ("open
// python repl", "open a python shell", "start python"): a terminal running
// python3, its ">>>" prompt read off the screen is the proof it is up.
func (r *Runner) interpreterStep(ctx context.Context, res *Resolution) (bool, error) {
	if res == nil || res.ActionID != "act.open" || r.deps.Actuator == nil {
		return false, nil
	}
	prog := res.ActOn
	if prog == "" {
		prog = res.ConceptID
	}
	if !r.isInterpreter(prog) {
		return false, nil
	}
	cmds := r.commandsFor(&Resolution{ConceptID: prog, ActOn: prog, ActionID: "act.open"}, Plan{Command: true})
	cmd := ""
	for _, c := range cmds {
		if c == "" || strings.Contains(c, "{") {
			continue
		}
		cmd = c
		break
	}
	if cmd == "" {
		return false, nil // no interpreter command is known: the usual ways say so
	}
	// Already running: the >>> prompt is the terminal's last line.
	if obs := r.observe(ctx, false); obs != nil {
		if term := r.visibleTerminalIn(obs); term != nil && strings.Contains(replPromptLine(obs, term), ">>>") {
			return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("the %s REPL is already open in the terminal: the >>> prompt is on screen", shortName(prog)))
		}
	}
	term := r.visibleTerminal(ctx)
	if term == nil {
		if !r.openTerminal(ctx) {
			return true, r.fail(ctx, fmt.Sprintf("no terminal window could be opened to run %s", cmd))
		}
		term = r.visibleTerminal(ctx)
		if term == nil {
			return true, r.fail(ctx, fmt.Sprintf("the terminal window did not appear to run %s", cmd))
		}
	}
	if term2 := r.raiseTerminal(ctx, term); term2 != nil {
		term = term2
	}
	if wide := r.widenTerminal(ctx); wide != nil {
		term = wide
	}
	tr := term.rect()
	tx, ty := tr.X0+tr.W()/2, tr.Y1-max(24, tr.H()/10)
	r.event("act", "desktop.terminal", "desktop.terminal", fmt.Sprintf("start the %s REPL in the terminal: %s", shortName(prog), cmd))
	r.subtask(3, fmt.Sprintf("start the REPL in the terminal: %s", cmd), true, nil)
	r.lastActionAt = time.Now()
	_ = r.deps.Actuator.Click(ctx, tx, ty)
	sleepCtx(ctx, 200*time.Millisecond)
	if err := r.deps.Actuator.TypeText(ctx, cmd); err != nil {
		return true, r.fail(ctx, fmt.Sprintf("could not type %s into the terminal: %v", cmd, err))
	}
	if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
		return true, r.fail(ctx, fmt.Sprintf("could not start %s in the terminal: %v", cmd, err))
	}
	// The ">>>" prompt is read off the terminal's last line; every few polls
	// the line above is read too, for a shell error.
	deadline := time.Now().Add(10 * time.Second)
	said := ""
	for i := 0; time.Now().Before(deadline) && ctx.Err() == nil; i++ {
		sleepCtx(ctx, 300*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			continue
		}
		if cur := r.visibleTerminalIn(obs); cur != nil {
			term = cur
		}
		if line := replPromptLine(obs, term); line != "" {
			said = line
			if strings.Contains(line, ">>>") {
				r.s.Memory().SetFact("last.opened", prog, "Python", 0.95, "action", 0)
				return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("the %s REPL is running in the terminal: the >>> prompt is on screen", shortName(prog)))
			}
		}
		if i%4 == 3 {
			above := replErrorAbove(obs, term)
			low := strings.ToLower(above)
			if strings.Contains(low, "command not found") || strings.Contains(low, "no such file or directory") {
				return true, r.fail(ctx, fmt.Sprintf("%s could not be started: the terminal shows %q", cmd, strings.TrimSpace(above)))
			}
		}
	}
	if said == "" {
		if text, _, _ := r.terminalTail(ctx, 2); text != "" {
			said = text
		}
	}
	_ = term
	return true, r.fail(ctx, fmt.Sprintf("the %s REPL did not start: the terminal shows %q", shortName(prog), strings.TrimSpace(said)))
}
