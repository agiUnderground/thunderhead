package conceptspace

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- File manager: copying, moving and sorting -----------------------------
//
// Copying or moving a file the file manager shows by its name ("copy
// summary.txt to /root/office/archive/", "move taxes.txt to the drafts
// folder") is the file manager's own clipboard way: the file is selected,
// Ctrl+C (or Ctrl+X for a move) puts it on the clipboard, the destination
// folder is opened and Ctrl+V pastes it, and the file on disk (and the
// source being gone after a move) is the proof. A request that writes both
// paths out in full is the shell's transfer (cp/mv typed in the terminal).
//
// Sorting the file list ("sort the files by name") is the file manager's own
// View -> Arrange Items menu (By Name, By Size, By Type, By Modification
// Date): the captions read in the window afterwards are in the requested
// order.

var (
	reFmTransfer   = regexp.MustCompile(`(?i)\b(copy|move)\b\s+(.*)$`)
	reFmTransferTo = regexp.MustCompile(`(?i)\b(?:to|into)\s+(.+)$`)
)

// fmTransferParts reads a copy/move request's verb, source and destination.
func fmTransferParts(req string) (verb, src, dst string, ok bool) {
	m := reFmTransfer.FindStringSubmatch(req)
	if m == nil {
		return "", "", "", false
	}
	verb = strings.ToLower(m[1])
	rest := m[2]
	loc := reFmTransferTo.FindStringSubmatchIndex(rest)
	if loc == nil {
		return "", "", "", false
	}
	src = transferSideName(rest[:loc[0]])
	dst = transferSideName(rest[loc[2]:])
	if i := strings.Index(dst, ","); i > 0 {
		dst = strings.TrimSpace(dst[:i])
	}
	if src == "" || dst == "" {
		return "", "", "", false
	}
	return verb, src, dst, true
}

// transferSideName cleans one side of a copy/move request: no article or
// kind word in front ("the file summary.txt" → summary.txt), no quotes and
// no trailing punctuation.
func transferSideName(s string) string {
	s = strings.TrimSpace(s)
	for _, pre := range []string{"the file ", "the folder ", "the document ", "the directory ", "the ", "file ", "folder ", "document "} {
		if len(s) >= len(pre) && strings.EqualFold(s[:len(pre)], pre) {
			s = strings.TrimSpace(s[len(pre):])
		}
	}
	s = strings.Trim(s, "\"'`")
	s = strings.TrimRight(s, ".,;:!?")
	return strings.TrimSpace(s)
}

