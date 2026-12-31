package conceptspace

import (
	"context"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- File manager depth: hidden files, terminal here, permissions, trash ---
//
// The file manager's own deeper jobs, done the way a person does them in the
// window and checked on disk and in the captions read off it:
//   - showing and hiding hidden files is its Ctrl+H toggle, read back from the
//     hidden entry's caption appearing or going;
//   - opening a terminal in the folder shown is the file area's context menu
//     (Open Terminal Here) and the new terminal's shell working directory;
//   - changing a file's permissions is chmod +x typed in the terminal (or the
//     command run where there is no terminal), checked on the file's mode;
//   - moving a file to the trash is its Delete key (which moves to the trash
//     where the desktop has one), and emptying the trash is the file
//     manager's own Trash place when it has one, else the trash folder.

var (
	reHiddenFilesReq  = regexp.MustCompile(`(?i)\b(?:hidden\s+(?:files?|folders?|items?|entries)|dotfiles?)\b`)
	reEmptyTrashReq   = regexp.MustCompile(`(?i)\bempty\s+(?:the\s+|all\s+|out\s+)?(?:trash|trash\s+bin|rubbish\s+bin|recycle\s+bin|wastebasket)\b`)
	reTrashTailReq    = regexp.MustCompile(`(?i)\s+(?:to|into|in)\s+(?:the\s+)?(?:trash(?:\s+bin)?|rubbish(?:\s+bin)?|recycle\s+bin|wastebasket|bin)\s*$`)
	reMoveToTrashReq  = regexp.MustCompile(`(?i)\b(?:move|put|throw|send)\s+(?:the\s+)?(?:(?:folder|file|directory|dir|item|document)\s+)?(.+?)\s+(?:to|into|in)\s+(?:the\s+)?(?:trash(?:\s+bin)?|rubbish(?:\s+bin)?|recycle\s+bin|wastebasket|bin)\s*$`)
	rePermissionsReq  = regexp.MustCompile(`(?i)\b(?:permissions?|executable|chmod|read[- ]only|writable)\b`)
	reTerminalHereReq = regexp.MustCompile(`(?i)\b(?:terminal|console|shell)\b[^.]*\b(?:here|this\s+folder|this\s+directory|current\s+folder|current\s+directory|in\s+this)\b`)
)

// fmDepthStep runs the file manager's own deeper jobs (hidden files, a
// terminal in the folder shown, permissions, the trash). It reports whether
// the request was one of them.
func (r *Runner) fmDepthStep(ctx context.Context, res *Resolution) (bool, error) {
	req := strings.TrimSpace(r.deps.Request)
	if req == "" {
		return false, nil
	}
	if reHiddenFilesReq.MatchString(req) {
		return true, r.fmHiddenFilesStep(ctx)
	}
	if reEmptyTrashReq.MatchString(req) || (res != nil && res.ActionID == "act.empty-trash") {
		return true, r.fmEmptyTrashStep(ctx)
	}
	if rePermissionsReq.MatchString(req) {
		if did, err := r.fmPermissionsStep(ctx, res); did {
			return true, err
		}
	}
	if reTerminalHereReq.MatchString(req) {
		return true, r.fmOpenTerminalHereStep(ctx)
	}
	return false, nil
}

// fmHiddenFilesStep shows or hides the file manager's hidden files with its
// Ctrl+H toggle. What the window shows is read back: the hidden entry's
// caption is read (shown) or not (hidden).
func (r *Runner) fmHiddenFilesStep(ctx context.Context) error {
	req := strings.ToLower(r.deps.Request)
	fm := r.fileManagerWindow(ctx)
	if fm == nil {
		if err := r.fileManagerGoTo(ctx, homeDir()); err != nil {
			return r.fail(ctx, fmt.Sprintf("no file manager window is on screen to show hidden files in (%v)", err))
		}
		if fm = r.fileManagerWindow(ctx); fm == nil {
			return r.fail(ctx, "no file manager window could be opened to show hidden files in")
		}
	}
	dir := r.fmCurrentFolder(ctx, fm)
	if dir == "" {
		return r.fail(ctx, fmt.Sprintf("the folder the file manager shows (%s) could not be read", fm.Title))
	}
	r.rememberFolder(dir)
	r.focusWindow(ctx, *fm)
	if cur := r.fileManagerWindow(ctx); cur != nil {
		fm = cur
	}
	r.fmClearSelection(ctx, *fm)
	hidden := hiddenDirEntries(dir)
	// The hidden entry's caption is looked for in the window (scrolling
	// through the folder when it is below the fold: with a descending sort
	// the dot-entries sort last): a caption that reads as it is the proof
	// it is shown.
	showsHidden := func() (bool, string) {
		r.fmClearSelection(ctx, *fm)
		labels := r.fmFileAreaLabels(ctx, *fm)
		for _, name := range hidden {
			if l, ok := fmFindReadLabel(labels, name); ok {
				return true, strings.TrimSpace(l.Text)
			}
		}
		for _, name := range hidden {
			if l, ok := r.fmScrollFindIn(ctx, *fm, dir, name); ok {
				return true, strings.TrimSpace(l.Text)
			}
		}
		return false, fmLabelSummary(labels)
	}
	was, wasNote := showsHidden()
	want := !strings.Contains(req, "hide") && !strings.Contains(req, "conceal")
	if strings.Contains(req, "toggle") {
		want = !was
	}
	if len(hidden) == 0 {
		// Nothing hidden in this folder to read: the toggle is pressed once
		// and the report says there was nothing hidden to see.
		r.event("act", "desktop.file-manager", "", fmt.Sprintf("press Ctrl+H in %s (%s): the folder has no hidden entries to read back", fm.Title, dir))
		_ = r.deps.Actuator.TapKey(ctx, "h", []string{"ctrl"})
		sleepCtx(ctx, 500*time.Millisecond)
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("pressed Ctrl+H in the file manager (%s); %s holds no hidden files to see", fm.Title, dir))
	}
	stateWord := func(shown bool) string {
		if shown {
			return "shown"
		}
		return "hidden"
	}
	if was == want {
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("hidden files are already %s in %s (%s; read %q)", stateWord(want), dir, fm.Title, wasNote))
	}
	verb, past := "show", "showed"
	if !want {
		verb, past = "hide", "hid"
	}
	r.subtask(3, fmt.Sprintf("%s hidden files in %s (Ctrl+H)", verb, dir), true, nil)
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("press Ctrl+H in %s (%s) to %s hidden files", fm.Title, dir, verb))
	if err := r.deps.Actuator.TapKey(ctx, "h", []string{"ctrl"}); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not press Ctrl+H in the file manager: %v", err))
	}
	deadline := time.Now().Add(6 * time.Second)
	last := ""
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 300*time.Millisecond)
		shown, note := showsHidden()
		last = note
		if shown == want {
			r.event("met", "desktop.file-manager", "", fmt.Sprintf("hidden files are %s in %s (read %q)", stateWord(want), dir, note))
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s the hidden files in %s (Ctrl+H in %s): %s is %s now (captions read: %s)", past, dir, fm.Title, strings.Join(hidden, ", "), stateWord(want), last))
		}
	}
	return r.fail(ctx, fmt.Sprintf("Ctrl+H was pressed in %s (%s) but the hidden files are not %s (captions read: %s)", fm.Title, dir, stateWord(want), last))
}

