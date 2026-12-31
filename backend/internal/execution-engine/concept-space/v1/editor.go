package conceptspace

import (
	"context"
	"fmt"
	"image"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- The text editor: typing, opening a file, saving ------------------------
//
// A text editor holds a document and is driven like a person drives it: the
// text to type is typed at the caret of the editor's window (each line with
// Enter between lines), a file is opened by running the editor with its path,
// and saving goes through the editor's own Save / Save As dialog (Ctrl+S,
// Ctrl+Shift+S, the path typed into the dialog's Name field, Enter) and is
// verified on disk — the file really holds what was written.

var (
	// "go to the end" (of the document / file): the caret to the end of the text.
	reGoToEnd = regexp.MustCompile(`(?i)^\s*go\s+to\s+(?:the\s+)?(?:end|bottom)(?:\s+of\s+(?:the\s+)?(?:file|document|text|editor|buffer|line|page))?\s*$`)
	// The part before a colon that introduces literal text to type
	// ("type: hello", "write this text: a\nb", "add a new line: three").
	reTypedVerbPrefix = regexp.MustCompile(`(?i)^(?:please\s+|now\s+|then\s+|and\s+)*(?:go\s+to\s+the\s+end\s*,?\s*(?:and\s+)?)?(?:type|write|enter|input|put|insert|add|append)\b`)
	// "run /root/hello.sh": run a script file.
	reRunScript = regexp.MustCompile(`(?i)^\s*(?:please\s+)?(?:run|execute|start)\s+(?:the\s+)?(?:script\s+)?((?:~\/|\/|\.\.?\/)[^\s,;]+)\s*$`)
	// A bare file name ("notes.txt", "todo.md") in a request.
	reFileToken = regexp.MustCompile(`(?:^|\s)([A-Za-z0-9_-]+\.[A-Za-z0-9]{1,6})(?:$|[\s,;.!?])`)
)

// knownFileExt are the extensions of file names a request may write out and
// that must not be read as concepts ("notes.txt" names a file, not the Notes
// app; "hello.sh" a script, not a shell).
var knownFileExt = map[string]bool{
	"txt": true, "md": true, "markdown": true, "sh": true, "bash": true, "py": true, "js": true, "ts": true,
	"json": true, "xml": true, "yaml": true, "yml": true, "toml": true, "ini": true, "cfg": true, "conf": true,
	"css": true, "html": true, "htm": true, "go": true, "c": true, "h": true, "cpp": true, "hpp": true,
	"rs": true, "java": true, "rb": true, "php": true, "pl": true, "lua": true, "sql": true, "csv": true,
	"tsv": true, "log": true, "rst": true, "tex": true, "bat": true, "ps1": true, "desktop": true,
	"pdf": true, "png": true, "jpg": true, "jpeg": true, "gif": true, "svg": true, "webp": true, "bmp": true,
	"zip": true, "tar": true, "gz": true, "tgz": true, "bz2": true, "xz": true, "7z": true, "rar": true,
	"doc": true, "docx": true, "odt": true, "xls": true, "xlsx": true, "ods": true, "ppt": true, "pptx": true,
	"mp3": true, "mp4": true, "wav": true, "ogg": true, "mkv": true, "avi": true, "mov": true, "flac": true,
	"deb": true, "rpm": true, "iso": true, "img": true, "diff": true, "patch": true, "lock": true,
}

// splitTypedColon splits a request that gives literal text after a colon into
// the command part and the text itself: "type: buy milk" → ("type", "buy
// milk"); "write this text: a\nb" → ("write this text", "a\nb"); "add a new
// line: three" → ("add a new line", "three"). The literal is kept exactly
// (newlines and punctuation included) — its words are never read as concepts.
func splitTypedColon(text string) (cmd, lit string, newline, replace, ok bool) {
	i := strings.Index(text, ":")
	if i <= 0 {
		return "", "", false, false, false
	}
	before := strings.TrimSpace(text[:i])
	after := text[i+1:]
	if before == "" || strings.TrimSpace(after) == "" || len(before) > 80 {
		return "", "", false, false, false
	}
	if strings.HasPrefix(strings.TrimSpace(after), "//") {
		return "", "", false, false, false // an address ("http://…"), not text after a colon
	}
	if strings.ContainsAny(before, "/\\") {
		return "", "", false, false, false
	}
	if !reTypedVerbPrefix.MatchString(before) {
		return "", "", false, false, false
	}
	lit = strings.TrimPrefix(after, " ")
	lit = strings.TrimRight(lit, "\r\n")
	low := strings.ToLower(before)
	add := strings.Contains(low, "add") || strings.Contains(low, "append") || strings.Contains(low, "insert")
	newline = strings.Contains(low, "new line") || strings.Contains(low, "newline") ||
		(add && strings.Contains(low, "line")) || (add && strings.Contains(low, "end")) ||
		strings.Contains(low, "append")
	// "write this text: …" (as opposed to "type: …" at the caret or "add a new
	// line: …" at the end) writes the text as the document: what was in the
	// buffer before is replaced.
	verb := strings.TrimSpace(low)
	for _, p := range []string{"please ", "now ", "then ", "and "} {
		verb = strings.TrimPrefix(verb, p)
	}
	replace = strings.HasPrefix(verb, "write") && !newline
	return before, lit, newline, replace, true
}

// editorTextRequest reads a request that types literal text ("type: …",
// "write this text: …", "add a new line: …") or moves the caret to the end
// ("go to the end"). It returns nil when the request is not one of those.
func editorTextRequest(g *Graph, text string) *Resolution {
	if reGoToEnd.MatchString(text) {
		if c, ok := g.Get("desktop.text-editor"); ok {
			return &Resolution{ConceptID: c.ID, ConceptName: c.Name, ActionID: "act.key", ActionName: "key", Confidence: 0.9,
				ActOn: c.ID, Params: map[string]any{"key": "ctrl+end"}, Reason: "go to the end of the text", Tokens: Tokenize(text)}
		}
	}
	cmd, lit, newline, replace, ok := splitTypedColon(text)
	if !ok {
		return nil
	}
	params := map[string]any{"text": lit, "typed": true}
	if newline {
		params["at"] = "end"
		params["newline"] = true
	}
	if replace {
		params["replace"] = true
	}
	id, name, actOn := "display", "display", "display"
	if r := ResolveLocalCtx(g, cmd, ResolveContext{}); r != nil && editorNamesTarget(g, r) {
		id, name, actOn = r.ConceptID, r.ConceptName, r.ActOn
	}
	return &Resolution{ConceptID: id, ConceptName: name, ActionID: "act.type", ActionName: "type", Confidence: 0.9,
		Params: params, ActOn: actOn, Tokens: Tokenize(text),
		Reason: fmt.Sprintf("type the text given (%d line(s))", strings.Count(lit, "\n")+1)}
}

// editorNamesTarget reports whether the command part of a colon-literal
// request names a real target ("in the text editor", "in the terminal") and
// not a notion its words happen to spell ("write this text" is editing text,
// "add a new line" is a line of text).
func editorNamesTarget(g *Graph, r *Resolution) bool {
	if r == nil || r.ConceptID == "" || r.ConceptID == "display" {
		return false
	}
	if g.IsA(r.ConceptID, "function") || g.IsA(r.ConceptID, "action") {
		return false
	}
	if r.ConceptID == "text" || strings.HasPrefix(r.ConceptID, "text.") {
		return false
	}
	return true
}

// completeColonRequest completes the command part of a colon-literal request
// with the subject from the previous step ("type: hello" → "type text
// editor: hello") without touching the literal text.
func completeColonRequest(g *Graph, request, subject, where string) (string, bool) {
	cmd, lit, _, _, ok := splitTypedColon(request)
	if !ok || subject == "" {
		return request, false
	}
	eff := strings.TrimSpace(cmd + " " + subject)
	if res := ResolveLocal(g, eff); res == nil {
		return request, false
	}
	return eff + ": " + lit, true
}

// maskFileNames hides bare file names ("notes.txt") from object matching:
// they name a file on disk, not the concepts their words happen to spell
// ("notes" is not the Notes app, "script" not the shell's script concept).
func maskFileNames(g *Graph, text string) string {
	return reFileToken.ReplaceAllStringFunc(text, func(m string) string {
		tok := strings.TrimSpace(m)
		if tok == "" || pathIsKnownFolder(g, tok) {
			return m
		}
		if !knownFileExt[strings.ToLower(filepathExt(tok))] {
			return m
		}
		return " "
	})
}

// writeTextToFileResolution reads "write the text hello world into
// /root/hello.txt": writing a text into a file.
var reWriteTextToFile = regexp.MustCompile(`(?i)^\s*(?:please\s+)?(?:write|put|save|enter)\s+(.+?)\s+(?:into|to)\s+((?:~\/|\/|\.\.?\/)[^\s,;]+)\s*$`)

func writeTextToFileResolution(g *Graph, text string) *Resolution {
	m := reWriteTextToFile.FindStringSubmatch(text)
	if m == nil {
		return nil
	}
	body := strings.TrimSpace(m[1])
	low := strings.ToLower(body)
	for _, pre := range []string{"this text ", "the following text ", "the text ", "the words ", "the word ", "the line ", "the lines ", "the content ", "the message ", "some text ", "text "} {
		if strings.HasPrefix(low, pre) {
			body = strings.TrimSpace(body[len(pre):])
			break
		}
	}
	if q := QuotedText(body); q != "" {
		body = q
	}
	body = strings.Trim(body, `"'`)
	path := strings.TrimRight(m[2], ".,;:")
	if body == "" || path == "" {
		return nil
	}
	switch strings.ToLower(body) {
	case "file", "the file", "document", "the document", "folder", "directory":
		return nil // "write the file to …" names no text to write
	}
	c, ok := g.Get("file")
	id, name := "file", "file"
	if ok {
		id, name = c.ID, c.Name
	}
	return &Resolution{ConceptID: id, ConceptName: name, ActionID: "act.save", ActionName: "write", Confidence: 0.9,
		ActOn: id, Params: map[string]any{"text": body, "path": path, "writeText": true},
		Reason: fmt.Sprintf("write the text %q into %s", body, path), Tokens: Tokenize(text)}
}

// scriptRunResolution reads "run /root/hello.sh": running a script file.
func scriptRunResolution(g *Graph, text string) *Resolution {
	m := reRunScript.FindStringSubmatch(text)
	if m == nil {
		return nil
	}
	path := strings.TrimRight(m[1], ".,;:")
	if path == "" {
		return nil
	}
	c, ok := g.Get("desktop.terminal")
	if !ok {
		return nil
	}
	return &Resolution{ConceptID: c.ID, ConceptName: c.Name, ActionID: "act.run", ActionName: "run", Confidence: 0.9,
		ActOn: c.ID, Params: map[string]any{"script": path, "cmd": filepath.Clean(expandPath(path))},
		Reason: "run the script " + path, Tokens: Tokenize(text)}
}

// scriptRunCommand is the shell line that runs a script file: the file itself
// when it is executable, else the interpreter its #! line names (a script
// just written in the editor is not executable) — or the usual interpreter
// for its extension.
func scriptRunCommand(path string) string {
	if st, err := os.Stat(path); err == nil && st.Mode()&0o111 != 0 {
		return shellQuote(path)
	}
	if data, err := os.ReadFile(path); err == nil {
		first := strings.SplitN(string(data), "\n", 2)[0]
		if strings.HasPrefix(first, "#!") {
			fields := strings.Fields(strings.TrimPrefix(first, "#!"))
			if len(fields) >= 1 {
				if strings.HasSuffix(fields[0], "env") && len(fields) >= 2 {
					return strings.Join(fields[1:], " ") + " " + shellQuote(path)
				}
				return strings.Join(fields, " ") + " " + shellQuote(path)
			}
		}
	}
	switch strings.ToLower(filepath.Ext(path)) {
	case ".py":
		return "python3 " + shellQuote(path)
	case ".js":
		return "node " + shellQuote(path)
	case ".rb":
		return "ruby " + shellQuote(path)
	case ".pl":
		return "perl " + shellQuote(path)
	}
	return "sh " + shellQuote(path)
}

// ---------------------------------------------------------------------------
// The steps.

// editorStep runs a request about the text editor the way a person works in
// it: typing text, opening a file, saving through the editor's dialog. It
// reports whether the request was such a step (false: the usual ways).
func (r *Runner) editorStep(ctx context.Context, res *Resolution) (bool, error) {
	if res == nil || r.deps.Actuator == nil || r.deps.Windows == nil {
		return false, nil
	}
	g := r.s.graph
	editorish := func(id string) bool {
		return id == "desktop.text-editor" || (id != "" && (g.IsA(id, "desktop.text-editor") || id == "fn.edit-text" || id == "editor.state" || id == "editor.document" || g.IsA(id, "editor.state")))
	}
	switch res.ActionID {
	case "act.open":
		path := editorOpenPath(res)
		if path == "" || (!editorish(res.ConceptID) && !editorish(res.ActOn)) {
			return false, nil
		}
		return true, r.editorOpenFile(ctx, res, path)
	case "act.find", "act.search", "act.replace", "text.search":
		// "find and replace draft with final": the editor's own Find and
		// Replace dialog (Ctrl+R, Ctrl+H on older versions).
		if find, repl, ok := findReplaceRequest(r.deps.Request); ok {
			w := r.editorWindow(ctx)
			if w == nil {
				if res.ConceptID == "text.search" || res.ActionID == "text.search" || editorish(res.ConceptID) || editorish(res.ActOn) {
					return true, r.fail(ctx, "no text editor window is on screen to find and replace in")
				}
				return false, nil
			}
			return true, r.editorFindReplace(ctx, res, *w, find, repl)
		}
	case "act.type":
		text, _ := res.Params["text"].(string)
		if text == "" {
			return false, nil
		}
		typed, _ := res.Params["typed"].(bool)
		explicit := editorish(res.ConceptID) || editorish(res.ActOn)
		if !explicit && !typed {
			return false, nil
		}
		w := r.editorWindow(ctx)
		if w == nil {
			if explicit {
				return true, r.fail(ctx, "no text editor window is on screen to type in")
			}
			return false, nil
		}
		if !explicit && !w.Active {
			// Text with no editor named goes to the window with the keyboard
			// focus: only when the editor has it.
			return false, nil
		}
		return true, r.editorTypeOn(ctx, res, *w, text)
	case "act.save", "act.save-as":
		if wt, _ := res.Params["writeText"].(bool); wt {
			return true, r.editorWriteTextFile(ctx, res)
		}
		if !editorish(res.ConceptID) && !editorish(res.ActOn) {
			return false, nil
		}
		return true, r.editorSave(ctx, res)
	case "act.key":
		if key, _ := res.Params["key"].(string); key == "ctrl+end" && editorish(res.ConceptID) {
			return true, r.editorCaretEnd(ctx, res)
		}
	}
	return false, nil
}

// scriptStep runs a script file in the terminal ("run /root/hello.sh"): the
// command is typed at the terminal's prompt (a terminal is opened when none
// is there) and its exit status read back; when no terminal can be had the
// script runs on the host.
func (r *Runner) scriptStep(ctx context.Context, res *Resolution) (bool, error) {
	if res == nil || r.deps.Actuator == nil || res.ActionID != "act.run" {
		return false, nil
	}
	raw, _ := res.Params["script"].(string)
	if raw == "" {
		return false, nil
	}
	abs := filepath.Clean(expandPath(raw))
	st, err := os.Stat(abs)
	if err != nil || st.IsDir() {
		return true, r.fail(ctx, fmt.Sprintf("%s is not a file: nothing to run", abs))
	}
	cmd := scriptRunCommand(abs)
	r.subtask(3, "run "+filepath.Base(abs), true, nil)
	r.event("act", "desktop.terminal", "", fmt.Sprintf("run %s in the terminal: %s", abs, cmd))
	ran, rerr := r.runVisible(ctx, cmd, "running "+filepath.Base(abs), nil)
	if !ran {
		if herr := r.deps.Actuator.RunSync(ctx, cmd); herr != nil {
			return true, r.fail(ctx, fmt.Sprintf("running %s failed: %v", abs, herr))
		}
		return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("ran %s (no terminal could be opened: it ran on the computer and exited 0)", abs))
	}
	if rerr != nil {
		return true, r.fail(ctx, rerr.Error())
	}
	return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("ran %s in the terminal: the command exited 0", abs))
}