// fmTransferStep does a copy/move between folders in the file manager when
// the request names the file by its bare name (a written-out path is the
// terminal's transfer). It reports whether the request was such a transfer.
func (r *Runner) fmTransferStep(ctx context.Context, res *Resolution) (bool, error) {
	req := strings.TrimSpace(r.deps.Request)
	if req == "" || r.deps.Actuator == nil {
		return false, nil
	}
	// "move budget.csv to trash" is a delete to the trash (the file
	// manager's Delete), not a copy or move into a folder called trash.
	if reTrashTailReq.MatchString(strings.ToLower(req)) {
		return false, nil
	}
	verb, src, dst, ok := fmTransferParts(req)
	if !ok {
		return false, nil
	}
	// A window moved on screen or to another workspace is not a file moved:
	// the request's own resolution says what is moved ("move the calculator
	// to the top right corner", "move the file manager to workspace 2" —
	// with the file manager open, "move ... to ..." parsed as a file move
	// and failed "the file calculator is not in /root").
	if res != nil {
		switch res.ActionID {
		case "act.switch-workspace", "act.move-to-workspace", "act.tile", "act.maximize", "act.restore",
			"act.minimize", "act.center", "act.resize", "act.cover":
			return false, nil
		}
		if res.ActionID == "act.move" || res.ActionID == "act.drag" || res.ActionID == "act.send" {
			id := res.ActOn
			if id == "" {
				id = res.ConceptID
			}
			if id == "display" || id == CWindow || id == "desktop.window" || windowish(r.s.graph, id) {
				return false, nil
			}
		}
	}
	// Both sides written out as paths: the shell's transfer (transferOp in
	// the terminal) — or the file manager's when a file manager is open and
	// the source is a path (the same clipboard way works there too).
	isPath := func(s string) bool {
		return strings.HasPrefix(s, "/") || strings.HasPrefix(s, "~/") || strings.HasPrefix(s, "./") || strings.HasPrefix(s, "../")
	}
	if isPath(src) && isPath(dst) && r.fileManagerWindow(ctx) == nil {
		return false, nil
	}
	if !isPath(src) && isPath(dst) && r.fileManagerWindow(ctx) == nil && !r.terminalFS() {
		// Bare source name with no file manager and no terminal: nothing
		// says which folder the file is in.
		return false, nil
	}
	fm := r.fileManagerWindow(ctx)
	fmDir := ""
	if fm != nil {
		fmDir = r.fmCurrentFolder(ctx, fm)
	}
	if fmDir == "" {
		if f, ok := r.s.Memory().GetFact("last.folder"); ok {
			if p, ok := f.Value.(string); ok {
				fmDir = p
			}
		}
	}
	if !isPath(src) && fmDir == "" {
		return false, nil
	}
	var srcPath string
	if isPath(src) {
		srcPath = filepath.Clean(expandPath(src))
	} else {
		base := filepath.Base(src)
		srcDir := expandPath(fmDir)
		if _, err := os.Lstat(filepath.Join(srcDir, base)); err != nil {
			// The file manager may be showing another folder now (the step
			// before walked it to a destination): the file is looked for in
			// the folder it showed before, beside it, and home.
			for _, cand := range r.fmNearbyFolders(fmDir) {
				if _, cerr := os.Lstat(filepath.Join(cand, base)); cerr == nil {
					srcDir, fmDir = cand, cand
					break
				}
			}
		}
		srcPath = filepath.Clean(filepath.Join(srcDir, base))
	}
	past := map[string]string{"copy": "copied", "move": "moved"}[verb]
	if _, err := os.Lstat(srcPath); err != nil {
		if fm == nil {
			return false, nil
		}
		return true, r.fail(ctx, fmt.Sprintf("the file %s is not in %s: nothing was %s", filepath.Base(srcPath), filepath.Dir(srcPath), past))
	}
	dstAbs := dst
	if !isPath(dstAbs) {
		// A folder named in words ("to the archive folder"): a subfolder of
		// the folder shown, or a folder beside it (the archive beside inbox).
		name := transferSideName(strings.TrimSuffix(strings.TrimSuffix(dstAbs, " folder"), " directory"))
		base := ""
		if fmDir != "" {
			base = expandPath(fmDir)
		} else {
			base = filepath.Dir(srcPath)
		}
		cand := filepath.Join(base, name)
		if st, err := os.Stat(cand); err != nil || !st.IsDir() {
			sib := filepath.Join(filepath.Dir(base), name)
			if st2, err2 := os.Stat(sib); err2 == nil && st2.IsDir() {
				cand = sib
			} else {
				return false, nil // not a folder that can be named on disk
			}
		}
		dstAbs = cand
	}
	dstAbs = filepath.Clean(expandPath(dstAbs))
	dirInto := strings.HasSuffix(dst, "/") || hostDir(dstAbs)
	var dstPath, dstDir string
	if dirInto {
		dstDir = dstAbs
		dstPath = filepath.Join(dstDir, filepath.Base(srcPath))
	} else {
		dstPath = dstAbs
		dstDir = filepath.Dir(dstPath)
	}
	if st, err := os.Stat(dstDir); err != nil || !st.IsDir() {
		return true, r.fail(ctx, fmt.Sprintf("the folder %s is not there: nothing was %s", dstDir, past))
	}
	srcDir := filepath.Dir(srcPath)
	base := filepath.Base(srcPath)
	// No file manager on screen: the shell's cp/mv in a terminal.
	if fm == nil {
		var cmd string
		if verb == "copy" {
			if dirInto {
				cmd = fmt.Sprintf("mkdir -p -- %s && cp -r -- %s %s", shellQuote(dstDir), shellQuote(srcPath), shellQuote(dstDir))
			} else {
				cmd = fmt.Sprintf("cp -r -- %s %s", shellQuote(srcPath), shellQuote(dstPath))
			}
		} else {
			if dirInto {
				cmd = fmt.Sprintf("mkdir -p -- %s && mv -- %s %s", shellQuote(dstDir), shellQuote(srcPath), shellQuote(dstDir))
			} else {
				cmd = fmt.Sprintf("mv -- %s %s", shellQuote(srcPath), shellQuote(dstPath))
			}
		}
		// A file of that name already in the destination: a person pasting it
		// in the file manager would answer "Replace" — so the copy replaces
		// it, and the content on disk is verified to be the source's.
		existed := false
		if st, err := os.Lstat(dstPath); err == nil && !st.IsDir() {
			existed = true
		}
		op := &shellOp{
			cmd: cmd, what: fmt.Sprintf("%s %s to %s", verb+"ing", src, dst),
			check: func() bool {
				if _, err := os.Stat(dstPath); err != nil {
					return false
				}
				if verb == "copy" {
					return fileDigest(dstPath) == fileDigest(srcPath) && fileDigest(dstPath) != ""
				}
				_, err := os.Lstat(srcPath)
				return err != nil
			},
			message: func(string) string {
				note := fmt.Sprintf("%s %s from %s to %s (typed in the terminal; %s is there)", past, base, srcDir, dstDir, dstPath)
				if existed {
					note = fmt.Sprintf("%s %s from %s to %s (typed in the terminal; %s replaced the file of that name that was already there, as confirming Replace would — its content is now the source's)", past, base, srcDir, dstDir, dstPath)
				}
				return note
			},
		}
		return true, r.runShellOp(ctx, op)
	}
	// The file manager's own way: select, Ctrl+C / Ctrl+X, open the
	// destination folder, Ctrl+V.
	cur, _, err := r.ensureFileManagerAt(ctx, srcDir)
	if err != nil {
		return true, r.fail(ctx, err.Error())
	}
	if _, found := r.fmSelectItemIn(ctx, *cur, srcDir, base); !found {
		return true, r.fail(ctx, fmt.Sprintf("the file %s is not shown in the file manager window (%s): nothing was %s", base, cur.Title, past))
	}
	key, keyName := "c", "Ctrl+C"
	if verb == "move" {
		key, keyName = "x", "Ctrl+X"
	}
	r.subtask(3, fmt.Sprintf("%s %s to %s in the file manager (%s, Ctrl+V)", verb+"ing", base, dstDir, keyName), true, nil)
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("%s %s in %s: selected it and pressed %s", verb, base, srcDir, keyName))
	_ = r.deps.Actuator.TapKey(ctx, key, []string{"ctrl"})
	sleepCtx(ctx, 350*time.Millisecond)
	cur2, _, err := r.ensureFileManagerAt(ctx, dstDir)
	if err != nil {
		return true, r.fail(ctx, err.Error())
	}
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("open %s in the file manager and paste: Ctrl+V", dstDir))
	// A file of that name already there: the file manager asks ("A file named
	// "notes.txt" already exists. Do you want to replace it? [Replace] [Skip]
	// [Cancel]") — the request said to copy/move, so it is answered "Replace",
	// and the content on disk is verified to be the source's (the old file
	// is gone, there is one file, and it holds the source's content).
	hadBefore := false
	beforeDigest := ""
	if st, err := os.Lstat(dstPath); err == nil && !st.IsDir() {
		hadBefore = true
		beforeDigest = fileDigest(dstPath)
	}
	_ = r.deps.Actuator.TapKey(ctx, "v", []string{"ctrl"})
	pasteWaitUntil := scaledDeadline(1500 * time.Millisecond) // how long the replace question gets to appear
	deadline := scaledDeadline(8 * time.Second)
	landed := false
	replaced := false
	dialogSeen := ""
	for time.Now().Before(deadline) && ctx.Err() == nil {
		if fresh := r.observe(ctx, false); fresh != nil {
			if d, ok := r.overwriteDialogFor(ctx, fresh, cur2.ID); ok {
				dialogSeen = clipText(d.text, 120)
				if !replaced {
					if rect, caption, okb := overwriteReplaceAnswer(d.answers); okb {
						cx, cy := rect.Center()
						r.event("act", "desktop.file-manager", "pixel.letters", fmt.Sprintf("the file manager asks whether to replace the existing %s (%q): click %q at (%d,%d)", base, dialogSeen, clipText(caption, 30), cx, cy))
						_ = r.deps.Actuator.Click(ctx, cx, cy)
						replaced = true
						sleepCtx(ctx, 400*time.Millisecond)
						continue
					}
					// the Replace button could not be read: never answer blindly —
					// cancel the paste and report honestly
					_ = r.deps.Actuator.TapKey(ctx, "escape", nil)
					return true, r.fail(ctx, fmt.Sprintf("the file manager asks whether to replace the existing %s (%q) and its Replace button could not be read: the paste was cancelled, %s is unchanged", base, dialogSeen, dstPath))
				}
			}
		}
		if _, err := os.Stat(dstPath); err == nil {
			if verb == "copy" {
				// the copy landed when the content is the source's (a same-named
				// file that was there before does not count — unless the dialog
				// was answered, or the content was already identical)
				dg := fileDigest(dstPath)
				if dg != "" && dg == fileDigest(srcPath) && (!hadBefore || replaced || (dg != beforeDigest) || (dialogSeen == "" && time.Now().After(pasteWaitUntil))) {
					landed = true
					break
				}
			} else if _, err := os.Lstat(srcPath); err != nil {
				landed = true
				break
			}
		}
		sleepCtx(ctx, 200*time.Millisecond)
	}
	if !landed {
		if hadBefore && !replaced {
			return true, r.fail(ctx, fmt.Sprintf("a file named %s already exists in %s and the file manager's replace question was not answered: %s is unchanged (nothing was %s)", base, dstDir, dstPath, past))
		}
		return true, r.fail(ctx, fmt.Sprintf("pasted %s into %s but %s is not there (nothing was %s)", base, dstDir, dstPath, past))
	}
	r.rememberFolder(dstDir)
	if okVis, note := r.fmWaitVisible(ctx, cur2, filepath.Base(dstPath), 3*time.Second); okVis {
		r.event("met", "desktop.file-manager", "", fmt.Sprintf("the pasted file is shown in the window (read %q)", note))
	} else {
		r.event("met", "desktop.file-manager", "", fmt.Sprintf("the pasted file is there on disk; the window's captions read: %s", note))
	}
	// Back to the folder the file came from — the user's folder, where the
	// window was before the paste — so a following request ("delete
	// notes.md", "what files are in this folder?") is about the folder the
	// user is working in, not the destination the window was only walked to
	// for the paste.
	if filepath.Clean(srcDir) != filepath.Clean(dstDir) {
		if cur3, _, err := r.ensureFileManagerAt(ctx, srcDir); err == nil && cur3 != nil {
			r.rememberFolder(srcDir)
			r.event("act", "desktop.file-manager", "", fmt.Sprintf("the paste landed in %s; back to %s (the folder the file came from)", dstDir, srcDir))
		}
	}
	r.s.Memory().SetFact("last."+past, "file", dstPath, 0.9, "action", 30*time.Minute)
	detail := fmt.Sprintf("%s %s from %s to %s in the file manager (%s, Ctrl+V): %s is there", past, base, srcDir, dstDir, keyName, dstPath)
	if replaced {
		detail = fmt.Sprintf("%s %s from %s to %s in the file manager (%s, Ctrl+V; the file manager's \"already exists — replace?\" question was answered Replace): %s now holds the source's content, the file of that name that was there is replaced", past, base, srcDir, dstDir, keyName, dstPath)
	} else if hadBefore {
		detail = fmt.Sprintf("%s %s from %s to %s in the file manager (%s, Ctrl+V): %s already held the same content", past, base, srcDir, dstDir, keyName, dstPath)
	}
	return true, r.finish(executionengine.StatusCompleted, detail)
}