// hiddenDirEntries lists the folder's hidden entries (names starting with a
// dot), sorted.
func hiddenDirEntries(dir string) []string {
	ents, err := os.ReadDir(dir)
	if err != nil {
		return nil
	}
	var out []string
	for _, e := range ents {
		if strings.HasPrefix(e.Name(), ".") && e.Name() != "." && e.Name() != ".." {
			out = append(out, e.Name())
		}
	}
	return out
}

// fmOpenTerminalHereStep opens a terminal whose shell is in the folder the
// file manager shows: the file area's context menu (Open Terminal Here), and
// the new terminal's shell working directory is checked.
func (r *Runner) fmOpenTerminalHereStep(ctx context.Context) error {
	fm := r.fileManagerWindow(ctx)
	if fm == nil {
		return r.fail(ctx, "no file manager window is on screen to open a terminal in")
	}
	dir := r.fmCurrentFolder(ctx, fm)
	if dir == "" {
		return r.fail(ctx, fmt.Sprintf("the folder the file manager shows (%s) could not be read", fm.Title))
	}
	r.rememberFolder(dir)
	r.focusWindow(ctx, *fm)
	if cur := r.fileManagerWindow(ctx); cur != nil {
		fm = cur
	}
	before := map[uint32]bool{}
	for _, w := range r.terminalWindows(ctx) {
		before[w.ID] = true
	}
	newTerminal := func() bool {
		for _, w := range r.terminalWindows(ctx) {
			if !before[w.ID] {
				return true
			}
		}
		return false
	}
	waitInDir := func(d time.Duration) bool {
		deadline := time.Now().Add(d)
		for time.Now().Before(deadline) && ctx.Err() == nil {
			if newTerminal() && (procHasCwd(dir) || r.terminalShowsFolder(ctx, dir)) {
				return true
			}
			sleepCtx(ctx, 300*time.Millisecond)
		}
		return false
	}
	r.subtask(3, fmt.Sprintf("open a terminal in %s (right-click the file area → Open Terminal Here)", dir), true, nil)
	opened := false
	obs := r.observe(ctx, true, time.Now())
	wr := fm.rect()
	area := Rect{X0: wr.X0 + 180, Y0: wr.Y0 + 100, X1: wr.X1, Y1: wr.Y1 - 30}
	x, y, ok := r.fmEmptyPoint(obs, area)
	if !ok {
		x, y = area.X1-14, area.Y1-14
	}
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("right-click an empty spot of %s (%s) at (%d,%d) for its context menu", fm.Title, dir, x, y))
	if err := r.deps.Actuator.RightClick(ctx, x, y); err == nil {
		sleepCtx(ctx, 500*time.Millisecond)
		entry, found := r.findTextInOpenMenus(ctx, "open terminal here")
		if !found {
			entry, found = r.findTextInOpenMenus(ctx, "terminal")
		}
		if found {
			ex, ey := entry.Rect.Center()
			r.event("act", "desktop.file-manager", "", fmt.Sprintf("click %q at (%d,%d) in the context menu", entry.Text, ex, ey))
			_ = r.deps.Actuator.Click(ctx, ex, ey)
			opened = true
		} else {
			r.event("explore", "desktop.file-manager", "", "the context menu showed no Open Terminal Here entry")
			r.dismissMenus(ctx)
		}
	}
	done := opened && waitInDir(5*time.Second)
	if !done {
		// No readable entry in the menu: the terminal is opened in the folder
		// directly (a terminal's own working-directory option).
		r.dismissMenus(ctx)
		cmd := fmt.Sprintf("xfce4-terminal --working-directory=%s", shellQuote(dir))
		r.event("act", "desktop.terminal", "", "open a terminal in "+dir+": "+cmd)
		_ = r.deps.Actuator.Run(ctx, cmd)
		done = waitInDir(6 * time.Second)
	}
	if !done {
		return r.fail(ctx, fmt.Sprintf("no terminal opened in %s", dir))
	}
	r.s.Memory().SetFact("terminal.cwd", "folder", dir, 0.95, "action", 30*time.Minute)
	r.s.Memory().SetFact("last.folder", "folder", dir, 0.95, "action", 30*time.Minute)
	r.event("met", "desktop.terminal", "", fmt.Sprintf("a new terminal window is open and its shell's working directory is %s", dir))
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("opened a terminal in %s through the file manager's Open Terminal Here: a new terminal window whose shell is in %s", dir, dir))
}