// editorOpenPath is the file path an open request names ("" when none).
func editorOpenPath(res *Resolution) string {
	if res == nil || res.Params == nil {
		return ""
	}
	p, _ := res.Params["path"].(string)
	return strings.TrimSpace(p)
}

// ---- The editor's window ----------------------------------------------------

// editorIsDialog reports whether a window is a dialog of the editor (its
// Save As / Open dialog) rather than the editor's own window.
func editorIsDialog(w x11Window) bool {
	if strings.EqualFold(w.Type, "dialog") || w.TransientFor != 0 {
		return true
	}
	t := strings.ToLower(strings.TrimSpace(w.Title))
	// A window titled with just the program's name is a startup dialog of
	// the editor (Mousepad's "previous session did not end normally —
	// restore?" prompt), not a document window ("Untitled 1 - Mousepad").
	if t == "mousepad" || t == "gedit" || t == "kate" || t == "leafpad" || t == "xed" || t == "pluma" {
		return true
	}
	for _, n := range []string{"save as", "save file", "save", "open file", "open", "select file", "confirm",
		"find and replace", "find", "replace", "go to"} {
		if t == n || strings.HasPrefix(t, n+" ") {
			return true
		}
	}
	return false
}

// editorWindowsIn lists the text editor's visible windows on the current
// desktop (dialogs excluded).
func (r *Runner) editorWindowsIn(obs *Observation) []x11Window {
	if obs == nil {
		return nil
	}
	curDesktop, _ := x11Desktops(obs)
	var out []x11Window
	for _, w := range r.x11ProgramWindows(obs, "desktop.text-editor") {
		if w.Minimized || w.Width <= 80 || w.Height <= 60 || editorIsDialog(w) {
			continue
		}
		if curDesktop >= 0 && w.Desktop >= 0 && w.Desktop != curDesktop {
			continue
		}
		out = append(out, w)
	}
	return out
}

