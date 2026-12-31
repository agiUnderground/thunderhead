package conceptspace

import (
	"context"
	"fmt"
	"os/exec"
	"sort"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Programs that run inside a terminal (a TUI: vim, neovim, nano, htop) --
//
// A terminal-hosted program is not a window of its own: "open neovim" opens a
// terminal (or reuses an idle one) and runs `nvim` inside it — the window the
// window manager lists stays the terminal's ("Terminal - host: /dir", class
// Xfce4-terminal). Waiting for a window named after the program never
// succeeds, and treating a terminal (or any window whose title happens to
// carry a word) as "already on screen" claimed success with nothing opened.
// What confirms such a program is its own screen, read off the terminal:
// vim's "VIM - Vi IMproved" and its `~` frame, neovim's "NVIM v0.11.6" /
// "Nvim is open source", nano's "GNU nano", htop's header and function-key
// bar — or the terminal's title when the program set it (e.g. "~ - NVIM").

// terminalHostedProgram reports whether a concept is a program that runs
// inside a terminal window rather than opening a window of its own. The
// concept space marks it (the seed sets the "terminal" attribute).
func terminalHostedProgram(g *Graph, id string) bool {
	if g == nil || id == "" {
		return false
	}
	for _, cid := range append([]string{id}, g.Lineage(id)...) {
		if c, ok := g.Get(cid); ok {
			if b, _ := c.Attributes["terminal"].(bool); b {
				return true
			}
		}
	}
	return false
}

// terminalProgramStep handles opening and quitting a terminal-hosted program:
// the command is typed in a terminal window (an idle one reused) and the
// program is confirmed by its screen inside that terminal.
func (r *Runner) terminalProgramStep(ctx context.Context, res *Resolution) (bool, error) {
	if res == nil || r.deps.Actuator == nil {
		return false, nil
	}
	prog := res.ActOn
	if prog == "" {
		prog = res.ConceptID
	}
	if !terminalHostedProgram(r.s.graph, prog) {
		return false, nil
	}
	switch res.ActionID {
	case "act.open":
		return r.openTerminalProgram(ctx, res, prog)
	case "act.close":
		return r.quitTerminalProgram(ctx, res, prog)
	}
	return false, nil
}

// openTerminalProgram opens a terminal-hosted program: an already-running one
// is reported (with its screen as the evidence), a program that is not
// installed is left to the usual path (it installs first, then this runs
// again), and otherwise its command is typed at an idle terminal's prompt and
// the program's screen is awaited.
func (r *Runner) openTerminalProgram(ctx context.Context, res *Resolution, prog string) (bool, error) {
	// Already running: the terminal's screen (or its title) shows the program.
	if obs := r.observe(ctx, false); obs != nil {
		if term, ev, ok := r.terminalProgramOnScreen(obs, prog); ok && !r.terminalAtPrompt(obs, term) {
			r.event("judge", prog, "desktop.output", fmt.Sprintf("%s is open in the terminal already: %s", res.ConceptName, ev))
			r.s.Memory().SetFact("last.opened", prog, res.ConceptName, 0.95, "action", 0)
			return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the %s editor is open in the terminal already — %s", r.deps.Request, res.ConceptName, ev))
		}
	}
	// Not installed: the engine's own path installs it first (and runs this
	// step again with the binary now on the computer).
	if !r.anyCommandInstalled(prog) {
		return false, nil
	}
	cmd := ""
	for _, c := range r.commandsFor(&Resolution{ConceptID: prog, ActOn: prog, ActionID: "act.open", ConceptName: res.ConceptName}, Plan{Command: true}) {
		if c == "" || strings.Contains(c, "{") {
			continue
		}
		if bin := commandBinary(c); bin != "" && commandWorksCached(bin) {
			cmd = c
			break
		}
		if cmd == "" {
			cmd = c
		}
	}
	if cmd == "" {
		return false, nil
	}
	if p, _ := res.Params["path"].(string); p != "" {
		cmd = strings.TrimSpace(cmd + " " + shellQuote(expandPath(p)))
	}
	// An idle terminal is reused (the one a person already has open); a
	// terminal running a program is not a shell, so a fresh one is opened.
	term := r.shellTerminal(ctx)
	if term == nil {
		for _, w := range r.terminalWindows(ctx) {
			ww := w
			r.raiseTerminal(ctx, &ww)
			if t := r.shellTerminal(ctx); t != nil {
				term = t
				break
			}
		}
	}
	if term == nil {
		if !r.openTerminal(ctx) {
			return true, r.fail(ctx, fmt.Sprintf("no terminal window could be opened to run %s", cmd))
		}
		term = r.shellTerminal(ctx)
		if term == nil {
			term = r.visibleTerminal(ctx)
		}
		if term == nil {
			return true, r.fail(ctx, fmt.Sprintf("the terminal window did not appear to run %s", cmd))
		}
	}
	if cur := r.raiseTerminal(ctx, term); cur != nil {
		term = cur
	}
	if wide := r.widenTerminal(ctx); wide != nil && wide.ID == term.ID {
		term = wide
	}
	tr := term.rect()
	tx, ty := tr.X0+tr.W()/2, tr.Y1-max(24, tr.H()/10)
	r.event("act", "desktop.terminal", "desktop.terminal", fmt.Sprintf("start %s in the terminal: %s", res.ConceptName, cmd))
	r.subtask(3, fmt.Sprintf("type %s in the terminal to open %s", cmd, res.ConceptName), true, nil)
	r.lastActionAt = time.Now()
	_ = r.deps.Actuator.Click(ctx, tx, ty)
	sleepCtx(ctx, 200*time.Millisecond)
	if !r.terminalFocused(ctx, tr) {
		if pt, ok := r.safeFocusPoint(tr); ok {
			_ = r.deps.Actuator.Click(ctx, pt.X, pt.Y)
			sleepCtx(ctx, 200*time.Millisecond)
		}
	}
	if !r.terminalFocused(ctx, tr) {
		return true, r.fail(ctx, fmt.Sprintf("the terminal did not take the keyboard focus: %s was not typed", cmd))
	}
	if err := r.deps.Actuator.TypeText(ctx, cmd); err != nil {
		return true, r.fail(ctx, fmt.Sprintf("could not type %s into the terminal: %v", cmd, err))
	}
	if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
		return true, r.fail(ctx, fmt.Sprintf("could not start %s in the terminal: %v", cmd, err))
	}
	// The program's own screen is the proof: read it from the terminal.
	deadline := time.Now().Add(15 * time.Second)
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 400*time.Millisecond)
		obs := r.observe(ctx, false)
		if obs == nil {
			continue
		}
		cur := r.terminalByIDIn(obs, term.ID)
		if cur == nil {
			cur = term
		}
		if ev, ok := r.terminalProgramEvidence(obs, cur, prog); ok {
			r.s.Memory().SetFact("last.opened", prog, res.ConceptName, 0.95, "action", 0)
			r.subtask(3, fmt.Sprintf("%s is on screen in the terminal", res.ConceptName), false, nil)
			return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: the %s editor is running in the terminal — %s", r.deps.Request, res.ConceptName, ev))
		}
		if lines := terminalLastLines(obs, cur, 3); len(lines) > 0 {
			last := strings.ToLower(strings.Join(lines, " "))
			if strings.Contains(last, "command not found") || strings.Contains(last, "no such file or directory") || strings.Contains(last, "cannot execute") {
				return true, r.fail(ctx, fmt.Sprintf("%s could not be started: the terminal shows %q", cmd, strings.TrimSpace(strings.Join(lines, " "))))
			}
		}
	}
	said, _, _ := r.terminalTail(ctx, 3)
	return true, r.fail(ctx, fmt.Sprintf("the %s editor did not appear in the terminal within 15s — the terminal shows %q", res.ConceptName, strings.TrimSpace(said)))
}