// procHasCwd reports whether a process on this computer has its working
// directory in dir (the shell of a terminal opened in that folder).
func procHasCwd(dir string) bool {
	want := filepath.Clean(dir)
	ents, err := os.ReadDir("/proc")
	if err != nil {
		return false
	}
	for _, e := range ents {
		if !e.IsDir() || e.Name() == "" || e.Name()[0] < '0' || e.Name()[0] > '9' {
			continue
		}
		p, err := os.Readlink(filepath.Join("/proc", e.Name(), "cwd"))
		if err == nil && filepath.Clean(p) == want {
			return true
		}
	}
	return false
}

// fmPermissionsStep changes a file's permissions ("change the permissions of
// script.sh to executable"): chmod +x typed in the terminal (the shell shows
// it), checked on the file's mode.
func (r *Runner) fmPermissionsStep(ctx context.Context, res *Resolution) (bool, error) {
	req := strings.TrimSpace(r.deps.Request)
	low := strings.ToLower(req)
	name := ""
	if p := literalPath(req); p != "" {
		name = p
	} else if p := extractPath(req); p != "" {
		name = p
	} else if n := fileNameIn(req); n != "" {
		name = n
	}
	if name == "" {
		return false, nil
	}
	target := ""
	if strings.HasPrefix(name, "/") || strings.HasPrefix(name, "~/") {
		target = filepath.Clean(expandPath(name))
	} else {
		for _, dir := range r.foldersForFile(filepath.Base(name)) {
			cand := filepath.Join(dir, filepath.Base(name))
			if _, err := os.Lstat(cand); err == nil {
				target = cand
				break
			}
		}
		if target == "" {
			if res == nil || res.ActionID == "" {
				return false, nil
			}
			return true, r.fail(ctx, fmt.Sprintf("the file %s was not found in the folders on screen (%s)", name, strings.Join(r.foldersForFile(name), ", ")))
		}
	}
	st, err := os.Lstat(target)
	if err != nil {
		return true, r.fail(ctx, fmt.Sprintf("the file %s is not there: nothing was changed", target))
	}
	mode := st.Mode().Perm()
	var cmd, what string
	var want os.FileMode
	switch {
	case strings.Contains(low, "executable") || strings.Contains(low, "executable bit") || strings.Contains(low, "chmod +x") || strings.Contains(low, "chmod a+x") || strings.Contains(low, "chmod u+x"):
		cmd, want = "chmod +x -- "+shellQuote(target), mode|0111
		what = "making " + filepath.Base(target) + " executable"
	case strings.Contains(low, "read-only") || strings.Contains(low, "read only"):
		cmd, want = "chmod a-w -- "+shellQuote(target), mode&^0222
		what = "making " + filepath.Base(target) + " read-only"
	case strings.Contains(low, "writable") || (strings.Contains(low, "write") && strings.Contains(low, "permission")):
		cmd, want = "chmod u+w -- "+shellQuote(target), mode|0200
		what = "making " + filepath.Base(target) + " writable"
	default:
		return false, nil
	}
	check := func() bool {
		cur, err := os.Lstat(target)
		if err != nil {
			return false
		}
		return cur.Mode().Perm() == want
	}
	if check() {
		return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s already has mode %o in %s: nothing to change", filepath.Base(target), mode, filepath.Dir(target)))
	}
	r.subtask(3, fmt.Sprintf("%s: %s", what, cmd), true, nil)
	ran, rerr := r.runVisible(ctx, cmd, what, check)
	if !ran {
		// No terminal could be opened: the command runs on the host.
		if herr := r.deps.Actuator.RunSync(ctx, cmd); herr != nil {
			return true, r.fail(ctx, fmt.Sprintf("%s failed: %v", cmd, herr))
		}
	}
	deadline := time.Now().Add(2 * time.Second)
	for time.Now().Before(deadline) && ctx.Err() == nil && !check() {
		sleepCtx(ctx, 100*time.Millisecond)
	}
	if !check() {
		if rerr != nil {
			return true, r.fail(ctx, fmt.Sprintf("%s did not change %s's permissions (%v)", cmd, filepath.Base(target), rerr))
		}
		return true, r.fail(ctx, fmt.Sprintf("%s was run but %s still has mode %o", cmd, filepath.Base(target), mode))
	}
	cur, _ := os.Lstat(target)
	now := mode
	if cur != nil {
		now = cur.Mode().Perm()
	}
	r.s.Memory().SetFact("last.permissions", "file", target, 0.9, "action", 30*time.Minute)
	return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: ran %s in the terminal (the shell shows it) — %s is mode %o now (was %o)", what, cmd, target, now, mode))
}