// editorWindow is the text editor's window on screen: the active one when
// there is one, else the topmost.
func (r *Runner) editorWindow(ctx context.Context) *x11Window {
	obs := r.observe(ctx, false, time.Now())
	if obs == nil {
		return nil
	}
	ws := r.editorWindowsIn(obs)
	if len(ws) == 0 {
		return nil
	}
	sort.SliceStable(ws, func(i, j int) bool {
		if ws[i].Active != ws[j].Active {
			return ws[i].Active
		}
		return tagRank(ws[i].StackRank) > tagRank(ws[j].StackRank)
	})
	w := ws[0]
	return &w
}

// editorActive reports whether the window has the keyboard focus: the window
// manager's active window lies on it. A snapshot with no active window at all
// (no focus information) cannot tell and returns true.
func (r *Runner) editorActive(ctx context.Context, w x11Window) bool {
	obs := r.observe(ctx, false, time.Now())
	if obs == nil {
		return true
	}
	anyActive := false
	cx, cy := w.rect().Center()
	for _, o := range x11WindowsOf(obs) {
		if !o.Active {
			continue
		}
		anyActive = true
		// The window manager names the active window by its id: several
		// windows can share one rectangle (two maximized windows), so the
		// rectangle alone would take the covering window for the editor.
		if w.ID != 0 && o.ID != 0 {
			if o.ID == w.ID {
				return true
			}
			continue
		}
		or := o.rect()
		if or.ContainsPoint(cx, cy) || or.IoU(w.rect()) >= 0.5 {
			return true
		}
	}
	return !anyActive
}

// raiseEditor brings the editor window to the front when another window
// covers it or it lacks the keyboard focus.
func (r *Runner) raiseEditor(ctx context.Context, w x11Window) x11Window {
	if r.deps.Actuator == nil || w.ID == 0 {
		return w
	}
	if r.editorActive(ctx, w) {
		return w
	}
	r.event("act", "desktop.text-editor", "", fmt.Sprintf("bring the text editor to the front: %q (window %d)", w.Title, w.ID))
	_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("wmctrl -i -a 0x%x 2>/dev/null || xdotool windowactivate %d", w.ID, w.ID))
	sleepCtx(ctx, 250*time.Millisecond)
	if cur := r.editorWindowByID(ctx, w.ID); cur != nil {
		return *cur
	}
	return w
}

// editorWindowByID is the editor window with the given window-manager id.
func (r *Runner) editorWindowByID(ctx context.Context, id uint32) *x11Window {
	if id == 0 {
		return nil
	}
	obs := r.observe(ctx, false, time.Now())
	if obs == nil {
		return nil
	}
	for _, w := range r.editorWindowsIn(obs) {
		if w.ID == id {
			ww := w
			return &ww
		}
	}
	return nil
}

// focusEditor brings the editor's window to the front and gives it the
// keyboard focus (a click on its title bar) so keys reach its document.
func (r *Runner) focusEditor(ctx context.Context, w x11Window) bool {
	if r.deps.Actuator == nil {
		return false
	}
	w = r.raiseEditor(ctx, w)
	if !r.editorActive(ctx, w) {
		// A click on the header (away from the window buttons) focuses it.
		fx := w.X + max(30, w.Width/3)
		fy := w.Y + min(12, max(6, w.Height/12))
		_ = r.deps.Actuator.Click(ctx, fx, fy)
		sleepCtx(ctx, 200*time.Millisecond)
	}
	return r.editorActive(ctx, w)
}