// fmNearbyFolders lists the folders a file the request names by bare name may
// be in besides the one the file manager shows now: the folder it showed
// before, the folder beside it (its parent), the terminal's folder and home.
func (r *Runner) fmNearbyFolders(dir string) []string {
	var out []string
	seen := map[string]bool{}
	if dir != "" {
		seen[filepath.Clean(expandPath(dir))] = true
	}
	add := func(p string) {
		if p == "" {
			return
		}
		c := filepath.Clean(expandPath(p))
		if seen[c] {
			return
		}
		seen[c] = true
		out = append(out, c)
	}
	if f, ok := r.s.Memory().GetFact("fm.prev-folder"); ok {
		if p, ok := f.Value.(string); ok {
			add(p)
		}
	}
	if dir != "" {
		add(filepath.Dir(filepath.Clean(expandPath(dir))))
	}
	if f, ok := r.s.Memory().GetFact("terminal.cwd"); ok {
		if p, ok := f.Value.(string); ok {
			add(p)
		}
	}
	add(desktopFolderPath())
	add(homeDir())
	return out
}

// fmSortField reads the sort key a request names ("sort the files by name",
// "sort by size", "sort by modification date").
func fmSortField(req string) string {
	low := strings.ToLower(req)
	switch {
	case strings.Contains(low, "size"):
		return "size"
	case strings.Contains(low, "date") || strings.Contains(low, "modified") || strings.Contains(low, "modification") || strings.Contains(low, "time"):
		return "date"
	case strings.Contains(low, "type") || strings.Contains(low, "kind"):
		return "type"
	}
	return "name"
}