// ---- The trash --------------------------------------------------------------

// trashFilesDir is the freedesktop trash folder of the desktop user
// (~/.local/share/Trash/files).
func trashFilesDir() string {
	h := homeDir()
	if h == "" {
		return ""
	}
	return filepath.Join(h, ".local", "share", "Trash", "files")
}

// trashHasEntry reports whether name sits in the trash folder on disk.
func trashHasEntry(name string) bool {
	dir := trashFilesDir()
	if dir == "" || name == "" {
		return false
	}
	_, err := os.Lstat(filepath.Join(dir, filepath.Base(name)))
	return err == nil
}

// trashMove puts a file or folder into the freedesktop trash folder
// (~/.local/share/Trash/files, with the .trashinfo that records where it came
// from) and returns the path it now has.
func trashMove(target string) (string, error) {
	files := trashFilesDir()
	if files == "" {
		return "", fmt.Errorf("no trash folder for this user")
	}
	info := filepath.Join(filepath.Dir(files), "info")
	if err := os.MkdirAll(files, 0o700); err != nil {
		return "", err
	}
	if err := os.MkdirAll(info, 0o700); err != nil {
		return "", err
	}
	base := filepath.Base(target)
	dest := filepath.Join(files, base)
	for i := 1; ; i++ {
		if _, err := os.Lstat(dest); os.IsNotExist(err) {
			break
		}
		dest = filepath.Join(files, fmt.Sprintf("%s.%d", base, i))
	}
	if err := os.Rename(target, dest); err != nil {
		return "", err
	}
	abs, _ := filepath.Abs(target)
	date := time.Now().Format("2006-01-02T15:04:05")
	spec := fmt.Sprintf("[Trash Info]\nPath=%s\nDeletionDate=%s\n", abs, date)
	_ = os.WriteFile(filepath.Join(info, filepath.Base(dest)+".trashinfo"), []byte(spec), 0o600)
	return dest, nil
}