// editorTitlePath is the file path an editor's title names ("/root/todo.txt
// - Mousepad" → /root/todo.txt; "Untitled 1 - Mousepad" → ""). A leading "*"
// marks unsaved changes.
func editorTitlePath(title string) string {
	t := strings.TrimSpace(title)
	t = strings.TrimLeft(t, "* ")
	for _, sep := range []string{" - ", " — ", " – ", " (~/"} {
		if i := strings.LastIndex(t, sep); i > 0 {
			t = strings.TrimSpace(t[:i])
			break
		}
	}
	t = strings.TrimSpace(strings.TrimSuffix(t, "(modified)"))
	t = strings.TrimSpace(strings.TrimSuffix(t, "[modified]"))
	if strings.HasPrefix(t, "/") || strings.HasPrefix(t, "~/") {
		return filepath.Clean(expandPath(t))
	}
	return ""
}

// editorTitleModified reports whether the title marks unsaved changes.
func editorTitleModified(title string) bool {
	t := strings.TrimSpace(title)
	return strings.HasPrefix(t, "*") || strings.Contains(strings.ToLower(t), "(modified)") || strings.Contains(strings.ToLower(t), "[modified]")
}

// editorBodyBand is the part of the editor's window that holds the document:
// below the title bar and the menu bar, above the bottom edge. Static rows
// (the root warning banner some editors show) are merely constant pixels.
func editorBodyBand(w x11Window) Rect {
	wr := w.rect()
	top := wr.Y0 + 44
	if wr.H() < 120 {
		top = wr.Y0 + 10
	}
	return Rect{X0: wr.X0 + 4, Y0: top, X1: wr.X1 - 28, Y1: wr.Y1 - 10}
}

// editorInkChanged counts the sampled pixels of the document band that
// differ between two frames (the caret's own box is skipped: its blink is not
// typing).
func editorInkChanged(before, after *Observation, band Rect, cursor image.Point, hasCursor bool) int {
	if before == nil || after == nil || before.W != after.W || before.H != after.H {
		return 0
	}
	band = band.Clamp(after.W, after.H)
	changed := 0
	for y := band.Y0; y < band.Y1; y += 2 {
		for x := band.X0; x < band.X1; x += 2 {
			if hasCursor && abs64(x-cursor.X) <= 18 && abs64(y-cursor.Y) <= 18 {
				continue
			}
			if dist(after.Pix[y*after.W+x], before.Pix[y*before.W+x]) > 40 {
				changed++
			}
		}
	}
	return changed
}

// editorWindowShowing finds the editor window whose title names the file
// (the path, or its base name).
func (r *Runner) editorWindowShowing(ctx context.Context, abs string) *x11Window {
	obs := r.observe(ctx, false, time.Now())
	if obs == nil {
		return nil
	}
	base := filepath.Base(abs)
	for _, w := range r.editorWindowsIn(obs) {
		t := w.Title
		if strings.Contains(t, abs) || strings.Contains(t, base) {
			ww := w
			return &ww
		}
	}
	return nil
}

// editorCommandFor is the editor's command with the file to open: the first
// installed editor command the graph knows ("mousepad '/root/a.txt'").
func (r *Runner) editorCommandFor(path string) string {
	res := &Resolution{ConceptID: "desktop.text-editor", ConceptName: "text editor", ActOn: "desktop.text-editor", ActionID: "act.open"}
	for _, c := range r.commandsFor(res, Plan{Command: true}) {
		if strings.Contains(c, "{") {
			continue
		}
		if commandWorksCached(commandBinary(c)) {
			return strings.TrimSpace(c) + " " + shellQuote(path)
		}
	}
	return ""
}

// editorDialogIDs are the editor's dialogs already on screen.
func (r *Runner) editorDialogIDs(ctx context.Context) map[uint32]bool {
	ids := map[uint32]bool{}
	obs := r.observe(ctx, false, time.Now())
	if obs == nil {
		return ids
	}
	for _, w := range x11WindowsOf(obs) {
		if w.app() && editorIsDialog(w) {
			ids[w.ID] = true
		}
	}
	return ids
}

// editorWaitDialog waits for a dialog of the editor that was not there before.
func (r *Runner) editorWaitDialog(ctx context.Context, before map[uint32]bool, timeout time.Duration) *x11Window {
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 150*time.Millisecond)
		obs := r.observe(ctx, false, time.Now())
		if obs == nil {
			continue
		}
		for _, w := range x11WindowsOf(obs) {
			if !w.app() || w.Minimized || before[w.ID] || !editorIsDialog(w) {
				continue
			}
			ww := w
			return &ww
		}
	}
	return nil
}

// waitDialogLabels waits (a few seconds) until the dialog's labels can be
// read: the window manager lists a dialog before it has finished drawing,
// and the reading of a frame taken too early is empty (or the clicks and
// keys sent then fall on a window that is not listening yet).
func (r *Runner) waitDialogLabels(ctx context.Context, dlg *x11Window, timeout time.Duration) []fmLabel {
	if dlg == nil {
		return nil
	}
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) && ctx.Err() == nil {
		if obs := r.observe(ctx, true, time.Now()); obs != nil {
			if ls := r.textLabelsIn(obs, dlg.rect()); len(ls) > 0 {
				sleepCtx(ctx, 150*time.Millisecond)
				return ls
			}
		}
		sleepCtx(ctx, 250*time.Millisecond)
	}
	return nil
}

// editorDialogOpen reports whether the dialog window is still on screen.
func (r *Runner) editorDialogOpen(ctx context.Context, id uint32) bool {
	if id == 0 {
		return false
	}
	obs := r.observe(ctx, false, time.Now())
	if obs == nil {
		return false
	}
	for _, w := range x11WindowsOf(obs) {
		if w.ID == id && !w.Minimized {
			return true
		}
	}
	return false
}

// ---- Opening a file in the editor -------------------------------------------

// editorOpenFile opens a file in the text editor the way a person does: the
// editor is started with the file's path (an editor that is already open
// shows the file in another tab), and the window's title is waited for to
// name the file — the proof the file is the one shown.
func (r *Runner) editorOpenFile(ctx context.Context, res *Resolution, path string) error {
	abs := filepath.Clean(expandPath(path))
	st, err := os.Stat(abs)
	if err != nil || st.IsDir() {
		return r.fail(ctx, fmt.Sprintf("%s is not a file: nothing to open in the text editor", abs))
	}
	base := filepath.Base(abs)
	if w := r.editorWindowShowing(ctx, abs); w != nil {
		r.raiseEditor(ctx, *w)
		r.event("judge", "desktop.text-editor", "x11.windows", fmt.Sprintf("the text editor already shows %s (%q)", base, w.Title))
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("the file %s is already open in the text editor (%q)", abs, w.Title))
	}
	cmd := r.editorCommandFor(abs)
	if cmd == "" {
		return r.fail(ctx, "no text editor is installed on this computer")
	}
	r.subtask(3, fmt.Sprintf("open %s in the text editor", base), true, nil)
	r.event("act", "desktop.text-editor", "", fmt.Sprintf("open %s in the text editor: %s", abs, cmd))
	if err := r.deps.Actuator.Run(ctx, cmd); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not start the text editor for %s: %v", abs, err))
	}
	deadline := time.Now().Add(12 * time.Second)
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 250*time.Millisecond)
		w := r.editorWindowShowing(ctx, abs)
		if w == nil {
			// A crashed previous session leaves the editor asking whether to
			// restore its old data ("It seems that the previous session did
			// not end normally"): that stale data is not what was asked to
			// open — No, and the editor goes on to open the file.
			r.dismissEditorCrashDialog(ctx)
			continue
		}
		r.raiseEditor(ctx, *w)
		sleepCtx(ctx, 150*time.Millisecond)
		note := ""
		r.event("met", "editor.document", "x11.windows", fmt.Sprintf("the text editor window shows %s: %q%s", base, w.Title, note))
		r.s.Memory().SetFact("last.file", "file", abs, 0.95, "action", 30*time.Minute)
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("opened %s in the text editor: the window %q shows it%s", abs, w.Title, note))
	}
	if ctx.Err() != nil {
		return r.cancel(ctx)
	}
	return r.fail(ctx, fmt.Sprintf("the text editor did not open %s: no window title named it within the time given", abs))
}