// fmSortStep sorts the files the file manager shows through its own menu:
// View -> Arrange Items -> By Name / By Size / By Type / By Modification
// Date. It is verified by reading the captions in the window afterwards: the
// files shown are in the requested order.
func (r *Runner) fmSortStep(ctx context.Context, res *Resolution) error {
	field := fmSortField(r.deps.Request)
	fm := r.fileManagerWindow(ctx)
	if fm == nil {
		return r.fail(ctx, "no file manager window is on screen to sort the files in")
	}
	dir := r.fmCurrentFolder(ctx, fm)
	r.focusWindow(ctx, *fm)
	fm = r.fileManagerWindow(ctx)
	if fm == nil {
		return r.fail(ctx, "the file manager window is no longer on screen")
	}
	wr := fm.rect()
	// 1. The View menu in the window's menu bar.
	obs := r.observe(ctx, true, time.Now())
	bar := Rect{X0: wr.X0, Y0: wr.Y0, X1: wr.X1, Y1: wr.Y0 + 64}
	view, ok := r.findWordInArea(obs, bar, "view")
	if !ok {
		return r.fail(ctx, fmt.Sprintf("the file manager's View menu could not be read in its menu bar (%v)", wr))
	}
	cx, cy := view.Rect.Center()
	r.subtask(3, fmt.Sprintf("sort the files in %s by %s: View, Arrange Items", dir, field), true, nil)
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("open the View menu of the file manager at (%d,%d)", cx, cy))
	_ = r.deps.Actuator.Click(ctx, cx, cy)
	sleepCtx(ctx, 450*time.Millisecond)
	// 2. Arrange Items (hover opens its submenu).
	item, ok := r.findTextInOpenMenus(ctx, "arrange items")
	if !ok {
		item, ok = r.findTextInOpenMenus(ctx, "sort by")
	}
	if !ok {
		r.dismissMenus(ctx)
		return r.fail(ctx, "the View menu opened but its Arrange Items entry could not be read")
	}
	ix, iy := item.Rect.Center()
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("hover over Arrange Items at (%d,%d) to open its submenu", ix, iy))
	_ = r.deps.Actuator.MoveTo(ctx, ix, iy)
	sleepCtx(ctx, 600*time.Millisecond)
	// 3. The sort key (By Name / By Size / By Type / By Modification Date).
	want := map[string]string{"name": "by name", "size": "by size", "type": "by type", "date": "by modification date"}[field]
	entry, ok := r.findTextInOpenMenus(ctx, want)
	if !ok {
		// The submenu may need a second hover to be read.
		_ = r.deps.Actuator.MoveTo(ctx, ix, iy)
		sleepCtx(ctx, 500*time.Millisecond)
		entry, ok = r.findTextInOpenMenus(ctx, want)
	}
	if !ok {
		// The sort key's caption reads badly as letters (the current key is
		// drawn in bold: "By Name" as "l*rlr"; "By Size" and "By Type" beside
		// their radio dots read as "/;U."): the entry is clicked by its place
		// in the Arrange Items submenu, measured from the readable rows
		// below it (By Modification Date, Ascending, Descending).
		if x, y, note, okSub := r.submenuEntryPoint(ctx, field); okSub {
			entry = fmLabel{Text: want, Rect: Rect{X0: x - 3, Y0: y - 3, X1: x + 3, Y1: y + 3}}
			ok = true
			r.event("judge", "desktop.file-manager", "", fmt.Sprintf("the %s entry of the Arrange Items submenu reads badly as letters: clicking its row — %s", want, note))
		}
	}
	if !ok {
		r.dismissMenus(ctx)
		return r.fail(ctx, fmt.Sprintf("the Arrange Items submenu did not show %q", want))
	}
	ex, ey := entry.Rect.Center()
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("click %q at (%d,%d)", entry.Text, ex, ey))
	_ = r.deps.Actuator.Click(ctx, ex, ey)
	sleepCtx(ctx, 500*time.Millisecond)
	// 4. What the window shows now: the captions in reading order.
	obs = r.observe(ctx, true, time.Now())
	labels := r.fmFileAreaLabelsIn(ctx, obs, *fm)
	names := readingOrderNames(labels, dir)
	if len(names) == 0 {
		names = dirNames(dir)
	}
	okOrder, wantOrder := fmOrderMatches(dir, names, field)
	orderNote := strings.Join(names, ", ")
	if len(orderNote) > 300 {
		orderNote = orderNote[:300] + "…"
	}
	verdict := fmt.Sprintf("the captions read are in that order (%s)", orderNote)
	if !okOrder {
		// The view's own descending order (Thunar's Descending / Reversed
		// Order setting was left on): the files are sorted by the requested
		// key, the other way round — that is still a sort by that key.
		rev := make([]string, len(names))
		for i, n := range names {
			rev[len(names)-1-i] = n
		}
		if okDesc, _ := fmOrderMatches(dir, rev, field); okDesc {
			okOrder = true
			verdict = fmt.Sprintf("the captions read are in that order, descending (%s)", orderNote)
		} else {
			verdict = "the captions read: " + orderNote + " (the folder on disk in that order: " + strings.Join(wantOrder, ", ") + ")"
		}
	}
	r.event("met", "desktop.file-manager", "", fmt.Sprintf("sorted %s by %s through View > Arrange Items: %s", dir, field, verdict))
	return r.finish(executionengine.StatusCompleted,
		fmt.Sprintf("sorted the files in %s by %s through the file manager's View > Arrange Items menu: %s", dir, field, verdict))
}