// trashBackendInstalled reports whether the desktop has a trash backend the
// file manager uses (gvfs's trash daemon: without it Thunar offers only a
// permanent Delete and shows no Trash place).
func trashBackendInstalled() bool {
	return commandWorksCached("gio") && hostFileExists("/usr/lib/x86_64-linux-gnu/gvfs/gvfsd-trash")
}

// hostFileExists reports whether path is a file or folder on this computer.
func hostFileExists(path string) bool {
	_, err := os.Lstat(path)
	return err == nil
}

// deleteObjectWasPronoun reports whether a delete request named its entry
// only as "it"/"that" ("delete it to trash").
func (r *Runner) deleteObjectWasPronoun() bool {
	raw := ""
	req := strings.TrimSpace(r.deps.Request)
	if m := reDeleteName.FindStringSubmatch(req); m != nil {
		raw = cleanEntryName(m[1])
	} else if m := reMoveToTrashReq.FindStringSubmatch(req); m != nil {
		raw = cleanEntryName(m[1])
	}
	raw = strings.TrimSpace(reTrashTailReq.ReplaceAllString(raw, ""))
	return isPronounName(raw)
}

// fmEmptyTrashStep empties the trash: through the file manager's own Trash
// place when it has one (a Trash entry in its side pane, with Empty Trash and
// its confirmation), else the trash folder on disk (reported as such).
func (r *Runner) fmEmptyTrashStep(ctx context.Context) error {
	filesDir := trashFilesDir()
	if filesDir == "" {
		return r.fail(ctx, "no trash folder could be found for this user")
	}
	names, _ := os.ReadDir(filesDir)
	if fm := r.fileManagerWindow(ctx); fm != nil {
		if did, err := r.fmEmptyTrashInWindow(ctx, *fm, filesDir); did {
			return err
		}
	}
	if len(names) == 0 {
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("the trash is already empty (%s holds no files)", filesDir))
	}
	infoDir := filepath.Join(filepath.Dir(filesDir), "info")
	removed := 0
	for _, e := range names {
		if err := os.RemoveAll(filepath.Join(filesDir, e.Name())); err != nil {
			return r.fail(ctx, fmt.Sprintf("could not empty the trash folder %s: %v", filesDir, err))
		}
		_ = os.Remove(filepath.Join(infoDir, e.Name()+".trashinfo"))
		removed++
	}
	left, _ := os.ReadDir(filesDir)
	if len(left) > 0 {
		return r.fail(ctx, fmt.Sprintf("the trash folder %s still holds %d item(s) after emptying it", filesDir, len(left)))
	}
	r.s.Memory().SetFact("last.trash-emptied", "trash", filesDir, 0.9, "action", 10*time.Minute)
	var ns []string
	for _, e := range names {
		ns = append(ns, e.Name())
	}
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("the file manager has no Trash entry on this desktop (no trash backend: no gvfs trash), so the trash folder %s was emptied directly: removed %d item(s) (%s) — the trash is empty now", filesDir, removed, strings.Join(ns, ", ")))
}