// ---- Typing into the editor -------------------------------------------------

// editorTypeOn types text into the editor's window: the window is focused,
// the caret placed (at the end for "go to the end and add a new line", else
// at the start of the document), and every line typed with Enter between
// lines. It is confirmed from the pixels of the document: the text area
// changed (the caret's blink does not count).
func (r *Runner) editorTypeOn(ctx context.Context, res *Resolution, w x11Window, text string) error {
	lines := strings.Split(text, "\n")
	atEnd, _ := res.Params["at"].(string)
	newline, _ := res.Params["newline"].(bool)
	r.subtask(3, fmt.Sprintf("type %d line(s) in the text editor", len(lines)), true, nil)
	if !r.focusEditor(ctx, w) {
		return r.fail(ctx, "the text editor window could not be given the keyboard focus")
	}
	// The frame the typing is compared against is taken once the editor is
	// in front: its being raised is not the text appearing.
	sleepCtx(ctx, 120*time.Millisecond)
	before := r.observe(ctx, false, time.Now())
	// The caret goes where the text is to be written: "write this text" is
	// the document's text (what was there is replaced), "add a new line" is
	// at the end, anything else is typed at the caret at the start.
	replace, _ := res.Params["replace"].(bool)
	switch {
	case replace:
		_ = r.deps.Actuator.TapKey(ctx, "a", []string{"ctrl"})
	case atEnd == "end" || newline:
		_ = r.deps.Actuator.TapKey(ctx, "end", []string{"ctrl"})
	default:
		_ = r.deps.Actuator.TapKey(ctx, "home", []string{"ctrl"})
	}
	sleepCtx(ctx, 120*time.Millisecond)
	if newline && !r.editorEndsWithNewline(w) {
		_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
		sleepCtx(ctx, 120*time.Millisecond)
	}
	r.event("act", "desktop.text-editor", "", fmt.Sprintf("type %d line(s) into %q: %q", len(lines), w.Title, clipText(strings.ReplaceAll(text, "\n", "\\n"), 80)))
	for i, line := range lines {
		if line != "" {
			if err := r.deps.Actuator.TypeText(ctx, line); err != nil {
				return r.fail(ctx, fmt.Sprintf("could not type the text into the text editor: %v", err))
			}
		}
		if i < len(lines)-1 {
			sleepCtx(ctx, 80*time.Millisecond)
			if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
				return r.fail(ctx, fmt.Sprintf("could not press Enter between lines: %v", err))
			}
			sleepCtx(ctx, 80*time.Millisecond)
		}
	}
	sleepCtx(ctx, 250*time.Millisecond)
	after := r.observe(ctx, false, time.Now())
	cur, hasCursor := r.deps.Cursor()
	changed := editorInkChanged(before, after, editorBodyBand(w), cur, hasCursor)
	if changed < 30 {
		return r.fail(ctx, fmt.Sprintf("the text did not appear in the text editor: the document area changed by only %d samples after typing %q", changed, clipText(strings.ReplaceAll(text, "\n", "\\n"), 60)))
	}
	note := fmt.Sprintf("the document area changed (%d samples)", changed)
	r.event("met", "editor.document", "", note)
	if p := editorTitlePath(w.Title); p != "" {
		r.s.Memory().SetFact("last.edited", "file", p, 0.95, "action", 30*time.Minute)
		r.s.Memory().SetFact("last.file", "file", p, 0.95, "action", 30*time.Minute)
	}
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("typed %d line(s) into the text editor: %s", len(lines), note))
}

// editorEndsWithNewline reports whether the document in the editor already
// sits at the start of an empty line at its end — the file the editor shows
// is unmodified and ends with a newline — so "add a new line" only has to
// type the text instead of opening yet another empty line.
func (r *Runner) editorEndsWithNewline(w x11Window) bool {
	if editorTitleModified(w.Title) {
		return false
	}
	path := editorTitlePath(w.Title)
	if path == "" {
		return false
	}
	data, err := os.ReadFile(path)
	if err != nil || len(data) == 0 {
		return false
	}
	return data[len(data)-1] == '\n'
}

// editorCaretEnd puts the caret at the end of the editor's document ("go to
// the end"): the window gets the focus and Ctrl+End goes there.
func (r *Runner) editorCaretEnd(ctx context.Context, res *Resolution) error {
	w := r.editorWindow(ctx)
	if w == nil {
		return r.fail(ctx, "no text editor window is on screen to go to the end of")
	}
	r.subtask(3, "go to the end of the text in the editor", true, nil)
	if !r.focusEditor(ctx, *w) {
		return r.fail(ctx, "the text editor window could not be given the keyboard focus")
	}
	if err := r.deps.Actuator.TapKey(ctx, "end", []string{"ctrl"}); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not move the caret to the end: %v", err))
	}
	sleepCtx(ctx, 150*time.Millisecond)
	r.event("act", "desktop.text-editor", "", fmt.Sprintf("caret to the end of the document in %q (Ctrl+End)", w.Title))
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("the caret is at the end of the text in the text editor (%q)", w.Title))
}

// editorWriteTextFile writes a text into a file ("write the text hello world
// into /root/hello.txt"): the file is written and read back to confirm it
// holds the text.
func (r *Runner) editorWriteTextFile(ctx context.Context, res *Resolution) error {
	path, _ := res.Params["path"].(string)
	body, _ := res.Params["text"].(string)
	abs := filepath.Clean(expandPath(path))
	if st, err := os.Stat(abs); err == nil && st.IsDir() {
		return r.fail(ctx, fmt.Sprintf("%s is a folder: a text cannot be written into it", abs))
	}
	r.subtask(3, fmt.Sprintf("write the text into %s", abs), true, nil)
	if err := os.MkdirAll(filepath.Dir(abs), 0o755); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not make the folder for %s: %v", abs, err))
	}
	r.event("act", "file", "", fmt.Sprintf("write %q into %s", clipText(body, 60), abs))
	if err := os.WriteFile(abs, []byte(body+"\n"), 0o644); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not write %s: %v", abs, err))
	}
	got, err := os.ReadFile(abs)
	if err != nil || !strings.Contains(string(got), strings.TrimSpace(body)) {
		return r.fail(ctx, fmt.Sprintf("%s was written but does not hold the text", abs))
	}
	r.s.Memory().SetFact("last.file", "file", abs, 0.95, "action", 30*time.Minute)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("wrote the text %q into %s: the file holds it", clipText(body, 60), abs))
}