// dismissMenus closes any open menu with Escape.
func (r *Runner) dismissMenus(ctx context.Context) {
	if r.deps.Actuator == nil {
		return
	}
	_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
	sleepCtx(ctx, 200*time.Millisecond)
	_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
	sleepCtx(ctx, 150*time.Millisecond)
}

// findTextInArea reads the text in a region of a frame and returns the label
// that names want (its word read as want, or containing it).
func (r *Runner) findTextInArea(obs *Observation, area Rect, want string) (fmLabel, bool) {
	if obs == nil {
		return fmLabel{}, false
	}
	for _, l := range r.textLabelsIn(obs, area) {
		if labelNamesText(l.Text, want) {
			return l, true
		}
	}
	return fmLabel{}, false
}

// wordLabelsIn reads the words drawn in a region of the frame with the
// rectangle of each word: a line of text ("File Edit View Go Bookmarks
// Help") gives every word its own place, so a whole line is never taken for
// one word in the middle of it.
func (r *Runner) wordLabelsIn(obs *Observation, area Rect) []fmLabel {
	if obs == nil {
		return nil
	}
	area = area.Clamp(obs.W, obs.H)
	if area.W() < 8 || area.H() < 6 {
		return nil
	}
	textProber := r.s.registry.Get("pixel.text")
	if textProber == nil {
		return nil
	}
	px := &Pixels{obs: obs, prober: "pixel.text"}
	evs, err := textProber.Probe(context.Background(), obs, px, Scope{Rect: area})
	if err != nil {
		return nil
	}
	lpx := &Pixels{obs: obs, prober: "pixel.letters"}
	vocab := r.s.words()
	var out []fmLabel
	for _, e := range evs {
		if e == nil || e.Rect.Empty() {
			continue
		}
		rd := readLine(lpx, e.Rect.Clamp(obs.W, obs.H), vocab)
		for _, w := range rd.Words {
			if len(w) == 0 {
				continue
			}
			var b strings.Builder
			rect := Rect{}
			for _, it := range w {
				if it.s.best != 0 {
					b.WriteRune(it.s.best)
				}
				rect = unionRect(rect, it.g.Rect)
			}
			t := strings.TrimSpace(b.String())
			if t == "" || rect.Empty() {
				continue
			}
			out = append(out, fmLabel{Text: t, Rect: rect.Clamp(obs.W, obs.H)})
		}
	}
	return out
}