// quitTerminalProgram quits a terminal-hosted program in its terminal ("quit
// neovim" / "close vim"): the editor's own quit (`:q`, nano's Ctrl+X, htop's
// q) is typed where the program runs and the shell prompt coming back is the
// proof it ended. The terminal window is left open.
func (r *Runner) quitTerminalProgram(ctx context.Context, res *Resolution, prog string) (bool, error) {
	obs := r.observe(ctx, false)
	if obs == nil {
		return false, nil
	}
	term, _, ok := r.terminalProgramOnScreen(obs, prog)
	if !ok || r.terminalAtPrompt(obs, term) {
		r.event("judge", prog, "", fmt.Sprintf("nothing to quit — no %s is running in a terminal", res.ConceptName))
		return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: nothing to quit — no %s is running in a terminal", r.deps.Request, res.ConceptName))
	}
	if cur := r.raiseTerminal(ctx, term); cur != nil {
		term = cur
	}
	tr := term.rect()
	tx, ty := tr.X0+tr.W()/2, tr.Y1-max(24, tr.H()/10)
	r.lastActionAt = time.Now()
	_ = r.deps.Actuator.Click(ctx, tx, ty)
	sleepCtx(ctx, 200*time.Millisecond)
	if !r.terminalFocused(ctx, tr) {
		if pt, ok := r.safeFocusPoint(tr); ok {
			_ = r.deps.Actuator.Click(ctx, pt.X, pt.Y)
			sleepCtx(ctx, 200*time.Millisecond)
		}
	}
	if !r.terminalFocused(ctx, tr) {
		return true, r.fail(ctx, fmt.Sprintf("the terminal did not take the keyboard focus: %s was not quit", res.ConceptName))
	}
	quitKey, quitText := ":q", ""
	switch prog {
	case "app.nano":
		quitKey, quitText = "x", "ctrl" // nano: Ctrl+X exits
	case "app.htop", "app.btop":
		quitKey = "q"
	}
	r.event("act", "desktop.terminal", "desktop.terminal", fmt.Sprintf("quit %s in the terminal: %s", res.ConceptName, map[bool]string{true: "ctrl+" + quitKey, false: quitKey}[quitText != ""]))
	if quitText != "" {
		if err := r.deps.Actuator.TapKey(ctx, quitKey, []string{quitText}); err != nil {
			return true, r.fail(ctx, fmt.Sprintf("could not send %s+%s to quit %s: %v", quitText, quitKey, res.ConceptName, err))
		}
	} else {
		if err := r.deps.Actuator.TypeText(ctx, quitKey); err != nil {
			return true, r.fail(ctx, fmt.Sprintf("could not type %s to quit %s: %v", quitKey, res.ConceptName, err))
		}
		if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
			return true, r.fail(ctx, fmt.Sprintf("could not press Enter to quit %s: %v", res.ConceptName, err))
		}
	}
	deadline := time.Now().Add(6 * time.Second)
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 300*time.Millisecond)
		cur := r.observe(ctx, false)
		if cur == nil {
			continue
		}
		w := r.terminalByIDIn(cur, term.ID)
		if w == nil {
			return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: quit %s — the terminal is back at its shell prompt", r.deps.Request, res.ConceptName))
		}
		if !terminalTildeFrame(cur, w) {
			if at, _ := terminalAtShellPrompt(cur, w); at {
				return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: quit %s — the terminal is back at its shell prompt", r.deps.Request, res.ConceptName))
			}
		}
	}
	said, _, _ := r.terminalTail(ctx, 2)
	return true, r.fail(ctx, fmt.Sprintf("the %s editor did not quit: the terminal still shows %q", res.ConceptName, strings.TrimSpace(said)))
}