// ---- Saving through the editor's dialog -------------------------------------

// editorSave saves the editor's document: Ctrl+S in place when the document
// already has the file's path, else Ctrl+Shift+S opens the Save As dialog,
// the path is typed into its Name field and Enter confirms. What is saved is
// checked on disk: the file is there and holds the new content.
func (r *Runner) editorSave(ctx context.Context, res *Resolution) error {
	w := r.editorWindow(ctx)
	if w == nil {
		return r.fail(ctx, "no text editor window is on screen to save the file")
	}
	shown := editorTitlePath(w.Title)
	want := ""
	if to, _ := res.Params["to"].(string); to != "" {
		want = filepath.Clean(expandPath(to))
	} else if p, _ := res.Params["path"].(string); p != "" {
		want = filepath.Clean(expandPath(p))
	}
	if want == "" {
		want = shown
	}
	if want == "" {
		return r.fail(ctx, fmt.Sprintf("the text editor shows no file (%q) and no path was named to save it as", w.Title))
	}
	if st, err := os.Stat(want); err == nil && st.IsDir() {
		return r.fail(ctx, fmt.Sprintf("%s is a folder, not a file: nothing to save there", want))
	}
	beforeBytes, beforeErr := os.ReadFile(want)
	hadBefore := beforeErr == nil
	beforeMod := time.Time{}
	if st, err := os.Stat(want); err == nil {
		beforeMod = st.ModTime()
	}
	saveAs := shown != want
	if !r.focusEditor(ctx, *w) {
		return r.fail(ctx, "the text editor window could not be given the keyboard focus")
	}
	r.subtask(3, fmt.Sprintf("save the file as %s", want), true, nil)
	var dlg *x11Window
	if saveAs {
		r.event("act", "desktop.text-editor", "", fmt.Sprintf("save the document as %s: Ctrl+Shift+S opens the Save As dialog", want))
		before := r.editorDialogIDs(ctx)
		_ = r.deps.Actuator.TapKey(ctx, "s", []string{"ctrl", "shift"})
		dlg = r.editorWaitDialog(ctx, before, 2500*time.Millisecond)
		if dlg == nil {
			// Some editors open the save dialog from Ctrl+S on an untitled document.
			_ = r.deps.Actuator.TapKey(ctx, "s", []string{"ctrl"})
			dlg = r.editorWaitDialog(ctx, before, 2500*time.Millisecond)
		}
		if dlg == nil {
			return r.fail(ctx, "the Save As dialog did not open in the text editor")
		}
	} else {
		r.event("act", "desktop.text-editor", "", fmt.Sprintf("save the document to %s: Ctrl+S", want))
		before := r.editorDialogIDs(ctx)
		_ = r.deps.Actuator.TapKey(ctx, "s", []string{"ctrl"})
		sleepCtx(ctx, 400*time.Millisecond)
		dlg = r.editorWaitDialog(ctx, before, 1200*time.Millisecond)
	}
	if dlg != nil {
		r.event("met", "editor.save-dialog", "x11.windows", fmt.Sprintf("the Save As dialog is open: %q (%s)", dlg.Title, dlg.Class), 0, 2500, 0)
		r.waitDialogLabels(ctx, dlg, 4*time.Second)
		// The Name field is emptied key by key and the full path typed into
		// it: Ctrl+A does not always select the existing name in the file
		// chooser's entry, and the path typed after it made a folder name
		// ("agenda.txt/root/office/archive/agenda-final.txt"). Up to two
		// tries: a chooser error dialog is dismissed with Enter first.
		ok, closed := false, false
		for attempt := 0; attempt < 2 && !ok && ctx.Err() == nil; attempt++ {
			if attempt > 0 {
				// dismiss an error dialog of the chooser ("The folder contents
				// could not be displayed"), whose OK is its default button
				_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
				sleepCtx(ctx, 500*time.Millisecond)
			}
			sleepCtx(ctx, 300*time.Millisecond)
			// Click into the dialog's Name field (the entry along its top):
			// the field is the dialog's own and it has to have the keyboard
			// focus before anything is typed.
			if dr := dlg.rect(); dr.W() > 200 && dr.H() > 100 {
				_ = r.deps.Actuator.Click(ctx, dr.X0+dr.W()/2, dr.Y0+50)
				sleepCtx(ctx, 250*time.Millisecond)
			}
			for i := 0; i < 48; i++ {
				_ = r.deps.Actuator.TapKey(ctx, "backspace", nil)
				time.Sleep(8 * time.Millisecond)
			}
			sleepCtx(ctx, 120*time.Millisecond)
			if err := r.deps.Actuator.TypeText(ctx, want); err != nil {
				return r.fail(ctx, fmt.Sprintf("could not type the path %s into the Save dialog: %v", want, err))
			}
			sleepCtx(ctx, 250*time.Millisecond)
			_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
			// The dialog closes and the file appears on disk.
			deadline := time.Now().Add(6 * time.Second)
			entered := time.Now()
			for time.Now().Before(deadline) && ctx.Err() == nil {
				closed = !r.editorDialogOpen(ctx, dlg.ID)
				if closed && editorFileSaved(want, beforeBytes, hadBefore, beforeMod) {
					ok = true
					break
				}
				if !closed && time.Since(entered) > 2000*time.Millisecond {
					entered = time.Now()
					_ = r.deps.Actuator.TapKey(ctx, "enter", nil) // the dialog was still waiting
				}
				sleepCtx(ctx, 200*time.Millisecond)
			}
			if !ok && closed {
				break // closed without writing the file: another try would not help
			}
		}
		if !ok {
			if !closed {
				return r.fail(ctx, fmt.Sprintf("the Save As dialog stayed open: %s was not saved", want))
			}
			return r.fail(ctx, fmt.Sprintf("the Save dialog closed but %s is not on disk with the document's content", want))
		}
	} else {
		// Saved in place (Ctrl+S): wait for the file to be written.
		deadline := time.Now().Add(6 * time.Second)
		ok := false
		for time.Now().Before(deadline) && ctx.Err() == nil {
			if editorFileSaved(want, beforeBytes, hadBefore, beforeMod) {
				ok = true
				break
			}
			if cur := r.editorWindowByID(ctx, w.ID); cur != nil && !editorTitleModified(cur.Title) && shown == want && hadBefore {
				// Nothing was changed in the document: it is already saved as it is.
				if curBytes, err := os.ReadFile(want); err == nil && string(curBytes) == string(beforeBytes) {
					ok = true
					break
				}
			}
			sleepCtx(ctx, 200*time.Millisecond)
		}
		if !ok {
			return r.fail(ctx, fmt.Sprintf("saved %s with Ctrl+S but the file was not written (still the old content)", want))
		}
	}
	var n int
	if data, err := os.ReadFile(want); err == nil {
		n = len(data)
	}
	r.s.Memory().SetFact("last.saved", "file", want, 0.95, "action", 30*time.Minute)
	r.s.Memory().SetFact("last.file", "file", want, 0.95, "action", 30*time.Minute)
	cur := ""
	if cw := r.editorWindowByID(ctx, w.ID); cw != nil {
		cur = cw.Title
	}
	note := fmt.Sprintf("saved the file as %s: it is on disk (%d bytes)", want, n)
	if cur != "" {
		note += fmt.Sprintf(" and the editor's title is %q", cur)
	}
	r.event("met", "editor.document", "", note)
	return r.finish(executionengine.StatusCompleted, note)
}