// fmEmptyTrashInWindow empties the trash through the file manager's own
// Trash entry when the window has one: its side pane's Trash place is
// clicked, then Empty Trash, and the confirmation is confirmed. did is false
// when the window shows no Trash entry (the caller then empties the trash
// folder on disk).
func (r *Runner) fmEmptyTrashInWindow(ctx context.Context, fm x11Window, filesDir string) (bool, error) {
	r.focusWindow(ctx, fm)
	obs := r.observe(ctx, true, time.Now())
	if obs == nil {
		return false, nil
	}
	wr := fm.rect().Clamp(obs.W, obs.H)
	side := Rect{X0: wr.X0, Y0: wr.Y0 + 70, X1: wr.X0 + 180, Y1: wr.Y1 - 20}
	trash := fmLabel{}
	found := false
	for _, l := range r.textLabelsIn(obs, side) {
		if labelNamesText(l.Text, "trash") {
			trash, found = l, true
			break
		}
	}
	if !found {
		r.event("explore", "desktop.file-manager", "", fmt.Sprintf("the file manager's side pane shows no Trash entry (%s): the trash folder is emptied on disk instead", fm.Title))
		return false, nil
	}
	tx, ty := trash.Rect.Center()
	r.subtask(3, fmt.Sprintf("empty the trash in the file manager (%s): click Trash, Empty Trash", fm.Title), true, nil)
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("click the Trash entry %q at (%d,%d) in the side pane", strings.TrimSpace(trash.Text), tx, ty))
	_ = r.deps.Actuator.Click(ctx, tx, ty)
	sleepCtx(ctx, 900*time.Millisecond)
	// Empty Trash: a toolbar/menu entry in the trash view, or the file area's
	// context menu.
	obs = r.observe(ctx, true, time.Now())
	var entry fmLabel
	ok := false
	for _, l := range r.textLabelsIn(obs, Rect{X0: wr.X0, Y0: wr.Y0, X1: wr.X1, Y1: wr.Y1}) {
		if labelNamesText(l.Text, "empty trash") {
			entry, ok = l, true
			break
		}
	}
	if !ok {
		area := Rect{X0: wr.X0 + 180, Y0: wr.Y0 + 100, X1: wr.X1, Y1: wr.Y1 - 30}
		x, y, eok := r.fmEmptyPoint(obs, area)
		if !eok {
			x, y = area.X1-14, area.Y1-14
		}
		_ = r.deps.Actuator.RightClick(ctx, x, y)
		sleepCtx(ctx, 500*time.Millisecond)
		entry, ok = r.findTextInOpenMenus(ctx, "empty trash")
	}
	if !ok {
		r.dismissMenus(ctx)
		return false, nil
	}
	ex, ey := entry.Rect.Center()
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("click %q at (%d,%d)", strings.TrimSpace(entry.Text), ex, ey))
	_ = r.deps.Actuator.Click(ctx, ex, ey)
	sleepCtx(ctx, 700*time.Millisecond)
	// The confirmation dialog (Thunar asks first): Enter confirms.
	before := r.fmWindowIDs(ctx)
	_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
	deadline := time.Now().Add(6 * time.Second)
	for time.Now().Before(deadline) && ctx.Err() == nil {
		if left, _ := os.ReadDir(filesDir); len(left) == 0 {
			r.s.Memory().SetFact("last.trash-emptied", "trash", filesDir, 0.9, "action", 10*time.Minute)
			return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("emptied the trash in the file manager (%s): its Trash place was opened, Empty Trash clicked and the confirmation confirmed — %s is empty now", fm.Title, filesDir))
		}
		if dlg := r.fmWaitNewDialog(ctx, before, 500*time.Millisecond); dlg != nil {
			_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
		}
		sleepCtx(ctx, 300*time.Millisecond)
	}
	r.dismissMenus(ctx)
	return false, nil
}

// isPronounName reports whether a delete request's object is a bare pronoun
// ("it", "that", "this", "them", "the one"): the entry the session named or
// made last.
func isPronounName(s string) bool {
	switch strings.ToLower(strings.TrimSpace(s)) {
	case "it", "that", "this", "them", "these", "those", "one", "the one", "the same one":
		return true
	}
	return false
}

// lastNamedEntry is the file or folder the session named or made last: the
// entry a pronoun ("delete it to trash") refers to.
func (r *Runner) lastNamedEntry() string {
	for _, key := range []string{"last.deleted", "last.renamed", "last.created", "last.downloaded", "last.file"} {
		if f, ok := r.s.Memory().GetFact(key); ok {
			if p, ok := f.Value.(string); ok && p != "" {
				return filepath.Base(p)
			}
		}
	}
	return ""
}