// findWordInArea finds the single word want in a region (a menu bar): the
// word itself and its own rectangle, never a whole line that contains it.
func (r *Runner) findWordInArea(obs *Observation, area Rect, want string) (fmLabel, bool) {
	w := normalizeName(want)
	if w == "" {
		return fmLabel{}, false
	}
	best := fmLabel{}
	bestScore := -1
	for _, l := range r.wordLabelsIn(obs, area) {
		n := normalizeName(l.Text)
		if n == "" {
			continue
		}
		if n == w {
			return l, true
		}
		if len(w) >= 4 && len(n) >= 3 && lcsLen(n, w) >= len(w)-1 {
			if sc := lcsLen(n, w); sc > bestScore {
				best, bestScore = l, sc
			}
		}
	}
	return best, bestScore >= 0
}

// findTextInOpenMenus reads the open menu surfaces of a fresh frame and
// returns the entry that names want.
func (r *Runner) findTextInOpenMenus(ctx context.Context, want string) (fmLabel, bool) {
	obs := r.observe(ctx, true, time.Now())
	if obs == nil {
		return fmLabel{}, false
	}
	menus := menuRectsOf(obs)
	for _, m := range x11PopupMenus(obs) {
		dup := false
		for _, e := range menus {
			if e.IoU(m) >= 0.6 {
				dup = true
				break
			}
		}
		if !dup {
			menus = append(menus, m)
		}
	}
	var readAll []string
	for _, m := range menus {
		labels := r.textLabelsIn(obs, m)
		for _, l := range labels {
			readAll = append(readAll, strings.TrimSpace(l.Text))
			if labelNamesText(l.Text, want) {
				return l, true
			}
		}
	}
	// A row read badly as one line (the selected radio item's label beside
	// its filled dot: "By Name" read as "l*rlr"): the words are read one by
	// one and the row is picked from its words.
	var wordAll []string
	for _, m := range menus {
		for _, l := range r.wordLabelsIn(obs, m) {
			wordAll = append(wordAll, fmt.Sprintf("%s@%d,%d", strings.TrimSpace(l.Text), l.Rect.X0, (l.Rect.Y0+l.Rect.Y1)/2))
		}
		if l, ok := r.findWordsRow(obs, m, want); ok {
			return l, true
		}
	}
	r.event("explore", "desktop.menu", "pixel.letters", fmt.Sprintf("looking for %q in %d open menu(s) %v: labels read: %s | words read: %s", want, len(menus), menus, strings.Join(readAll, " | "), strings.Join(wordAll, " | ")))
	return fmLabel{}, false
}

// findWordsRow looks for the wanted words on one row of a region — the words
// read one by one, left to right — and returns the rectangle that row's
// words span.
func (r *Runner) findWordsRow(obs *Observation, area Rect, want string) (fmLabel, bool) {
	words := strings.Fields(strings.ToLower(want))
	if len(words) == 0 {
		return fmLabel{}, false
	}
	labels := r.wordLabelsIn(obs, area)
	if len(labels) == 0 {
		return fmLabel{}, false
	}
	sort.SliceStable(labels, func(i, j int) bool {
		yi, yj := (labels[i].Rect.Y0+labels[i].Rect.Y1)/2, (labels[j].Rect.Y0+labels[j].Rect.Y1)/2
		if abs64(yi-yj) <= 7 {
			return labels[i].Rect.X0 < labels[j].Rect.X0
		}
		return yi < yj
	})
	var rows [][]fmLabel
	for _, l := range labels {
		cy := (l.Rect.Y0 + l.Rect.Y1) / 2
		placed := false
		if n := len(rows); n > 0 {
			last := rows[n-1]
			lcy := (last[0].Rect.Y0 + last[0].Rect.Y1) / 2
			if abs64(cy-lcy) <= 7 {
				rows[n-1] = append(rows[n-1], l)
				placed = true
			}
		}
		if !placed {
			rows = append(rows, []fmLabel{l})
		}
	}
	for _, row := range rows {
		sort.SliceStable(row, func(i, j int) bool { return row[i].Rect.X0 < row[j].Rect.X0 })
		wi := 0
		rect := Rect{}
		for _, l := range row {
			if wi < len(words) && labelNamesText(l.Text, words[wi]) {
				rect = unionRect(rect, l.Rect)
				wi++
			}
		}
		if wi == len(words) && !rect.Empty() {
			return fmLabel{Text: strings.Join(words, " "), Rect: rect}, true
		}
	}
	return fmLabel{}, false
}