// editorFileSaved reports whether the file on disk now has new content (or
// did not exist before and exists now).
func editorFileSaved(path string, before []byte, hadBefore bool, beforeMod time.Time) bool {
	st, err := os.Stat(path)
	if err != nil || st.IsDir() {
		return false
	}
	if !hadBefore {
		return true
	}
	if now, err := os.ReadFile(path); err == nil && string(now) != string(before) {
		return true
	}
	return st.ModTime().After(beforeMod.Add(10 * time.Millisecond))
}

// ---- Find and replace in the text editor ------------------------------------

var reFindReplace = regexp.MustCompile(`(?i)\b(?:find\s+and\s+replace|find\s*&\s*replace|search\s+and\s+replace|replace(?:\s+all)?(?:\s+occurrences?\s+of)?)\s+(?:"([^"]+)"|'([^']+)'|(\S+))\s+(?:with|by|to|->)\s+(?:"([^"]+)"|'([^']+)'|(\S+))`)

// findReplaceRequest reads the search and replacement text of a find-and-
// replace request ("find and replace draft with final", "replace all
// occurrences of draft with final").
func findReplaceRequest(text string) (find, repl string, ok bool) {
	m := reFindReplace.FindStringSubmatch(text)
	if m == nil {
		return "", "", false
	}
	pick := func(a, b, c string) string {
		for _, v := range []string{a, b, c} {
			if v != "" {
				return strings.Trim(v, `.,;:!?`)
			}
		}
		return ""
	}
	find, repl = pick(m[1], m[2], m[3]), pick(m[4], m[5], m[6])
	if find == "" || repl == "" {
		return "", "", false
	}
	return find, repl, true
}

// findLabelExact finds the label that reads as want: an exact reading first,
// then one that contains the wanted words (a button "Replace" over a line
// "Replace all in:").
func findLabelExact(labels []fmLabel, want string) (fmLabel, bool) {
	w := normalizeName(want)
	if w == "" {
		return fmLabel{}, false
	}
	best := fmLabel{}
	bestScore := -1
	for _, l := range labels {
		n := normalizeName(l.Text)
		if n == "" {
			continue
		}
		if n == w {
			return l, true
		}
		if strings.Contains(n, w) {
			score := 100 - abs64(len(n)-len(w))
			if score > bestScore {
				best, bestScore = l, score
			}
		}
	}
	return best, bestScore >= 0
}

// editorFindReplace does "find and replace X with Y" in the text editor's
// own Find and Replace dialog: the dialog is opened (Ctrl+R, Ctrl+H on
// older editors), the search text and the replacement are typed into its
// fields and Replace is clicked once for each occurrence in the document
// (the document on disk is what the count is read from). What proves it is
// the document area of the editor changing.
func (r *Runner) editorFindReplace(ctx context.Context, res *Resolution, w x11Window, find, repl string) error {
	w = r.raiseEditor(ctx, w)
	if !r.focusEditor(ctx, w) {
		return r.fail(ctx, "the text editor window could not be given the keyboard focus")
	}
	path := editorTitlePath(w.Title)
	occurrences := 0
	if path != "" {
		if data, err := os.ReadFile(path); err == nil {
			occurrences = strings.Count(string(data), find)
		}
	}
	r.subtask(3, fmt.Sprintf("replace %q with %q in the text editor", find, repl), true, nil)
	beforeFrame := r.observe(ctx, false, time.Now())
	r.event("act", "desktop.text-editor", "", fmt.Sprintf("open the Find and Replace dialog in %q (Ctrl+R) for %q → %q", w.Title, find, repl))
	before := r.editorDialogIDs(ctx)
	_ = r.deps.Actuator.TapKey(ctx, "r", []string{"ctrl"})
	dlg := r.editorWaitDialog(ctx, before, 2500*time.Millisecond)
	if dlg == nil {
		// Older editors bind Find and Replace to Ctrl+H.
		_ = r.deps.Actuator.TapKey(ctx, "h", []string{"ctrl"})
		dlg = r.editorWaitDialog(ctx, before, 1500*time.Millisecond)
	}
	if dlg == nil {
		return r.fail(ctx, "the Find and Replace dialog did not open in the text editor")
	}
	r.event("met", "editor.find-dialog", "x11.windows", fmt.Sprintf("the Find and Replace dialog is open: %q (%s)", dlg.Title, dlg.Class), 0, 2500, 0)
	labels := r.waitDialogLabels(ctx, dlg, 4*time.Second)
	if len(labels) == 0 {
		// Nothing in the dialog could be read to click the fields safely:
		// close it rather than typing blind into the document.
		if r.editorDialogOpen(ctx, dlg.ID) {
			_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
			sleepCtx(ctx, 250*time.Millisecond)
		}
		return r.fail(ctx, "the Find and Replace dialog opened but its fields could not be read (empty frame)")
	}
	// The two fields are clicked in by their captions ("Search for" /
	// "Replace with:") — Tab from the search entry lands on its drop-down
	// arrow, not in the replacement field, and the text typed there is lost.
	clickField := func(caption string) bool {
		for _, l := range labels {
			if labelNamesText(l.Text, caption) {
				fx := l.Rect.X1 + 60
				fy := (l.Rect.Y0 + l.Rect.Y1) / 2
				if l.Rect.X1+60 > dlg.rect().X1-20 {
					fx = l.Rect.X1 + 30
				}
				_ = r.deps.Actuator.Click(ctx, fx, fy)
				sleepCtx(ctx, 180*time.Millisecond)
				return true
			}
		}
		return false
	}
	// The "Search for" field has the keyboard focus when the dialog opens.
	if !clickField("search for") {
		_ = r.deps.Actuator.TapKey(ctx, "a", []string{"ctrl"})
		sleepCtx(ctx, 90*time.Millisecond)
	}
	_ = r.deps.Actuator.TapKey(ctx, "a", []string{"ctrl"})
	sleepCtx(ctx, 90*time.Millisecond)
	if err := r.deps.Actuator.TypeText(ctx, find); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not type the search text %q into the dialog: %v", find, err))
	}
	sleepCtx(ctx, 140*time.Millisecond)
	if !clickField("replace with") {
		_ = r.deps.Actuator.TapKey(ctx, "tab", nil)
		sleepCtx(ctx, 140*time.Millisecond)
	}
	_ = r.deps.Actuator.TapKey(ctx, "a", []string{"ctrl"})
	sleepCtx(ctx, 90*time.Millisecond)
	if err := r.deps.Actuator.TypeText(ctx, repl); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not type the replacement text %q into the dialog: %v", repl, err))
	}
	sleepCtx(ctx, 180*time.Millisecond)
	// The dialog's Replace button: once for each occurrence in the document
	// (a person clicks Replace until no match is left).
	labels = r.textLabelsIn(r.observe(ctx, true, time.Now()), dlg.rect())
	var seen []string
	for _, l := range labels {
		seen = append(seen, strings.TrimSpace(l.Text))
	}
	r.event("explore", "editor.find-dialog", "pixel.letters", fmt.Sprintf("the dialog's labels read: %s", strings.Join(seen, " | ")))
	btn, ok := findButtonLabel(labels, "replace all")
	if !ok {
		btn, ok = findButtonLabel(labels, "replace")
	}
	if !ok {
		// A dialog without a readable button: its default action is Enter.
		_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
		sleepCtx(ctx, 300*time.Millisecond)
	} else {
		cx, cy := btn.Rect.Center()
		clicks := occurrences
		if clicks <= 0 {
			clicks = 1
		}
		for i := 0; i < clicks; i++ {
			r.event("act", "editor.find-dialog", "", fmt.Sprintf("click %q at (%d,%d) (%d of %d)", strings.TrimSpace(btn.Text), cx, cy, i+1, clicks))
			_ = r.deps.Actuator.Click(ctx, cx, cy)
			sleepCtx(ctx, 350*time.Millisecond)
		}
	}
	// Close the dialog: the editor is left ready for the next step ("save").
	if r.editorDialogOpen(ctx, dlg.ID) {
		labels = r.textLabelsIn(r.observe(ctx, true, time.Now()), dlg.rect())
		if closeBtn, ok := findButtonLabel(labels, "close"); ok {
			ccx, ccy := closeBtn.Rect.Center()
			r.event("act", "editor.find-dialog", "", fmt.Sprintf("close the dialog: click %q at (%d,%d)", strings.TrimSpace(closeBtn.Text), ccx, ccy))
			_ = r.deps.Actuator.Click(ctx, ccx, ccy)
			sleepCtx(ctx, 300*time.Millisecond)
		}
	}
	for i := 0; i < 3 && r.editorDialogOpen(ctx, dlg.ID); i++ {
		// Escape closes the dialog (its Close button may read badly).
		r.event("act", "editor.find-dialog", "", "close the dialog: Escape")
		_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
		sleepCtx(ctx, 300*time.Millisecond)
	}
	if r.editorDialogOpen(ctx, dlg.ID) {
		r.event("also", "editor.find-dialog", "", fmt.Sprintf("the dialog %q is still open after Replace and Escape", dlg.Title))
	}
	// What proves it: the document area of the editor changed.
	sleepCtx(ctx, 200*time.Millisecond)
	afterFrame := r.observe(ctx, false, time.Now())
	cur, hasCursor := r.deps.Cursor()
	changed := editorInkChanged(beforeFrame, afterFrame, editorBodyBand(w), cur, hasCursor)
	if changed < 20 {
		return r.fail(ctx, fmt.Sprintf("replace %q with %q ran in the Find and Replace dialog but the document did not change (%d samples differ)", find, repl, changed))
	}
	note := fmt.Sprintf("replaced %q with %q in the text editor (%d occurrence(s) clicked in the Find and Replace dialog; the document changed, %d samples)", find, repl, occurrences, changed)
	if path != "" {
		r.s.Memory().SetFact("last.edited", "file", path, 0.95, "action", 30*time.Minute)
		r.s.Memory().SetFact("last.file", "file", path, 0.95, "action", 30*time.Minute)
	}
	r.event("met", "editor.document", "", note)
	return r.finish(executionengine.StatusCompleted, note)
}