// terminalWindowsIn lists the visible terminal windows of an observation.
func (r *Runner) terminalWindowsIn(obs *Observation) []x11Window {
	if obs == nil {
		return nil
	}
	curDesktop, _ := x11Desktops(obs)
	var out []x11Window
	for _, w := range r.x11ProgramWindows(obs, "desktop.terminal") {
		if w.Minimized || w.Width <= 80 || w.Height <= 60 || isDialogWindow(w) {
			continue // a dialog of the terminal is not a terminal window
		}
		if curDesktop >= 0 && w.Desktop >= 0 && w.Desktop != curDesktop {
			continue
		}
		out = append(out, w)
	}
	return out
}

// terminalByIDIn finds the terminal window with an id on an observation.
func (r *Runner) terminalByIDIn(obs *Observation, id uint32) *x11Window {
	if obs == nil || id == 0 {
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

// terminalProgramOnScreen finds a terminal window whose own screen (or title)
// shows the program's UI, with a description of the evidence.
func (r *Runner) terminalProgramOnScreen(obs *Observation, prog string) (*x11Window, string, bool) {
	for _, w := range r.terminalWindowsIn(obs) {
		ww := w
		if ev, ok := r.terminalProgramEvidence(obs, &ww, prog); ok {
			return &ww, ev, true
		}
	}
	return nil, "", false
}

// terminalAtPrompt reports whether a terminal window is sitting at a shell
// prompt (so nothing is running in it).
func (r *Runner) terminalAtPrompt(obs *Observation, term *x11Window) bool {
	at, ok := terminalAtShellPrompt(obs, term)
	return ok && at
}

// terminalProgramEvidence reports what on a terminal window proves the
// terminal-hosted program is running there: the window title it set, its
// screen text (the intro/status line), or the editor's `~` frame on screen
// together with its process running. A shell prompt at the bottom, an echoed
// command line or a "command not found" is never evidence.
func (r *Runner) terminalProgramEvidence(obs *Observation, term *x11Window, prog string) (string, bool) {
	if obs == nil || term == nil {
		return "", false
	}
	// The program's own screen text: vim's "VIM - Vi IMproved", neovim's
	// "NVIM v0.11.6"/"Nvim is open source", nano's "GNU nano". A shell prompt
	// echoing the typed command ("user@host:/tmp$ nvim") or "command not
	// found" is skipped: it is the shell, not the program's UI.
	for _, rd := range terminalScreenReads(obs, term, 8) {
		if terminalLineIsShellNoise(rd) {
			continue
		}
		if tuiProgramMatches(prog, rd) {
			return fmt.Sprintf("the terminal shows %q", strings.TrimSpace(rd)), true
		}
	}
	// An editor opened on a file shows no intro: its screen is the `~` frame
	// down the left edge. With a title naming the program ("~ - NVIM") or the
	// program's process running (pgrep -x), that is the editor on screen. A
	// title alone is not proof (an idle terminal may carry any word).
	if terminalTildeFrame(obs, term) {
		if tuiProgramMatches(prog, term.Title) {
			return fmt.Sprintf("the terminal shows the editor's ~ frame and its title says %q", term.Title), true
		}
		if r.terminalProgramProcessRunning(prog) {
			return "the terminal shows the editor's ~ frame and its process is running", true
		}
	}
	return "", false
}

// terminalProgramProcessRunning reports whether the program's binary is
// running on this computer (pgrep -x: a process name is one word).
var terminalProgramProcessRunning = func(bin string) bool {
	if bin == "" {
		return false
	}
	return exec.Command("pgrep", "-x", strings.TrimPrefix(bin, "/")).Run() == nil
}

func (r *Runner) terminalProgramProcessRunning(prog string) bool {
	for _, cid := range append([]string{prog}, r.s.graph.Lineage(prog)...) {
		for _, e := range r.s.graph.Out(cid, RelDoneBy) {
			cmd := e.MetaString("cmd")
			if cmd == "" || strings.ContainsAny(cmd, "{}") || e.MetaString("action") != "" {
				continue
			}
			bin := strings.ToLower(commandBinary(cmd))
			if bin == "" || strings.ContainsAny(bin, "{} ") {
				continue
			}
			if terminalProgramProcessRunning(bin) {
				return true
			}
		}
	}
	return false
}

// tuiProgramMatches reports whether text read off a terminal's screen (or its
// title) is the TUI program's own screen text: vim's "VIM - Vi IMproved",
// neovim's "NVIM v0.11.6" / "Nvim is open source", nano's "GNU nano", htop's
// header. "vim" is matched as a word only: "nvim" is Neovim, never Vim.
func tuiProgramMatches(prog, text string) bool {
	l := strings.ToLower(strings.TrimSpace(text))
	if l == "" {
		return false
	}
	switch prog {
	case "app.neovim":
		return strings.Contains(l, "nvim") || strings.Contains(l, "neovim")
	case "app.vim":
		return wordInText(l, "vim") || strings.Contains(l, "vi improved")
	case "app.nano":
		return strings.Contains(l, "gnu nano") || wordInText(l, "nano")
	case "app.htop":
		return wordInText(l, "htop") || strings.Contains(l, "f10quit") || strings.Contains(l, "cpu[")
	case "app.btop":
		return wordInText(l, "btop") || strings.Contains(l, "f10quit")
	}
	return false
}

// wordInText reports whether word appears in low as a whole word (letters on
// either side make it part of another word: "vim" inside "nvim" is not vim).
func wordInText(low, word string) bool {
	if low == "" || word == "" {
		return false
	}
	for start := 0; start <= len(low)-len(word); {
		i := strings.Index(low[start:], word)
		if i < 0 {
			return false
		}
		i += start
		beforeOK := i == 0 || !tuiIsLetter(low[i-1])
		after := i + len(word)
		afterOK := after >= len(low) || !tuiIsLetter(low[after])
		if beforeOK && afterOK {
			return true
		}
		start = i + 1
	}
	return false
}

func tuiIsLetter(c byte) bool {
	return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z')
}

// terminalLineIsShellNoise reports whether a line read off the terminal is the
// shell's own doing — its prompt with the command echoed, or a "command not
// found" — and not the program's screen: the echoed command names the
// program ("user@host:/tmp$ nvim") and must never be taken for its UI.
func terminalLineIsShellNoise(line string) bool {
	l := strings.TrimSpace(line)
	if l == "" {
		return false
	}
	low := strings.ToLower(l)
	for _, s := range []string{"command not found", "no such file or directory", "cannot execute", "permission denied"} {
		if strings.Contains(low, s) {
			return true
		}
	}
	// A shell prompt followed by the typed command ("user@host:/tmp$ nvim").
	for i := 0; i < len(l)-1; i++ {
		if l[i] != '$' && l[i] != '#' {
			continue
		}
		head := strings.TrimSpace(l[:i])
		if head == "" {
			continue
		}
		if strings.ContainsAny(head, "@:") || strings.Contains(head, "[") {
			if i+1 < len(l) && l[i+1] == ' ' {
				return true
			}
		}
	}
	return false
}

// terminalScreenReads reads a bounded sample of the text a terminal's screen
// shows. A TUI's text sits in the middle of the screen (its intro and status
// lines), not at the left edge where a shell's output starts, so the text
// bands are taken whole: each band is cut into its runs of ink (words and
// blocks separated by blank space) and the runs are read with the geometric
// letter reader. The bands nearest the middle of the screen are read first;
// at most maxReads lines are read, so a poll stays fast.
func terminalScreenReads(obs *Observation, term *x11Window, maxReads int) []string {
	if obs == nil || term == nil || maxReads <= 0 {
		return nil
	}
	r := term.rect().Clamp(obs.W, obs.H)
	if r.W() < 80 || r.H() < 40 {
		return nil
	}
	px := &Pixels{obs: obs, prober: "desktop.output"}
	bg := lineBackground(px, r)
	if occ := windowOccluders(obs, term); len(occ) > 0 {
		px.hide = occ
		px.hideRGB = bg
	}
	bands := textBands(px, r, bg)
	if len(bands) == 0 {
		return nil
	}
	mid := (r.Y0 + r.Y1) / 2
	order := append([]Rect(nil), bands...)
	sort.SliceStable(order, func(i, j int) bool {
		di, dj := absInt((order[i].Y0+order[i].Y1)/2-mid), absInt((order[j].Y0+order[j].Y1)/2-mid)
		return di < dj
	})
	var out []string
	reads := 0
	for _, b := range order {
		if reads >= maxReads {
			break
		}
		for _, run := range terminalBandRuns(px, b, bg) {
			if reads >= maxReads {
				break
			}
			reads++
			if rd := readLine(px, run, nil); strings.TrimSpace(rd.Text) != "" {
				out = append(out, strings.TrimSpace(rd.Text))
			}
		}
	}
	return out
}

func absInt(n int) int {
	if n < 0 {
		return -n
	}
	return n
}

// terminalBandRuns cuts one text band of a terminal into its runs of ink:
// a run is a block of glyphs ("NVIM v0.11.6", "Vim is open source and freely
// distributable") separated from the next by a wide blank gap. A lone `~` at
// the left edge is a narrow run of its own; the runs are trimmed to the ink
// so the reader is not handed a full-width sparse band.
func terminalBandRuns(px *Pixels, b Rect, bg rgb) []Rect {
	if b.W() < 30 || b.H() < 5 {
		return nil
	}
	b = b.Clamp(px.obs.W, px.obs.H)
	cols := b.W()
	ink := make([]bool, cols)
	for x := 0; x < cols; x++ {
		for y := b.Y0; y < b.Y1; y++ {
			if dist(px.At(b.X0+x, y), bg) > 48 {
				ink[x] = true
				break
			}
		}
	}
	maxGap := max(10, b.H()*2)
	var out []Rect
	start, gap := -1, 0
	for x := 0; x < cols; x++ {
		if ink[x] {
			if start < 0 {
				start = x
			}
			gap = 0
			continue
		}
		if start < 0 {
			continue
		}
		gap++
		if gap > maxGap {
			out = append(out, terminalRunRect(b, start, x-gap))
			start, gap = -1, 0
		}
	}
	if start >= 0 {
		out = append(out, terminalRunRect(b, start, cols-1))
	}
	// Text runs only: a single glyph ("~", a cursor) is too narrow to read
	// as a line; a very wide run is read in its left part.
	kept := out[:0]
	for _, r := range out {
		if r.W() < 30 {
			continue
		}
		if r.W() > 700 {
			r.X1 = r.X0 + 700
		}
		kept = append(kept, r)
	}
	return kept
}

func terminalRunRect(b Rect, a, z int) Rect {
	x0 := max(b.X0, b.X0+a-3)
	x1 := min(b.X1, b.X0+z+4)
	return Rect{X0: x0, Y0: b.Y0, X1: x1, Y1: b.Y1}
}

// terminalTildeFrame reports whether a terminal shows an editor's empty-line
// frame: a column of short "~" marks down its left edge (vim and neovim draw
// one per empty line). It is the editor's UI on screen — a shell prompt does
// not have it — though it does not say which editor; the running process
// says that.
func terminalTildeFrame(obs *Observation, term *x11Window) bool {
	if obs == nil || term == nil {
		return false
	}
	r := term.rect().Clamp(obs.W, obs.H)
	if r.W() < 80 || r.H() < 60 {
		return false
	}
	px := &Pixels{obs: obs, prober: "desktop.output"}
	bg := lineBackground(px, r)
	if occ := windowOccluders(obs, term); len(occ) > 0 {
		px.hide = occ
		px.hideRGB = bg
	}
	// The content area starts where the window's chrome (title bar, menu
	// bar) ends: the first row mostly in the content background.
	top := r.Y0
	for y := r.Y0; y < r.Y0+min(r.H()/5, 140); y++ {
		cnt, n := 0, 0
		for x := r.X0 + 8; x < r.X1-8; x += max(2, (r.W()-16)/40) {
			n++
			if dist(px.At(x, y), bg) <= 48 {
				cnt++
			}
		}
		if n > 0 && cnt*100 >= n*55 {
			top = y
			break
		}
	}
	scanX1 := r.X0 + min(24, max(8, r.W()/40))
	short, runLen := 0, 0
	in := false
	for y := top; y < r.Y1-2; y++ {
		ink := false
		for x := r.X0 + 1; x < scanX1; x++ {
			if dist(px.At(x, y), bg) > 48 {
				ink = true
				break
			}
		}
		if ink {
			if !in {
				in = true
				runLen = 0
			}
			runLen++
			continue
		}
		if in {
			// A "~" is a short mark (a couple of rows); a line of text at the
			// left edge is tall. Only the short marks are counted.
			if runLen >= 1 && runLen <= 6 {
				short++
			}
			in = false
		}
	}
	return short >= 6
}