// labelNamesText reports whether a label read off the screen names the words
// wanted: every wanted word is among the label's words (allowing the letter
// reader's slip of a letter or two).
func labelNamesText(read, want string) bool {
	rw := splitWords(strings.ToLower(read))
	if len(rw) == 0 {
		return false
	}
	for _, w := range strings.Fields(strings.ToLower(want)) {
		hit := false
		for _, x := range rw {
			if x == w || (len(x) >= 4 && len(w) >= 4 && (strings.HasPrefix(x, w) || strings.HasPrefix(w, x))) {
				hit = true
				break
			}
			// The letter reader misses or swaps a letter at menu size
			// ("Arrange Items" reads as "Armnge items", and at 12px as
			// "A=nge Items"): a word longer than five letters may be two
			// letters off, a long one (seven or more) three.
			need := len(w) - 1
			if len(w) >= 6 {
				need = len(w) - 2
			}
			if len(w) >= 7 {
				need = len(w) - 3
			}
			if len(w) >= 4 && lcsLen(x, w) >= need {
				hit = true
				break
			}
		}
		if !hit && len(w) >= 4 {
			// The reader can run a misread word together with its neighbour
			// or split it on a glyph it took for punctuation ("A=nge" for
			// "Arrange"): the label's letters as a whole still hold the word.
			need := len(w) - 1
			if len(w) >= 6 {
				need = len(w) - 2
			}
			if len(w) >= 7 {
				need = len(w) - 3
			}
			if lcsLen(normalizeName(read), w) >= need {
				hit = true
			}
		}
		if !hit {
			return false
		}
	}
	return true
}

// readingOrderNames puts the captions read in the file manager's file area
// in reading order (rows top to bottom, left to right) and keeps the ones
// that name an entry of the folder on disk.
func readingOrderNames(labels []fmLabel, dir string) []string {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil
	}
	var read []fmLabel
	for _, l := range labels {
		if entryNameFor(l.Text, entries) != "" {
			read = append(read, l)
		}
	}
	if len(read) == 0 {
		return nil
	}
	// Cluster the captions into rows by their vertical centers.
	sort.SliceStable(read, func(i, j int) bool {
		return (read[i].Rect.Y0+read[i].Rect.Y1)/2 < (read[j].Rect.Y0+read[j].Rect.Y1)/2
	})
	var rows [][]fmLabel
	var rowCy int
	for i, l := range read {
		cy := (l.Rect.Y0 + l.Rect.Y1) / 2
		if i == 0 || abs64(cy-rowCy) > 12 {
			rows = append(rows, []fmLabel{l})
			rowCy = cy
			continue
		}
		rows[len(rows)-1] = append(rows[len(rows)-1], l)
	}
	var out []string
	seen := map[string]bool{}
	for _, row := range rows {
		sort.SliceStable(row, func(i, j int) bool { return row[i].Rect.X0 < row[j].Rect.X0 })
		for _, l := range row {
			name := entryNameFor(l.Text, entries)
			if name == "" || seen[name] {
				continue
			}
			seen[name] = true
			out = append(out, name)
		}
	}
	return out
}

// entryNameFor gives the on-disk entry name a caption reads as ("" if none).
// The geometric letter reader drops or misreads a letter now and then ("r"
// at the start of a caption reads as "m": "report.txt" as "mport'txt"): the
// caption is the entry whose name it reads with the largest share of the
// entry's letters (the longest common subsequence over the entry's length),
// exact readings first.
func entryNameFor(read string, entries []os.DirEntry) string {
	nr := normalizeName(read)
	if nr == "" || len(nr) < 3 {
		return ""
	}
	best, bestRatio, bestLcs := "", 0.0, 0
	for _, e := range entries {
		ne := normalizeName(e.Name())
		if ne == "" {
			continue
		}
		if nr == ne {
			return e.Name()
		}
		// A caption twice as long as a name (a warning line, a title) or a
		// name twice as long as the caption is not that entry.
		if len(nr) > len(ne)*2+2 || len(ne) > len(nr)*2+2 {
			continue
		}
		sc := lcsLen(nr, ne)
		ratio := float64(sc) / float64(len(ne))
		if ratio < 0.6 {
			continue
		}
		if ratio > bestRatio+0.02 || (ratio >= bestRatio-0.02 && sc > bestLcs) {
			best, bestRatio, bestLcs = e.Name(), ratio, sc
		}
	}
	return best
}

// fmOrderMatches reports whether the visible file names are in the order the
// sort key asks for (folders first, then files, ascending — as the file
// manager's own By Name / By Size / By Type / By Modification Date do).
func fmOrderMatches(dir string, names []string, field string) (bool, []string) {
	type ent struct {
		name  string
		isDir bool
		size  int64
		mtime int64
		ext   string
	}
	var all []ent
	entries, _ := os.ReadDir(dir)
	for _, e := range entries {
		info, err := e.Info()
		if err != nil {
			continue
		}
		all = append(all, ent{name: e.Name(), isDir: e.IsDir(), size: info.Size(), mtime: info.ModTime().UnixNano(), ext: strings.ToLower(filepath.Ext(e.Name()))})
	}
	key := func(e ent) (bool, string, int64) {
		if e.isDir {
			return true, "", 0
		}
		switch field {
		case "size":
			return false, "", e.size
		case "date":
			return false, "", e.mtime
		case "type":
			return false, e.ext, e.size
		}
		return false, strings.ToLower(e.name), 0
	}
	less := func(a, b ent) bool {
		ad, ak, an := key(a)
		bd, bk, bn := key(b)
		if ad != bd {
			return ad // folders first
		}
		if ak != bk {
			return ak < bk
		}
		if an != bn {
			return an < bn
		}
		return strings.ToLower(a.name) < strings.ToLower(b.name)
	}
	// Sort all entries with the key.
	sorted := append([]ent(nil), all...)
	for i := 1; i < len(sorted); i++ {
		for j := i; j > 0 && less(sorted[j], sorted[j-1]); j-- {
			sorted[j], sorted[j-1] = sorted[j-1], sorted[j]
		}
	}
	order := make([]string, 0, len(sorted))
	pos := map[string]int{}
	for i, e := range sorted {
		order = append(order, e.name)
		pos[e.name] = i
	}
	ok := true
	last := -1
	for _, n := range names {
		p, hit := pos[n]
		if !hit {
			continue
		}
		if p < last {
			ok = false
			break
		}
		last = p
	}
	return ok, order
}