// dismissEditorCrashDialog answers the editor's "previous session did not
// end normally — restore the available data?" prompt with No: the editor is
// being opened for a file now, and stale autosaved tabs would only be in the
// way. It does nothing when no such dialog is on screen.
func (r *Runner) dismissEditorCrashDialog(ctx context.Context) {
	if r.deps.Actuator == nil || r.deps.Windows == nil {
		return
	}
	obs := r.observe(ctx, false, time.Now())
	if obs == nil {
		return
	}
	for _, w := range x11WindowsOf(obs) {
		if !w.app() || w.Minimized || w.Width < 120 || w.Height < 60 {
			continue
		}
		isEditorWindow := editorIsDialog(w) || strings.EqualFold(strings.TrimSpace(w.Title), "Mousepad") ||
			strings.Contains(strings.ToLower(w.Class+" "+w.Instance), "mousepad")
		if !isEditorWindow {
			continue
		}
		area := w.rect().Pad(30).Clamp(obs.W, obs.H)
		labels := r.textLabelsIn(obs, area)
		if len(labels) == 0 {
			continue
		}
		var words []string
		for _, l := range labels {
			words = append(words, strings.ToLower(strings.TrimSpace(l.Text)))
		}
		joined := strings.Join(words, " ")
		noBtn, hasNo := findButtonLabel(labels, "no")
		_, hasYes := findButtonLabel(labels, "yes")
		asksRestore := strings.Contains(joined, "restore") || strings.Contains(joined, "session") || strings.Contains(joined, "previous")
		// A small editor dialog with No and Yes buttons at startup is the
		// "previous session did not end normally — restore?" prompt (its
		// sentence may read badly as letters).
		if !asksRestore && !(hasNo && hasYes && w.Height < 260 && strings.EqualFold(strings.TrimSpace(w.Title), "Mousepad")) {
			r.event("explore", "desktop.text-editor", "pixel.letters", fmt.Sprintf("editor dialog %q: labels read: %s", w.Title, strings.Join(words, " | ")))
			continue
		}
		btn, ok := noBtn, hasNo
		if !ok {
			continue
		}
		cx, cy := btn.Rect.Center()
		r.event("act", "desktop.text-editor", "", fmt.Sprintf("the text editor asks whether to restore a previous session (%q): clicking No at (%d,%d)", w.Title, cx, cy))
		_ = r.deps.Actuator.Click(ctx, cx, cy)
		sleepCtx(ctx, 350*time.Millisecond)
		return
	}
}

// findButtonLabel finds a button among the labels of a dialog by its own
// words: the label must be just those words (a field's caption "Replace
// with:" is not the "Replace" button), allowing the letter reader one wrong
// letter per word.
func findButtonLabel(labels []fmLabel, want string) (fmLabel, bool) {
	w := strings.Fields(strings.ToLower(want))
	if len(w) == 0 {
		return fmLabel{}, false
	}
	best := fmLabel{}
	bestScore := -1
	for _, l := range labels {
		ws := splitWords(strings.ToLower(strings.TrimSpace(l.Text)))
		if len(ws) < len(w) {
			continue
		}
		// The label may carry the button's icon or a mnemonic in front
		// ("(2 Repl", "x Close"): the button's own words are at the end.
		if len(ws) > len(w) {
			ws = ws[len(ws)-len(w):]
		}
		ok := true
		score := 0
		for i := range w {
			x := normalizeName(ws[i])
			y := normalizeName(w[i])
			if x == y {
				score += 10
				continue
			}
			need := len(y) - 1
			if len(y) >= 6 {
				need = len(y) - 2
			}
			if len(y) >= 3 && lcsLen(x, y) >= need {
				score += 5
				continue
			}
			// A button's label cut short at the end ("Repl" for "Replace"):
			// the first letters of the word are the word's own.
			if len(x) >= 4 && strings.HasPrefix(y, x) {
				score += 4
				continue
			}
			ok = false
			break
		}
		if ok && score > bestScore {
			best, bestScore = l, score
		}
	}
	return best, bestScore >= 0
}