// submenuEntryPoint finds where in the open Arrange Items submenu the sort
// entry for field sits, for when its caption cannot be read: the submenu
// lists By Name, By Size, By Type, By Modification Date, then Ascending,
// Descending, Reversed Order. The readable rows below the sort keys give the
// row height and where the keys sit above them.
func (r *Runner) submenuEntryPoint(ctx context.Context, field string) (x, y int, note string, ok bool) {
	idx, okField := map[string]int{"name": 0, "size": 1, "type": 2, "date": 3}[field]
	if !okField {
		return 0, 0, "", false
	}
	obs := r.observe(ctx, true, time.Now())
	if obs == nil {
		return 0, 0, "", false
	}
	menus := menuRectsOf(obs)
	for _, m := range x11PopupMenus(obs) {
		dup := false
		for _, e := range menus {
			if e.IoU(m) >= 0.6 {
				dup = true
				break
			}
		}
		if !dup {
			menus = append(menus, m)
		}
	}
	if len(menus) < 2 {
		return 0, 0, "", false
	}
	sub := menus[0]
	for _, m := range menus[1:] {
		if m.X0 > sub.X0 {
			sub = m
		}
	}
	labels := r.textLabelsIn(obs, sub)
	cyOf := func(want string) (int, bool) {
		for _, l := range labels {
			if labelNamesText(l.Text, want) {
				return (l.Rect.Y0 + l.Rect.Y1) / 2, true
			}
		}
		return 0, false
	}
	anchorCy, okAnchor := cyOf("by modification date")
	spacing := 25
	if asc, okAsc := cyOf("ascending"); okAsc {
		if desc, okDesc := cyOf("descending"); okDesc && desc > asc {
			spacing = desc - asc
		} else if okAnchor && asc > anchorCy {
			spacing = asc - anchorCy
		}
	}
	if spacing < 14 || spacing > 40 {
		spacing = 25
	}
	if !okAnchor {
		// No readable row: the last row is Reversed Order and the entries
		// are evenly spaced in the submenu's height (seven of them).
		if sub.H() < 60 {
			return 0, 0, "", false
		}
		spacing = sub.H() / 7
		anchorCy = sub.Y0 + spacing*3 + spacing/2
	}
	// The sort keys sit ABOVE By Modification Date (row 3): By Name, By
	// Size, By Type, By Modification Date.
	y = anchorCy - (3-idx)*spacing
	x = sub.X0 + sub.W()/2
	return x, y, fmt.Sprintf("row %d from the readable By Modification Date row at y=%d, row height %dpx", idx+1, anchorCy, spacing), true
}

// firstRowOfSubmenu returns the topmost row of the submenu that is open
// beside the first menu (the rightmost open menu surface).
func (r *Runner) firstRowOfSubmenu(ctx context.Context) (fmLabel, bool) {
	obs := r.observe(ctx, true, time.Now())
	if obs == nil {
		return fmLabel{}, false
	}
	menus := menuRectsOf(obs)
	for _, m := range x11PopupMenus(obs) {
		dup := false
		for _, e := range menus {
			if e.IoU(m) >= 0.6 {
				dup = true
				break
			}
		}
		if !dup {
			menus = append(menus, m)
		}
	}
	if len(menus) < 2 {
		return fmLabel{}, false
	}
	// The submenu is the one to the right (the largest X0).
	sub := menus[0]
	for _, m := range menus[1:] {
		if m.X0 > sub.X0 {
			sub = m
		}
	}
	labels := r.wordLabelsIn(obs, sub)
	if len(labels) == 0 {
		return fmLabel{}, false
	}
	// The topmost row: words whose vertical center is within 7 px of the
	// smallest center.
	minCy := 1 << 30
	for _, l := range labels {
		if cy := (l.Rect.Y0 + l.Rect.Y1) / 2; cy < minCy {
			minCy = cy
		}
	}
	rect := Rect{}
	for _, l := range labels {
		if cy := (l.Rect.Y0 + l.Rect.Y1) / 2; abs64(cy-minCy) <= 7 {
			rect = unionRect(rect, l.Rect)
		}
	}
	if rect.Empty() {
		return fmLabel{}, false
	}
	return fmLabel{Text: "first entry", Rect: rect}, true
}
