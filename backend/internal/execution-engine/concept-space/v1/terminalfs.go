package conceptspace

import (
	"context"
	"fmt"
	"math"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"time"

	"thunderhead/internal/config"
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
// such a step (false: the usual ways). What the step changed on disk is
// remembered for undo, and the window list before and after it is recorded
// so a window the step opened can be closed again.
var reLsOption = regexp.MustCompile(`(?i)\bls\s+(-[a-z]+(?:\s+-[a-z]+)*)`)

func (r *Runner) filesystemStep(ctx context.Context, res *Resolution) (bool, error) {
	if res == nil || r.deps.Actuator == nil {
		return false, nil
	}
	// The step ends by finishing its episode (inside the branch that did the
	// work), so what it changed is recorded there: finish() reads these.
	r.fsStepRes = res
	r.fsStepWinsBefore = r.appWindowsNow(ctx)
	defer func() {
		r.fsStepRes = nil
		r.fsStepWinsBefore = nil
	}()
	return r.filesystemStepRun(ctx, res)
}

// appWindowsNow lists the window manager's application window ids now.
func (r *Runner) appWindowsNow(ctx context.Context) []uint32 {
	if r.deps.Windows == nil {
		return nil
	}
	wj, err := r.deps.Windows(ctx)
	if err != nil || wj == "" {
		return nil
	}
	return appWindowIDs(x11WindowsOf(&Observation{Windows: wj}))
}

// recordFSEffect remembers what a file-system step changed, for undo: the
// folder or file it made, a rename (both paths), a deletion.
func (r *Runner) recordFSEffect(ctx context.Context, res *Resolution) {
	if r == nil || res == nil || r.ep == nil {
		return
	}
	folderFact := func() string {
		if f, ok := r.s.Memory().GetFact("last.folder"); ok {
			if p, ok := f.Value.(string); ok && p != "" {
				return p
			}
		}
		if fm := r.fileManagerWindow(ctx); fm != nil {
			return r.fmCurrentFolder(ctx, fm)
		}
		return ""
	}
	switch res.ActionID {
	case "act.create":
		name := cleanEntryName(strParam(res.Params, "name"))
		if name == "" {
			return
		}
		dir := strParam(res.Params, "path")
		if dir == "" {
			dir = folderFact()
		}
		if dir == "" {
			dir = homeDir()
		}
		p := filepath.Join(expandPath(dir), name)
		st, err := os.Stat(p)
		if err != nil {
			return
		}
		kind := "file"
		if st.IsDir() {
			kind = "folder"
		}
		r.ep.Effects = append(r.ep.Effects, EpisodeEffect{Op: "create", Path: p, Kind: kind})
	case "act.rename":
		oldName, newName := r.renameNames(res)
		if oldName == "" || newName == "" {
			return
		}
		dir := r.fsPath(res)
		if dir == "" {
			dir = folderFact()
		}
		if dir == "" {
			dir = homeDir()
		}
		resolve := func(n string) string {
			if filepath.IsAbs(n) || strings.HasPrefix(n, "~/") {
				return filepath.Clean(expandPath(n))
			}
			return filepath.Join(expandPath(dir), filepath.Base(n))
		}
		from, to := resolve(oldName), resolve(newName)
		if _, err := os.Stat(to); err != nil {
			return
		}
		r.ep.Effects = append(r.ep.Effects, EpisodeEffect{Op: "rename", Path: from, To: to})
	case "act.delete":
		name := r.deleteName(res)
		if name == "" {
			return
		}
		p := name
		if filepath.IsAbs(name) || strings.HasPrefix(name, "~/") {
			p = filepath.Clean(expandPath(name))
		} else {
			dir := r.fsPath(res)
			if dir == "" {
				dir = folderFact()
			}
			if dir == "" {
				dir = homeDir()
			}
			p = filepath.Join(expandPath(dir), filepath.Base(name))
		}
		if _, err := os.Lstat(p); err == nil {
			return // still there: nothing was deleted
		}
		r.ep.Effects = append(r.ep.Effects, EpisodeEffect{Op: "delete", Path: p})
	}
}

func strParam(params map[string]any, key string) string {
	if params == nil {
		return ""
	}
	s, _ := params[key].(string)
	return s
}

func (r *Runner) filesystemStepRun(ctx context.Context, res *Resolution) (bool, error) {
	// "type ls" in a terminal is the terminal's own act.type: typed at its
	// prompt, where a person sees it (the terminal's content is what changes).
	if res.ActionID == "act.type" {
		text, _ := res.Params["text"].(string)
		if text == "" {
			return false, nil
		}
		if !isTerminalConcept(r.s.graph, res.ActOn) && !isTerminalConcept(r.s.graph, res.ConceptID) {
			return false, nil
		}
		return true, r.terminalTypeText(ctx, text)
	}
	// Copying or moving a file the file manager shows by its name
	// ("copy summary.txt to /root/office/archive/") is the file manager's own
	// copy/cut and paste. A request that writes both paths out in full is the
	// shell's (cp/mv typed in the terminal).
	if did, err := r.fmTransferStep(ctx, res); did {
		return true, err
	}
	// A command line the user named, or a file-system job done at a shell
	// prompt (rename, move, copy, delete, count, find, read a file, disk
	// space, pwd, compress, write text into a file, mkdir/cd on a written
	// path): typed into the visible terminal, run there, verified.
	if did, err := r.terminalCommandStep(ctx, res); did {
		return true, err
	}
	// The file manager's deeper jobs: hidden files (Ctrl+H), a terminal in the
	// folder shown (Open Terminal Here), permissions (chmod +x), the trash.
	if did, err := r.fmDepthStep(ctx, res); did {
		return true, err
	}
	// Sorting the file list ("sort the files by name"): the file manager's
	// View -> Arrange Items menu.
	if res.ActionID == "act.sort" {
		if isFileManagerConcept(r.s.graph, res.ActOn) || isFileManagerConcept(r.s.graph, res.ConceptID) {
			return true, r.fmSortStep(ctx, res)
		}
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
		name = cleanEntryName(name)
		if name == "" {
			return false, nil
		}
		path := r.fsPath(res)
		if term {
			if r.requestCreatesFile(res) {
				return true, r.terminalCreateFile(ctx, path, name)
			}
			return true, r.terminalCreateFolder(ctx, path, name)
		}
		if r.requestCreatesFile(res) {
			return true, r.fileManagerCreateFile(ctx, path, name)
		}
		return true, r.fileManagerCreateFolder(ctx, path, name)
	case "act.rename":
		oldName, newName := r.renameNames(res)
		if oldName == "" || newName == "" {
			return false, nil
		}
		if term {
			return false, nil // renamed at the terminal: the shell's way
		}
		return true, r.fileManagerRename(ctx, r.fsPath(res), oldName, newName)
	case "act.delete", "act.move-to-trash":
		name := r.deleteName(res)
		if name == "" {
			return false, nil
		}
		if term && res.ActionID == "act.delete" {
			return false, nil // deleted at the terminal: the shell's way
		}
		return true, r.fileManagerDelete(ctx, r.fsPath(res), name)
	case "act.open":
		// "go to /etc" kept its act.open shape when no terminal is named
		// (desktop.file-manager / act.open on a folder), and "open file
		// manager at /etc" opens it at the folder.
		path := r.fsPath(res)
		fmTarget := isFileManagerConcept(r.s.graph, res.ActOn) || isFileManagerConcept(r.s.graph, res.ConceptID)
		if path == "" && fmTarget && !term {
			// "open a file manager" opens it at the home folder: a file
			// manager started by its bare command by the server inherits the
			// server's working directory (/app), which is no place a person
			// works in. A window already showing home is left ("already so").
			if fm := r.fileManagerWindow(ctx); fm != nil {
				if ok, _ := r.fileManagerShows(ctx, *fm, homeDir()); ok {
					return false, nil
				}
			} else if r.fileManagerLaunch(homeDir()) == "" {
				return false, nil // no command known: the usual ways find one
			}
			path = homeDir()
		}
		if path == "" {
			return false, nil
		}
		if isFolderConcept(r.s.graph, res.ActOn) {
			if term {
				return true, r.terminalChangeDir(ctx, path)
			}
			return true, r.fileManagerGoTo(ctx, path)
		}
		if fmTarget {
			return true, r.fileManagerGoTo(ctx, path)
		}
	}
	return false, nil
}

// isFileManagerConcept reports whether a concept is the file manager or a
// file manager program (Thunar, Nautilus, Dolphin…).
func isFileManagerConcept(g *Graph, id string) bool {
	if id == "" {
		return false
	}
	if id == "desktop.file-manager" || g.IsA(id, "desktop.file-manager") {
		return true
	}
	switch id {
	case "app.thunar", "app.nautilus", "app.dolphin", "app.nemo", "app.caja", "app.pcmanfm":
		return true
	}
	for _, e := range g.Out(id, RelIs) {
		if e.To == "desktop.file-manager" {
			return true
		}
	}
	for _, e := range g.In("desktop.file-manager", RelIs) {
		if e.From == id {
			return true
		}
	}
	return false
}

// requestCreatesFile reports whether a create request makes a file rather
// than a folder: the request names a file ("create a new file called
// todo.txt"), or names no folder and the name carries an extension.
func (r *Runner) requestCreatesFile(res *Resolution) bool {
	if res != nil && (res.ConceptID == "file" || res.ActOn == "file") {
		return true
	}
	fileWord, folderWord := false, false
	for _, w := range Tokenize(strings.ToLower(r.deps.Request)) {
		switch w {
		case "file", "files", "document", "documents":
			fileWord = true
		case "folder", "folders", "directory", "directories", "dir", "dirs", "subfolder", "subfolders":
			folderWord = true
		}
	}
	// "desktop" is where the thing is made, not what kind of thing it is:
	// "create a file called notes.txt on the desktop" makes a file.
	if folderWord {
		return false
	}
	if fileWord {
		return true
	}
	if res != nil {
		if name, _ := res.Params["name"].(string); name != "" {
			if ext := filepath.Ext(cleanEntryName(name)); len(ext) > 1 {
				return true
			}
		}
	}
	return false
}

// cleanEntryName turns the name a request gives for a file or folder into
// the bare entry name: no quotes, no trailing punctuation, no trailing place
// clause ("notes.txt in my project folder" → notes.txt).
func cleanEntryName(s string) string {
	s = strings.TrimSpace(s)
	low := strings.ToLower(s)
	for _, cut := range []string{" in ", " on ", " inside ", " within ", " from ", " into ",
		" maximally effective", " maximally efficient", " most effectively", " as effectively as possible",
		" behind the scenes", " without a terminal", " silently", " and everything", " and all ", " including ", ", everything"} {
		if i := strings.Index(low, cut); i > 0 {
			s, low = s[:i], low[:i]
		}
	}
	s = strings.TrimSpace(s)
	s = strings.Trim(s, "\"'`")
	s = strings.TrimRight(s, ".,;:!?")
	s = strings.Trim(s, "\"'`")
	s = strings.TrimPrefix(s, "the ")
	return strings.TrimSpace(s)
}

var (
	reRenameTo   = regexp.MustCompile(`(?i)\brename\s+(?:the\s+)?(?:(?:folder|file|directory|dir|item|document|desktop)\s+)?(.+?)\s+(?:to|as|into)\s+(.+)$`)
	reChangeName = regexp.MustCompile(`(?i)\b(?:change|set|give)\s+(?:the\s+)?(?:file\s+)?name\s+of\s+(.+?)\s+(?:to|as)\s+(.+)$`)
	reDeleteName = regexp.MustCompile(`(?i)\b(?:delete|remove|trash|erase)\s+(?:the\s+)?(?:(?:folder|file|directory|dir|item|document)\s+)?(.+)$`)
)

// renameNames reads the old and new names a rename request gives ("rename
// the folder drafts to finals", "rename /root/a.txt to b.txt").
func (r *Runner) renameNames(res *Resolution) (oldName, newName string) {
	if res != nil && res.Params != nil {
		get := func(k string) string {
			s, _ := res.Params[k].(string)
			return cleanEntryName(s)
		}
		to := get("to")
		if to == "" {
			to = get("new")
		}
		old := get("from")
		if old == "" {
			old = get("old")
		}
		if old == "" {
			old = get("name")
		}
		if old != "" && to != "" {
			return old, to
		}
		// "path" is the old file itself when the new name is a path too.
		if p := get("path"); p != "" && to != "" && (strings.HasPrefix(to, "/") || strings.HasPrefix(to, "~/")) {
			return p, to
		}
	}
	text := strings.TrimSpace(r.deps.Request)
	for _, re := range []*regexp.Regexp{reRenameTo, reChangeName} {
		if m := re.FindStringSubmatch(text); m != nil {
			return cleanEntryName(m[1]), cleanEntryName(m[2])
		}
	}
	return "", ""
}

// deleteName reads the entry a delete request names ("delete the file
// junk.txt", "remove /root/junk.txt", "delete notes.md to trash", "delete it
// to trash").
func (r *Runner) deleteName(res *Resolution) string {
	name := ""
	if res != nil && res.Params != nil {
		if n, _ := res.Params["name"].(string); n != "" {
			name = cleanEntryName(n)
		}
	}
	if name == "" {
		if m := reDeleteName.FindStringSubmatch(strings.TrimSpace(r.deps.Request)); m != nil {
			name = cleanEntryName(m[1])
		} else if m := reMoveToTrashReq.FindStringSubmatch(strings.TrimSpace(r.deps.Request)); m != nil {
			name = cleanEntryName(m[1])
		}
	}
	// "delete notes.md to trash", "move budget.csv into the trash": the trash
	// is where the entry goes, not part of its name.
	name = strings.TrimSpace(reTrashTailReq.ReplaceAllString(name, ""))
	// "delete foo dir", "remove the folder foo": the kind word said after the
	// name is the kind of thing, not part of its name.
	name = stripTrailingKindWord(name)
	// "delete it to trash": "it" is the entry the session named or made last.
	if isPronounName(name) {
		name = r.lastNamedEntry()
	}
	return name
}

// terminalFS reports whether the file system work is done in a terminal: the
// task opened one for it (an earlier step), or the request names one.
func (r *Runner) terminalFS() bool {
	return r.deps.PreferTerminal || requestNamesTerminal(r.s, r.deps.Request)
}

// requestNamesDirectories reports whether the request asks for folders only
// ("list all directories", "show the folders in it"): a folder word is what
// is to be listed — "list the files in the Downloads folder" names the
// folder as the place, the files are what is listed.
func (r *Runner) requestNamesDirectories() bool {
	folderWord, fileWord := false, false
	for _, w := range Tokenize(strings.ToLower(r.deps.Request)) {
		switch w {
		case "directory", "directories", "folder", "folders", "dir", "dirs", "subdirectory", "subdirectories", "subfolder", "subfolders":
			folderWord = true
		case "file", "files":
			fileWord = true
		}
	}
	return folderWord && !fileWord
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
	return strings.Join(terminalLastLines(obs, term, n), " "), term, obs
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
	return terminalLastLines(obs, term, n)
}

// terminalLastLines reads the last n lines the terminal shows (the prompt is
// the last of them). A window lying over the terminal (the engine's own
// message box shown over it) is read as the terminal's own background: its
// pixels are not the terminal's, and its text merged into the terminal's
// lines made a prompt read as jumbled text — the next command then opened a
// fresh terminal instead of using this one.
func terminalLastLines(obs *Observation, term *x11Window, n int) []string {
	if obs == nil || term == nil {
		return nil
	}
	r := term.rect().Clamp(obs.W, obs.H)
	if r.W() < 40 || r.H() < 20 {
		return nil
	}
	px := &Pixels{obs: obs, prober: "desktop.output"}
	bg := lineBackground(px, r)
	if occ := windowOccluders(obs, term); len(occ) > 0 {
		px.hide = occ
		px.hideRGB = bg
	}
	bands := terminalTextLines(px, r, bg)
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

// terminalTextLines cuts the terminal's content area into the lines of text
// it shows. A terminal's lines sit close together — close enough that the
// generic text bands merge two or three lines into one, and a band read as
// one line is a jumble — and its scrollbar runs the full height at the right
// edge, which makes every row look like it carries ink. So the columns that
// carry ink in many rows (the scrollbar, a frame) are left out first, the
// lines are the runs of rows that still carry ink, and each line is trimmed
// to the rows that carry a fair share of its ink: the few pixels of an
// ascender top or a descender tip make a band taller than the line and the
// reader measures the line by its core rows.
func terminalTextLines(px *Pixels, r Rect, bg rgb) []Rect {
	cols := max(1, (r.W()+1)/2)
	nrows := r.H()
	colInk := make([]int, cols)
	for i := 0; i < cols; i++ {
		x := r.X0 + i*2
		n := 0
		for y := r.Y0; y < r.Y1; y++ {
			if dist(px.At(x, y), bg) > 48 {
				n++
			}
		}
		colInk[i] = n
	}
	// A column with ink in a good share of the rows is not text: text covers
	// only a few rows per column (the scrollbar, a frame, a rule).
	bar := make([]bool, cols)
	for i := range bar {
		bar[i] = colInk[i]*100 >= nrows*30
	}
	// The columns a bar (a scrollbar, or another window lying over part of
	// the terminal) fills are not part of any text row.
	nonBar := 0
	for i := range bar {
		if !bar[i] {
			nonBar++
		}
	}
	// The window's own chrome above the content (its title bar, its menu
	// bar) has its own background: the text starts at the first row that is
	// mostly the terminal's content colour. Without this a title bar the
	// width of the whole window reads as a line of text, and merges with the
	// lines under it when another window covers part of the terminal (the
	// bar then no longer spans every column).
	top := r.Y0
	for y := r.Y0; y < r.Y0+min(r.H()/5, 140); y++ {
		cnt := 0
		for i := 0; i < cols; i++ {
			if !bar[i] && dist(px.At(r.X0+i*2, y), bg) <= 48 {
				cnt++
			}
		}
		if nonBar > 0 && cnt*100 >= nonBar*55 {
			top = y
			break
		}
	}
	rowInk := make([]int, nrows)
	for j := 0; j < nrows; j++ {
		y := r.Y0 + j
		n := 0
		if y < top {
			rowInk[j] = 0
			continue
		}
		for i := 0; i < cols; i++ {
			if bar[i] {
				continue
			}
			if dist(px.At(r.X0+i*2, y), bg) > 48 {
				n++
			}
		}
		rowInk[j] = n
	}
	// Right edge of a band: the last column that carries ink that is not a bar
	// (the scrollbar at the right edge is read as letters otherwise: "|N" at
	// the end of the prompt line).
	trimCols := func(b Rect) Rect {
		for i := cols - 1; i >= 0; i-- {
			if bar[i] {
				continue
			}
			x := r.X0 + i*2
			for y := b.Y0; y < b.Y1; y++ {
				if dist(px.At(x, y), bg) > 48 {
					if x+2 < b.X1 {
						b.X1 = min(b.X1, x+3)
					}
					return b
				}
			}
		}
		return b
	}
	// Text in a terminal starts at the left edge of its lines: a row whose ink
	// only sits further right is another window lying over the terminal (its
	// paper and text), not a line of the terminal's own output.
	leftMargin := min(60, max(8, r.W()/4))
	rowText := make([]bool, nrows)
	for j := 0; j < nrows; j++ {
		y := r.Y0 + j
		if y < top {
			continue
		}
		for x := r.X0; x < r.X0+leftMargin && x < r.X1; x++ {
			if bar[min(cols-1, (x-r.X0)/2)] {
				continue // a frame or scrollbar column, not text
			}
			if dist(px.At(x, y), bg) > 48 {
				rowText[j] = true
				break
			}
		}
	}
	var out []Rect
	run, blank := -1, 0
	for j := 0; j < nrows; j++ {
		// A row with a solid bar across most of the window is a rule or a
		// filled control, not text.
		texty := rowInk[j] >= 1 && rowInk[j] <= nonBar*92/100 && rowText[j]
		if texty {
			if run < 0 {
				run = j
			}
			blank = 0
		} else if run >= 0 {
			blank++
			if blank >= 1 {
				if j-blank+1-run >= 5 {
					out = append(out, trimCols(trimLineRows(r, rowInk, run, j-blank+1)))
				}
				run = -1
			}
		}
	}
	if run >= 0 && nrows-run >= 5 {
		out = append(out, trimCols(trimLineRows(r, rowInk, run, nrows)))
	}
	// Terminal lines sit close together: a descender of one line touches an
	// ascender of the next and the two rows merge into one band (a band read
	// as one line is a jumble). A band much taller than a line is cut at the
	// rows between the lines that carry the least ink.
	return splitMergedBands(out, rowInk, r)
}

// splitMergedBands cuts bands that hold more than one terminal line into
// their lines: the line height is taken from the single-line bands, and each
// cut goes to the row with the least ink near where the next line starts.
func splitMergedBands(bands []Rect, rowInk []int, r Rect) []Rect {
	if len(bands) == 0 {
		return bands
	}
	// The height of one line: the shortest band that carries text (a cursor
	// cross or a scroll edge can make a band taller than a line).
	lineH := 0
	for _, b := range bands {
		if h := b.H(); h >= 8 && h <= 20 && (lineH == 0 || h < lineH) {
			lineH = h
		}
	}
	if lineH == 0 {
		lineH = 14
	}
	pitch := lineH + 5
	var out []Rect
	for _, b := range bands {
		h := b.H()
		if float64(h) < 1.7*float64(pitch) {
			out = append(out, b)
			continue
		}
		n := int(math.Round(float64(h) / float64(pitch)))
		if n <= 1 {
			out = append(out, b)
			continue
		}
		cut := []int{b.Y0}
		for k := 1; k < n; k++ {
			target := b.Y0 + k*h/n
			best, bestInk := target, 1<<30
			for y := max(b.Y0+4, target-3); y <= min(b.Y1-4, target+3); y++ {
				if off := y - r.Y0; off >= 0 && off < len(rowInk) && rowInk[off] < bestInk {
					bestInk, best = rowInk[off], y
				}
			}
			cut = append(cut, best)
		}
		cut = append(cut, b.Y1)
		for i := 0; i+1 < len(cut); i++ {
			if cut[i+1]-cut[i] < 5 {
				continue
			}
			out = append(out, trimLineRows(r, rowInk, cut[i]-r.Y0, cut[i+1]-r.Y0))
		}
	}
	return out
}

// trimLineRows tightens a band's rows to the rows that carry a fair share of
// the band's ink (a line's core, without the tips of its ascenders and
// descenders):
func trimLineRows(r Rect, rowInk []int, y0, y1 int) Rect {
	maxInk := 0
	for j := y0; j < y1; j++ {
		if rowInk[j] > maxInk {
			maxInk = rowInk[j]
		}
	}
	thr := max(2, maxInk/4)
	lo, hi := -1, -1
	for j := y0; j < y1; j++ {
		if rowInk[j] >= thr {
			if lo < 0 {
				lo = j
			}
			hi = j
		}
	}
	if lo < 0 || hi+1-lo < 5 {
		return Rect{X0: r.X0, Y0: r.Y0 + y0, X1: r.X1, Y1: r.Y0 + y1}
	}
	return Rect{X0: r.X0, Y0: r.Y0 + lo, X1: r.X1, Y1: r.Y0 + hi + 1}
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
		if w.Minimized || w.Width <= 80 || w.Height <= 60 || isDialogWindow(w) {
			continue // a dialog of the terminal is not the terminal window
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
//
// The letter reader on a terminal's small font does not always read the last
// character of the prompt right ("$"/"#" come out as "*" or "|":
// "root@host:/app* I"), and it reads the block cursor after the prompt as a
// letter or two ("I", "Lj") and the scrollbar at the terminal's right edge as
// more of them ("I |N"). A prompt-shaped head before such a character is
// still a shell prompt; a command's output line has no prompt shape and is
// not one.
func shellPromptLine(line string) bool {
	line = strings.TrimSpace(line)
	if len(line) < 2 || len(line) > 240 {
		return false
	}
	if strings.HasPrefix(line, ">>>") || strings.HasPrefix(line, "...") || strings.HasPrefix(line, ">") {
		return false
	}
	for j := len(line) - 1; j > 0; j-- {
		c := line[j]
		if c != '$' && c != '#' && c != '%' && c != '>' && c != '*' && c != '|' {
			continue
		}
		// What follows the prompt is at most a block cursor and the
		// scrollbar read as letters; a command typed after the prompt is a
		// word ("ls", "pwd") and is not a prompt waiting for a command.
		if !promptTailNoise(line[j+1:]) {
			continue
		}
		head := strings.TrimRight(line[:j], " \t")
		if head == "" {
			continue
		}
		switch c {
		case '$', '#':
			return true
		case '%', '>':
			// zsh's "%" and fish's ">" prompts read as user@host … or
			// [user@host …]: a bare "100%" is output, not a prompt.
			if strings.Contains(head, "@") || strings.Contains(head, "[") || strings.Contains(head, ":") {
				return true
			}
		case '*', '|':
			// The prompt's last character read as a stroke: only a real
			// prompt shape before it ("user@host:/app", "[user@host ~]") is
			// a shell prompt — a line of output ending in "*" or "|" (a
			// file listing's "foo*", a pipe) is not.
			if promptHeadShape(head) {
				return true
			}
		}
	}
	return false
}

// promptTailNoise reports whether the text after a prompt's last character
// is only the block cursor and the scrollbar read as letters ("I", "Lj",
// " I |N"): empty, or a short run of letters/digits with a capital or a
// digit in it (a single letter is enough). Several lowercase letters are a
// command typed at the prompt, not noise.
func promptTailNoise(tail string) bool {
	if strings.TrimSpace(tail) == "" {
		return true
	}
	var rest strings.Builder
	for _, c := range tail {
		switch {
		case c == ' ' || c == '\t' || c == '|':
		case (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9'):
			rest.WriteRune(c)
		default:
			return false
		}
	}
	s := rest.String()
	if s == "" {
		return true
	}
	if len(s) > 3 {
		return false
	}
	if len(s) == 1 {
		return true
	}
	for _, c := range s {
		if (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') {
			return true
		}
	}
	return false
}

// promptHeadShape reports whether a text looks like the head of a shell
// prompt — "user@host:/app", "user@host ~", "[user@host ~]" — so that a "*"
// or "|" after it is the prompt's misread last character. A line of a
// command's output (a file listing, a sentence, a URL) has no such shape.
func promptHeadShape(head string) bool {
	head = strings.TrimSpace(head)
	if head == "" {
		return false
	}
	if strings.HasPrefix(head, "[") {
		return strings.Contains(head, "@") && strings.Contains(head, "]")
	}
	at := strings.Index(head, "@")
	if at <= 0 {
		return false
	}
	rest := head[at+1:]
	if rest == "" {
		return false
	}
	if i := strings.IndexByte(rest, ':'); i >= 0 {
		if i == 0 {
			return false
		}
		p := rest[i+1:]
		if p == "" {
			return true
		}
		if strings.ContainsAny(p, " \t") {
			return false
		}
		return p[0] == '/' || p[0] == '~' || p[0] == '.'
	}
	// fish's "user@host ~": a space then the path.
	if i := strings.IndexAny(rest, " \t"); i > 0 {
		return true
	}
	return false
}

// isLettersOnly reports whether s is made of letters alone.
func isLettersOnly(s string) bool {
	for _, c := range s {
		if (c < 'a' || c > 'z') && (c < 'A' || c > 'Z') {
			return false
		}
	}
	return len(s) > 0
}

// isProgramPromptLine reports whether a line is a running program's input
// prompt rather than a shell's: Python's ">>> " and continuation "... ",
// IPython's "In [1]:".
func isProgramPromptLine(line string) bool {
	l := strings.TrimSpace(line)
	return strings.HasPrefix(l, ">>>") || strings.HasPrefix(l, "...") || strings.HasPrefix(l, "In [") || strings.HasPrefix(l, "Out[")
}

// terminalReadableLines returns the last lines of the terminal that are real
// text: a line made only of noise (the block cursor read as ";" or "I", a
// scrollbar edge read as "|") is not a line the terminal shows.
func terminalReadableLines(obs *Observation, term *x11Window, n int) []string {
	var out []string
	for _, l := range terminalLastLines(obs, term, n) {
		t := strings.TrimSpace(l)
		if t == "" || junkTextLine(t) {
			continue
		}
		out = append(out, t)
	}
	return out
}

// terminalAtShellPrompt reports whether the terminal shows a shell prompt on
// its last readable line. ok is false when no line can be read at all (or
// only cursor noise: a terminal with no shell behind it).
func terminalAtShellPrompt(obs *Observation, term *x11Window) (atPrompt, ok bool) {
	if obs == nil || term == nil {
		return false, false
	}
	// The last few lines are read: a scrollbar edge or the cursor block can
	// make a small band below the prompt (Konsole draws one).
	lines := terminalReadableLines(obs, term, 3)
	if len(lines) == 0 {
		return false, false
	}
	for i := len(lines) - 1; i >= 0; i-- {
		line := lines[i]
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
	var fallback *x11Window
	for _, w := range r.x11ProgramWindows(obs, "desktop.terminal") {
		if w.Minimized || w.Width <= 80 || w.Height <= 60 || isDialogWindow(w) {
			continue // a dialog of the terminal (or of another window) is not a shell
		}
		if curDesktop >= 0 && w.Desktop >= 0 && w.Desktop != curDesktop {
			continue
		}
		if terminalCovered(w, all) {
			continue // its pixels are another window's
		}
		ww := w
		if len(terminalDialogWindows(obs, &ww)) > 0 {
			continue // a dialog (a failed child's error, a confirmation) sits on the terminal: no typing reaches a shell
		}
		atPrompt, readable := terminalAtShellPrompt(obs, &ww)
		if readable && atPrompt {
			return &ww
		}
		if !readable {
			// Nothing is drawn in the terminal at all: no prompt, no output —
			// its shell never started or exited (a terminal whose child
			// program failed to execute is left like this once its dialog is
			// dismissed). It is not a place a command can be typed into.
			continue
		}
		// An editor's ~ frame or a program's prompt means a program is
		// running in this terminal: a shell command typed there would land in
		// the program, not in a shell — a fresh terminal is opened instead.
		if terminalTildeFrame(obs, &ww) || terminalShowsProgramPrompt(obs, &ww) {
			continue
		}
		// A failed-child error box drawn in the terminal ("Failed to execute
		// child process www-browser") means there is no shell behind it.
		if terminalShowsChildFailure(obs, &ww) {
			continue
		}
		// The prompt line could not be read (a text cursor over it, the
		// engine's own message box across it): a terminal that is not
		// showing a program's prompt is still the terminal open on the
		// desktop — the command goes into it rather than into a second
		// terminal opened beside it.
		if fallback == nil {
			f := ww
			fallback = &f
		}
	}
	return fallback
}

// terminalShowsProgramPrompt reports whether the terminal's last lines show
// a running program's prompt (a Python REPL's ">>>", IPython's "In [1]:"):
// such a terminal is not a shell waiting for a command.
func terminalShowsProgramPrompt(obs *Observation, term *x11Window) bool {
	for _, l := range terminalLastLines(obs, term, 3) {
		if isProgramPromptLine(l) {
			return true
		}
	}
	return false
}

// windowOccluders are the rectangles of the windows lying over w, in front
// of it in the stacking order. Besides the window manager's managed clients
// (the host's window list) the full X tree is read: an override-redirect
// window (the engine's own message box, a popup) is listed only there.
func windowOccluders(obs *Observation, w *x11Window) []Rect {
	if obs == nil || w == nil {
		return nil
	}
	wr := w.rect()
	seen := map[Rect]bool{}
	var out []Rect
	add := func(r Rect) {
		if r.Empty() || seen[r] || !r.Overlaps(wr) {
			return
		}
		seen[r] = true
		out = append(out, r)
	}
	for _, o := range x11WindowsOf(obs) {
		if o.ID == w.ID || o.Minimized || o.Width <= 0 || o.Height <= 0 {
			continue
		}
		if w.StackRank > 0 && o.StackRank > w.StackRank {
			add(o.rect())
		}
	}
	// The full X tree lists override-redirect windows (a popup, the engine's
	// own message box) the managed window list does not: only when the
	// observation's list is the host's may it be read; a synthetic list in
	// the tests is complete as given.
	if !obs.HostX11 {
		return out
	}
	if snap, err := X11Snapshot(*config.Display); err == nil && snap != "" {
		var so Observation
		so.Windows = snap
		ws := x11WindowsOf(&so)
		selfRank := 0
		for _, x := range ws {
			if x.ID == w.ID {
				selfRank = x.StackRank
			}
		}
		for _, o := range ws {
			if o.ID == w.ID || o.Minimized || o.Width <= 0 || o.Height <= 0 || o.StackRank == 0 {
				continue
			}
			if selfRank > 0 && o.StackRank > selfRank {
				add(o.rect())
			}
		}
	}
	return out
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
	// The prompt is the line that says where the shell is (the typed command
	// line names the folder too, so only prompt lines count).
	lines := terminalLastLines(obs, term, 4)
	if len(lines) == 0 {
		return true // the prompt cannot be read: the pwd check is the proof
	}
	readPrompt := false
	for i := len(lines) - 1; i >= 0; i-- {
		if !shellPromptLine(lines[i]) {
			continue
		}
		readPrompt = true
		last := strings.ToLower(lines[i])
		if base != "" && base != "/" && strings.Contains(last, strings.ToLower(base)) {
			return true
		}
		if home != "" && path == filepath.Clean(home) && strings.Contains(last, "~") {
			return true
		}
		// The prompt names a folder: it must be the one asked for.
		if strings.Contains(last, strings.ToLower(path)) {
			return true
		}
	}
	if !readPrompt {
		return true // no prompt line could be read: the pwd check is the proof
	}
	return false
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
	deadline := scaledDeadline(3 * time.Second)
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
		// "list the files there": the folder the terminal's shell is really
		// in — asked of the shell, not assumed from what an earlier task left
		// in memory (another task may have cd'ed elsewhere).
		dir = r.terminalCwd(ctx)
	}
	if dir != "" {
		st, err := os.Stat(dir)
		if err != nil || !st.IsDir() {
			return r.fail(ctx, fmt.Sprintf("the folder %s is not there: the terminal cannot list it", dir))
		}
	}
	r.ensureTerminalFront(ctx)
	// A plain listing is what a person runs at a terminal prompt: `ls -lah`
	// (long format, sizes a person can read), unless the request names an
	// option of its own ("ls -a", "list with -R"); a request to arrange the
	// listing in a table aligns its columns (column(1) when the computer has
	// it, awk otherwise — the table a person would print).
	listCmd := "ls -lah"
	if dirsOnly {
		listCmd = "ls -d */ 2>/dev/null || echo '(no directories)'"
	} else if opt := requestLsOption(r.deps.Request); opt != "" {
		listCmd = "ls " + opt
	} else if requestWantsTable(r.deps.Request) {
		if commandWorksCached("column") {
			listCmd = "ls -lah | column -t"
		} else {
			listCmd = `ls -lah | awk 'NR==1 {next} {n=$9; for(i=10;i<=NF;i++) n=n" "$i; printf "%-11s %-3s %-8s %-8s %-6s %-4s %-3s %-6s %s\n", $1,$2,$3,$4,$5,$6,$7,$8,n}'`
		}
	}
	shownCmd := listCmd
	outFile := tempPath(".tl-") // short: the whole line is typed into the terminal
	defer os.Remove(outFile)
	cmd := listCmd
	if dir != "" {
		cmd = fmt.Sprintf("cd %s && %s", shellQuote(dir), listCmd)
	}
	// tee shows the listing in the terminal and keeps a copy to read it.
	cmd = fmt.Sprintf("%s 2>&1 | tee %s", cmd, shellQuote(outFile))
	what := "listing"
	if dir != "" {
		what = "listing " + dir
	}
	if dirsOnly {
		what += " (the folders in it)"
	} else if requestWantsTable(r.deps.Request) {
		what += " (arranged in a table)"
	}
	r.event("act", "desktop.terminal", "desktop.terminal", fmt.Sprintf("%s in the terminal: %s", what, cmd))
	r.subtask(3, fmt.Sprintf("%s: %s (typed in the terminal)", what, shownCmd), true, nil)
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
	msg := fmt.Sprintf("%s listed in the terminal (%s)", dirLabel(dir), shownCmd)
	if !dirsOnly && requestWantsTable(r.deps.Request) {
		msg = fmt.Sprintf("%s listed in the terminal arranged in a table (%s)", dirLabel(dir), shownCmd)
	}
	if len(names) > 0 {
		msg += ": " + strings.Join(names, ", ")
	} else if dirsOnly {
		msg += ": no directories in it"
	} else {
		msg += ": it is empty"
	}
	return r.finish(executionengine.StatusCompleted, msg)
}

// requestWantsTable reports whether the listing is asked to be arranged in
// columns ("list files but arrange them in table", "in columns", "tabular").
func requestWantsTable(req string) bool {
	low := strings.ToLower(req)
	for _, w := range []string{"table", "tabular", "column", "columns", "aligned", "align "} {
		if strings.Contains(low, w) {
			return true
		}
	}
	return false
}

// requestLsOption reads an ls option the request names itself ("list files
// with ls -la", "ls -R", "list -a"): "" when it names none.
func requestLsOption(req string) string {
	if m := reLsOption.FindStringSubmatch(req); m != nil {
		return strings.Join(strings.Fields(m[1]), " ")
	}
	for _, f := range strings.Fields(req) {
		if len(f) >= 2 && f[0] == '-' && len(f) <= 6 && strings.Trim(f[1:], "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ") == "" {
			return f
		}
	}
	return ""
}

func dirLabel(dir string) string {
	if dir == "" {
		return "the folder the terminal is in"
	}
	return dir
}

// readListFile reads the listing the shell wrote: the long format of `ls
// -lah` (columns of size, owner, date and the name last, aligned by column or
// awk), or a bare list of names (the directory listing of `ls -d */`).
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
		fs := strings.Fields(line)
		// The long format: "-rw-r--r-- 1 root root 2.3K Dec 31 10:00 name".
		if len(fs) >= 9 && reLsLongFirst.MatchString(fs[0]) {
			name := strings.Join(fs[8:], " ")
			if i := strings.Index(name, " -> "); i > 0 {
				name = name[:i]
			}
			name = strings.TrimSuffix(strings.TrimSpace(name), "/")
			if name != "" {
				out = append(out, name)
			}
			continue
		}
		for _, f := range fs {
			f = strings.TrimSuffix(strings.TrimSpace(f), "/")
			if f != "" && f != "(no" && f != "directories)" {
				out = append(out, f)
			}
		}
	}
	return uniqStrings(out)
}

var reLsLongFirst = regexp.MustCompile(`^[-dlcbps][rwxsStT-]{9}[.+@]?$`)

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
// the exit status and the folder on disk the proof it worked. The folder it
// is made in is always known — the one the request named ("in your home
// folder", "in /root/…"), or the one the terminal's shell is in, asked of
// the shell itself — and the folder is checked on disk before anything is
// reported: never claimed without checking.
func (r *Runner) terminalCreateFolder(ctx context.Context, path, name string) error {
	// "a folder called work in your home folder": the name is "work", the
	// folder is ~ (what the request called the thing can carry the place);
	// "notes in the terminal" is just the name notes.
	if base, dir := splitCreateNameFolder(name); base != name {
		name = base
		if dir != "" && path == "" {
			path = dir
		}
	}
	// "the folder /root/nest/a/b/c": the whole target is written as a path.
	if p, ok := pathToken(name); ok && (strings.HasPrefix(p, "/") || strings.HasPrefix(p, "~")) {
		abs := expandPath(p)
		path, name = filepath.Dir(abs), filepath.Base(abs)
	}
	name = strings.TrimSpace(name)
	if name == "" || name == "." || name == "/" {
		return r.fail(ctx, "no folder name was given to make")
	}
	dir := ""
	if path != "" {
		dir = expandPath(path)
	}
	if dir == "" {
		// The folder the terminal's shell is in: asked of the shell, so the
		// folder made can be checked on disk afterwards.
		dir = r.terminalCwd(ctx)
		if dir == "" {
			return r.fail(ctx, fmt.Sprintf("could not tell which folder the terminal is in to make %s in", name))
		}
	}
	target := filepath.Join(dir, name)
	if st, err := os.Stat(target); err == nil && st.IsDir() {
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("the folder %s already exists in %s", name, dir))
	}
	r.ensureTerminalFront(ctx)
	q := shellQuote(target)
	cmd := fmt.Sprintf("mkdir -p -- %s && ls -d -- %s", q, q)
	what := fmt.Sprintf("making the folder %s in the terminal", target)
	r.event("act", "desktop.terminal", "desktop.terminal", fmt.Sprintf("%s: %s", what, cmd))
	r.subtask(3, fmt.Sprintf("%s: %s (typed in the terminal)", what, cmd), true, nil)
	done := func() bool {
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
	if st, serr := os.Stat(target); serr != nil || !st.IsDir() {
		return r.fail(ctx, fmt.Sprintf("made the folder %s in the terminal but it is not there on disk", target))
	}
	r.s.Memory().SetFact("terminal.cwd", "folder", dir, 0.95, "action", 30*time.Minute)
	r.s.Memory().SetFact("last.created", "folder", name, 0.95, "action", 0)
	r.s.Memory().SetFact("last.folder", "folder", dir, 0.95, "action", 30*time.Minute)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("made the folder %s in %s (mkdir at the terminal, and it is there)", name, dirLabel(dir)))
}

// terminalCwd asks the terminal's shell which folder it is in (pwd written
// to a small file): the folder is read from the shell itself, never assumed.
func (r *Runner) terminalCwd(ctx context.Context) string {
	outFile := tempPath(".tp-")
	defer os.Remove(outFile)
	ran, err := r.runVisible(ctx, fmt.Sprintf("pwd > %s", shellQuote(outFile)), "asking the terminal which folder it is in",
		func() bool { _, err := os.Stat(outFile); return err == nil })
	if !ran || err != nil {
		return ""
	}
	b, err := os.ReadFile(outFile)
	if err != nil {
		return ""
	}
	p := strings.TrimSpace(string(b))
	if p != "" && filepath.IsAbs(p) && hostDir(p) {
		return p
	}
	return ""
}

// splitCreateNameFolder splits what a request called the thing to make
// ("work in your home folder") into the name itself and the folder it goes
// in: a person says "a folder called work in your home folder" — the name is
// "work", the folder is "~".
func splitCreateNameFolder(name string) (string, string) {
	low := strings.ToLower(name)
	// "create a folder called notes in the terminal": the place the folder
	// is made in is the terminal itself, not a folder named "terminal".
	for _, suf := range []string{" in the terminal", " in a terminal", " in the shell", " in a console"} {
		if strings.HasSuffix(low, suf) {
			return strings.TrimSpace(name[:len(name)-len(suf)]), ""
		}
	}
	for _, sep := range []string{" in ", " inside ", " under ", " at ", " on "} {
		i := strings.Index(low, sep)
		if i <= 0 {
			continue
		}
		base := strings.TrimSpace(name[:i])
		place := strings.TrimSpace(name[i+len(sep):])
		if base == "" || strings.ContainsAny(base, "/\\") {
			continue
		}
		if dir := folderPhrasePath(place); dir != "" {
			return base, dir
		}
	}
	return name, ""
}

// folderPhrasePath turns the words a request uses for a folder into a path:
// "your home folder" / "my home directory" / "home" → "~", "the desktop" →
// "~/Desktop", "the Downloads folder" → "~/Downloads", a written path as it
// is written. "" when the words name no folder.
func folderPhrasePath(phrase string) string {
	p := strings.ToLower(strings.Trim(strings.TrimSpace(phrase), ".,;:"))
	for _, pre := range []string{"the ", "my ", "your ", "our ", "their ", "a ", "an "} {
		p = strings.TrimPrefix(p, pre)
	}
	p = strings.TrimSpace(p)
	if p == "~" || strings.HasPrefix(p, "~/") || strings.HasPrefix(p, "/") {
		return p
	}
	if p == "home" || strings.HasPrefix(p, "home folder") || strings.HasPrefix(p, "home directory") || strings.HasPrefix(p, "home dir") {
		return "~"
	}
	switch strings.TrimSuffix(p, " folder") {
	case "desktop":
		return "~/Desktop"
	case "downloads":
		return "~/Downloads"
	case "documents":
		return "~/Documents"
	case "pictures":
		return "~/Pictures"
	case "music":
		return "~/Music"
	case "videos":
		return "~/Videos"
	case "templates":
		return "~/Templates"
	case "public":
		return "~/Public"
	case "tmp", "temporary":
		return "/tmp"
	}
	return ""
}

// terminalCreateFile makes an empty file in the terminal: touch at its prompt,
// its exit status and the file on disk the proof it worked.
func (r *Runner) terminalCreateFile(ctx context.Context, path, name string) error {
	dir := path
	if dir == "" {
		if f, ok := r.s.Memory().GetFact("terminal.cwd"); ok {
			if p, ok := f.Value.(string); ok {
				dir = p
			}
		}
	}
	if dir == "" {
		dir = homeDir()
	}
	target := filepath.Join(expandPath(dir), name)
	if st, err := os.Lstat(target); err == nil {
		if st.IsDir() {
			return r.fail(ctx, fmt.Sprintf("%s is a folder in %s, not a file: the file was not created", name, dir))
		}
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("the file %s already exists in %s", name, dir))
	}
	r.ensureTerminalFront(ctx)
	q := shellQuote(target)
	cmd := fmt.Sprintf("touch -- %s && test -f %s", q, q)
	what := fmt.Sprintf("making the file %s in the terminal", target)
	r.event("act", "desktop.terminal", "desktop.terminal", fmt.Sprintf("%s: %s", what, cmd))
	r.subtask(3, fmt.Sprintf("%s: %s (typed in the terminal)", what, cmd), true, nil)
	done := func() bool {
		st, err := os.Stat(target)
		return err == nil && !st.IsDir()
	}
	ran, err := r.runVisible(ctx, cmd, what, done)
	if !ran {
		return r.fail(ctx, fmt.Sprintf("no terminal window could be opened to make %s", target))
	}
	if err != nil {
		return r.fail(ctx, err.Error())
	}
	r.s.Memory().SetFact("last.created", "file", name, 0.95, "action", 0)
	r.s.Memory().SetFact("last.folder", "folder", dir, 0.95, "action", 30*time.Minute)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("made the file %s in %s (touch at the terminal, and it is there)", name, dirLabel(dir)))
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
		deadline := scaledDeadline(10 * time.Second)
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
	deadline := scaledDeadline(4 * time.Second)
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
	// The location bar names the folder itself: the path as a whole, not a
	// prefix or a part of another folder (/root is neither /root/Downloads
	// nor a folder inside it).
	want := strings.TrimSuffix(strings.ToLower(filepath.Clean(path)), "/")
	lbase := strings.ToLower(base)
	home := strings.ToLower(homeDir())
	for _, f := range strings.Fields(lowLoc) {
		f = strings.Trim(f, "\"'.,;:!?()[]{}")
		f = strings.TrimSuffix(f, "/")
		if f == "" || f == "/" {
			continue
		}
		if f == want {
			return true, evidence
		}
		// The home folder written from home ("~/Downloads").
		if home != "" && strings.HasPrefix(want, home+"/") && f == "~"+strings.TrimPrefix(want, home) {
			return true, evidence
		}
		// A path bar that shows only the folder's name ("Downloads").
		if lbase != "" && lbase != "/" && f == lbase {
			return true, evidence
		}
	}
	if path == "/" && (strings.Contains(lowTitle, "file system") || strings.Contains(lowLoc, "/")) {
		return true, evidence
	}
	// The home folder written from home: a token that is just "~" in the
	// location bar (not any tilde in whatever else was read off the bar).
	if home := homeDir(); home != "" && filepath.Clean(path) == filepath.Clean(home) {
		for _, f := range strings.Fields(lowLoc) {
			f = strings.Trim(f, "\"'.,;:!?()[]{}")
			if f == "~" || f == "~/" {
				return true, evidence
			}
		}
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
	if path == "" {
		return
	}
	if f, ok := r.s.Memory().GetFact("fm.folder"); ok {
		if prev, ok := f.Value.(string); ok && prev != "" && filepath.Clean(prev) != filepath.Clean(path) {
			r.s.Memory().SetFact("fm.prev-folder", "folder", prev, 0.9, "action", 30*time.Minute)
		}
	}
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
// location bar or the title), Ctrl+Shift+N opens the name dialog (expected,
// never an interruption), the name is typed and Enter is pressed, and the
// folder is checked to exist AND to be shown in the window. When the file
// manager shows no folder that can be verified nothing is created anywhere
// else: the task fails and says why.
func (r *Runner) fileManagerCreateFolder(ctx context.Context, path, name string) error {
	fm := r.fileManagerWindow(ctx)
	dir := path
	if dir == "" && fm != nil {
		dir = r.fmCurrentFolder(ctx, fm)
	}
	if dir == "" {
		if fm != nil {
			return r.fail(ctx, fmt.Sprintf("the file manager is open but the folder it shows cannot be read (title %q): %s was not created anywhere else", fm.Title, name))
		}
		dir = homeDir()
	}
	dir = filepath.Clean(expandPath(dir))
	// The folder, and the folders above it: a missing one is made with mkdir
	// -p (a person makes the intermediates too), never a flat failure.
	if st, err := os.Stat(dir); err != nil || !st.IsDir() {
		if err := r.ensureDirForCreate(ctx, dir); err != nil {
			return r.fail(ctx, err.Error())
		}
	}
	if fm == nil {
		// A person makes a folder in the file manager, visibly: the file
		// manager is opened at the folder first. The hidden mkdir on disk is
		// kept only when the request asked to work behind the scenes
		// ("maximally effectively", "in the background", "without a terminal").
		if r.deps.BehindTheScenes || r.deps.Actuator == nil || r.deps.Windows == nil {
			return r.mkdirOnHost(ctx, dir, name)
		}
		if cur, _, err := r.ensureFileManagerAt(ctx, dir); err == nil && cur != nil {
			fm = cur
		} else {
			r.event("judge", "desktop.file-manager", "", "the file manager could not be opened to make the folder visibly: making it on disk instead")
			return r.mkdirOnHost(ctx, dir, name)
		}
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
	// A person: click into the window, Ctrl+Shift+N, the name dialog (the
	// "Create New Folder" dialog: expected, never an interruption) takes the
	// name, Enter confirms.
	r.focusWindow(ctx, *fm)
	r.subtask(3, fmt.Sprintf("make the folder %s in the file manager (in %s)", name, dir), true, nil)
	before := r.fmWindowIDs(ctx)
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("make the folder %s in the file manager (shown: %s): Ctrl+Shift+N, type the name, Enter", name, dir))
	r.event("expect", "fm.create-folder-dialog", "", fmt.Sprintf("the new-folder name field for %q is expected after Ctrl+Shift+N: the name is typed into it and confirmed", name))
	_ = r.deps.Actuator.TapKey(ctx, "n", []string{"ctrl", "shift"})
	dlg := r.fmWaitNewDialog(ctx, before, 2*time.Second)
	if dlg != nil {
		r.event("met", "fm.create-folder-dialog", "x11.windows", fmt.Sprintf("the name dialog is open: %q (%s)", dlg.Title, dlg.Class), 0, 2000, 0)
	}
	if err := r.deps.Actuator.TypeText(ctx, name); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not type the folder name %s: %v", name, err))
	}
	sleepCtx(ctx, 150*time.Millisecond)
	_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
	// It is there when it is on disk; a moment is given for the entry to
	// land, with one more Enter if a name dialog is still waiting.
	deadline := scaledDeadline(6 * time.Second)
	retried := false
	exists := false
	for time.Now().Before(deadline) && ctx.Err() == nil {
		if st, err := os.Stat(target); err == nil && st.IsDir() {
			exists = true
			break
		}
		if !retried && time.Since(deadline.Add(-6*time.Second)) > 2*time.Second {
			retried = true
			if dlg != nil && r.fmDialogOpen(ctx, dlg.ID) {
				_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
			}
		}
		sleepCtx(ctx, 250*time.Millisecond)
	}
	if !exists {
		if dlg != nil && r.fmDialogOpen(ctx, dlg.ID) {
			return r.fail(ctx, fmt.Sprintf("the name dialog stayed open: the folder %s was not made in %s", name, dir))
		}
		return r.fail(ctx, fmt.Sprintf("the folder %s did not appear in %s: the file manager did not make it", name, dir))
	}
	// The window has to show it too: the caption is read in the file area.
	if ok, note := r.fmWaitVisible(ctx, fm, name, 3*time.Second); !ok {
		return r.fail(ctx, fmt.Sprintf("the folder %s was made on disk in %s but is not shown in the file manager window (%s)", name, dir, note))
	} else {
		r.event("met", "fm.create-folder-dialog", "", fmt.Sprintf("the folder is shown in the window: %s (read %q)", name, note))
	}
	r.s.Memory().SetFact("last.created", "folder", name, 0.95, "action", 0)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("made the folder %s in %s: it is there on disk and shown in the file manager window (%s)", name, dir, fm.Title))
}

// fileManagerCreateFile makes an empty file in the folder the file manager
// shows (or the folder named) the way a person does: the folder shown is
// verified first, the empty file is made in it (a file manager has no key for
// a new empty file — Thunar offers it only in its context menu, so the file
// is made on disk), and the file is checked to exist AND to be shown in the
// window.
func (r *Runner) fileManagerCreateFile(ctx context.Context, path, name string) error {
	fm := r.fileManagerWindow(ctx)
	if fm == nil {
		dir := path
		if dir == "" {
			dir = homeDir()
		}
		return r.touchOnHost(ctx, dir, name)
	}
	dir := path
	if dir == "" {
		dir = r.fmCurrentFolder(ctx, fm)
	}
	if dir == "" {
		return r.fail(ctx, fmt.Sprintf("the file manager is open but the folder it shows cannot be read (title %q): %s was not created anywhere else", fm.Title, name))
	}
	if path != "" {
		if cur, _, err := r.ensureFileManagerAt(ctx, path); err != nil {
			return r.fail(ctx, err.Error())
		} else {
			fm = cur
		}
	} else if ok, ev := r.fileManagerShows(ctx, *fm, dir); !ok {
		return r.fail(ctx, fmt.Sprintf("the file manager is not showing %s (%s): %s was not created elsewhere", dir, ev, name))
	}
	r.rememberFolder(dir)
	target := filepath.Join(dir, name)
	if st, err := os.Lstat(target); err == nil {
		if st.IsDir() {
			return r.fail(ctx, fmt.Sprintf("%s is a folder in %s, not a file: the file was not created", name, dir))
		}
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("the file %s already exists in %s", name, dir))
	}
	r.subtask(3, fmt.Sprintf("make the file %s in the file manager (in %s)", name, dir), true, nil)
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("make the empty file %s in %s (shown in the file manager): touch, then the file is looked for in the window", name, dir))
	if err := r.deps.Actuator.RunSync(ctx, "touch -- "+shellQuote(target)); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not make the file %s in %s: %v", name, dir, err))
	}
	deadline := scaledDeadline(4 * time.Second)
	exists := false
	for time.Now().Before(deadline) && ctx.Err() == nil {
		if st, err := os.Stat(target); err == nil && !st.IsDir() {
			exists = true
			break
		}
		sleepCtx(ctx, 150*time.Millisecond)
	}
	if !exists {
		return r.fail(ctx, fmt.Sprintf("the file %s did not appear in %s", name, dir))
	}
	if ok, note := r.fmWaitVisible(ctx, fm, name, 3*time.Second); !ok {
		return r.fail(ctx, fmt.Sprintf("the file %s was made on disk in %s but is not shown in the file manager window (%s)", name, dir, note))
	} else {
		r.event("met", "file", "", fmt.Sprintf("the file manager shows the file: %s (read %q)", name, note))
	}
	r.s.Memory().SetFact("last.created", "file", name, 0.95, "action", 0)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("made the file %s in %s: it is there on disk and shown in the file manager window (%s)", name, dir, fm.Title))
}

// touchOnHost makes an empty file on disk when no file manager is on screen:
// the file is made in the folder named (or the home folder) and checked.
func (r *Runner) touchOnHost(ctx context.Context, dir, name string) error {
	target := filepath.Join(dir, name)
	if st, err := os.Lstat(target); err == nil {
		if st.IsDir() {
			return r.fail(ctx, fmt.Sprintf("%s is a folder in %s, not a file: the file was not created", name, dir))
		}
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("the file %s already exists in %s", name, dir))
	}
	if st, err := os.Stat(dir); err != nil || !st.IsDir() {
		return r.fail(ctx, fmt.Sprintf("the folder %s is not there: %s was not created", dir, name))
	}
	r.event("act", "file", "", fmt.Sprintf("make the empty file %s (no file manager on screen): touch %s", name, target))
	if err := r.deps.Actuator.RunSync(ctx, "touch -- "+shellQuote(target)); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not make the file %s in %s: %v", name, dir, err))
	}
	if st, err := os.Stat(target); err != nil || st.IsDir() {
		return r.fail(ctx, fmt.Sprintf("the file %s was not found in %s after touch", name, dir))
	}
	r.s.Memory().SetFact("last.created", "file", name, 0.95, "action", 0)
	r.s.Memory().SetFact("last.folder", "folder", dir, 0.95, "action", 30*time.Minute)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("made the file %s in %s (touch succeeded and the file is there)", name, dir))
}

// fileManagerRename renames an entry the way a person does in the file
// manager: the item is selected with a click in the folder the window shows,
// F2 opens the rename field — in Thunar a dialog (Rename "drafts") which is
// expected, never an interruption — the new name is typed over the old one
// and confirmed, and the rename is verified on disk and on the window's
// captions.
func (r *Runner) fileManagerRename(ctx context.Context, path, oldName, newName string) error {
	oldBase, newBase := filepath.Base(oldName), filepath.Base(newName)
	dir := path
	absOld := strings.HasPrefix(oldName, "/") || strings.HasPrefix(oldName, "~/")
	absNew := strings.HasPrefix(newName, "/") || strings.HasPrefix(newName, "~/")
	if absOld {
		abs := filepath.Clean(expandPath(oldName))
		dir, oldBase = filepath.Dir(abs), filepath.Base(abs)
	} else if absNew {
		dir = filepath.Dir(filepath.Clean(expandPath(newName)))
	}
	if dir != "" {
		dir = filepath.Clean(expandPath(dir))
	}
	fm := r.fileManagerWindow(ctx)
	if fm == nil {
		if dir == "" {
			dir = homeDir()
		}
		return r.renameOnHost(ctx, filepath.Join(dir, oldBase), filepath.Join(dir, newBase))
	}
	if dir == "" {
		dir = r.fmCurrentFolder(ctx, fm)
	}
	if dir == "" {
		return r.fail(ctx, fmt.Sprintf("the file manager is open but the folder it shows cannot be read (title %q): nothing was renamed", fm.Title))
	}
	if path != "" || absOld || absNew {
		if cur, _, err := r.ensureFileManagerAt(ctx, dir); err != nil {
			return r.fail(ctx, err.Error())
		} else {
			fm = cur
		}
	} else if ok, ev := r.fileManagerShows(ctx, *fm, dir); !ok {
		return r.fail(ctx, fmt.Sprintf("the file manager is not showing %s (%s): nothing was renamed", dir, ev))
	}
	oldPath, newPath := filepath.Join(dir, oldBase), filepath.Join(dir, newBase)
	if oldBase == newBase {
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s is already called %s in %s", oldBase, newBase, dir))
	}
	st, err := os.Lstat(oldPath)
	if err != nil && path == "" && !absOld && !absNew {
		// The window may show another folder: the entry is looked for in the
		// folder it showed before, beside it, and home.
		for _, cand := range r.fmNearbyFolders(dir) {
			if cst, cerr := os.Lstat(filepath.Join(cand, oldBase)); cerr == nil {
				st, err = cst, nil
				dir = cand
				oldPath, newPath = filepath.Join(dir, oldBase), filepath.Join(dir, newBase)
				if cur, _, eerr := r.ensureFileManagerAt(ctx, dir); eerr == nil && cur != nil {
					fm = cur
				}
				break
			}
		}
	}
	if err != nil {
		return r.fail(ctx, fmt.Sprintf("%s is not in %s: nothing was renamed", oldBase, dir))
	}
	kind := "file"
	if st.IsDir() {
		kind = "folder"
	}
	if _, err := os.Lstat(newPath); err == nil {
		return r.fail(ctx, fmt.Sprintf("%s already exists in %s: %s was left as it is", newBase, dir, oldBase))
	}
	r.rememberFolder(dir)
	label, found := r.fmSelectItemIn(ctx, *fm, dir, oldBase)
	if !found {
		return r.fail(ctx, fmt.Sprintf("the %s %s is not shown in the file manager window (%s): nothing was renamed", kind, oldBase, fm.Title))
	}
	r.subtask(3, fmt.Sprintf("rename the %s %s to %s in the file manager", kind, oldBase, newBase), true, nil)
	cx, cy := label.Rect.Center()
	before := r.fmWindowIDs(ctx)
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("rename %s to %s in %s: selected %q at (%d,%d), F2, type the new name, Enter", oldBase, newBase, dir, strings.TrimSpace(label.Text), cx, cy))
	r.event("expect", "fm.rename-dialog", "", fmt.Sprintf("F2 opens the rename dialog for %s (expected: the new name %q is typed into it and confirmed)", oldBase, newBase))
	_ = r.deps.Actuator.TapKey(ctx, "f2", nil)
	dlg := r.fmWaitNewDialog(ctx, before, 2500*time.Millisecond)
	if dlg != nil {
		r.event("met", "fm.rename-dialog", "x11.windows", fmt.Sprintf("the rename dialog is open: %q (%s)", dlg.Title, dlg.Class), 0, 2500, 0)
	} else {
		// Some file managers rename in place (no dialog window): the field
		// is in the view.
		r.event("expect", "fm.rename-field", "", "no rename dialog window: the name is typed in place")
	}
	// The old name is selected in the entry: Ctrl+A makes sure of it, the
	// new name is typed over it, Enter confirms (Rename is the default).
	_ = r.deps.Actuator.TapKey(ctx, "a", []string{"ctrl"})
	sleepCtx(ctx, 80*time.Millisecond)
	if err := r.deps.Actuator.TypeText(ctx, newBase); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not type the new name %s: %v", newBase, err))
	}
	sleepCtx(ctx, 120*time.Millisecond)
	_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
	// The rename is done when the old name is gone and the new one is there
	// on disk.
	deadline := scaledDeadline(5 * time.Second)
	done, retried := false, false
	for time.Now().Before(deadline) && ctx.Err() == nil {
		_, oldErr := os.Lstat(oldPath)
		_, newErr := os.Lstat(newPath)
		if oldErr != nil && newErr == nil {
			done = true
			break
		}
		if !retried && time.Since(deadline.Add(-5*time.Second)) > 1500*time.Millisecond {
			retried = true
			if dlg != nil && r.fmDialogOpen(ctx, dlg.ID) {
				_ = r.deps.Actuator.TapKey(ctx, "enter", nil) // a confirmation still waiting
			}
		}
		sleepCtx(ctx, 200*time.Millisecond)
	}
	if !done {
		if dlg != nil && r.fmDialogOpen(ctx, dlg.ID) {
			return r.fail(ctx, fmt.Sprintf("the rename dialog stayed open: %s was not renamed to %s", oldBase, newBase))
		}
		if _, err := os.Lstat(oldPath); err == nil {
			return r.fail(ctx, fmt.Sprintf("%s is still called %s in %s: it was not renamed", oldBase, oldBase, dir))
		}
		return r.fail(ctx, fmt.Sprintf("%s is gone but %s is not in %s: the rename did not land where expected", oldBase, newBase, dir))
	}
	// What the window shows: the new caption is read in the file area.
	if ok, note := r.fmWaitVisible(ctx, fm, newBase, 3*time.Second); !ok {
		return r.fail(ctx, fmt.Sprintf("%s was renamed to %s on disk, but %s is not read in the file manager window (%s)", oldBase, newBase, newBase, note))
	} else {
		r.event("met", "fm.rename-dialog", "", fmt.Sprintf("the renamed %s is shown in the window (read %q)", newBase, note))
	}
	r.s.Memory().SetFact("last.renamed", "file", newBase, 0.95, "action", 0)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("renamed the %s %s to %s in %s: %s is gone, %s is there on disk and shown in the file manager window (%s)", kind, oldBase, newBase, dir, oldBase, newBase, fm.Title))
}

// renameOnHost renames an entry on disk when no file manager is on screen,
// checked afterwards.
func (r *Runner) renameOnHost(ctx context.Context, oldPath, newPath string) error {
	st, err := os.Lstat(oldPath)
	if err != nil {
		return r.fail(ctx, fmt.Sprintf("%s is not there: nothing was renamed", oldPath))
	}
	kind := "file"
	if st.IsDir() {
		kind = "folder"
	}
	if _, err := os.Lstat(newPath); err == nil {
		return r.fail(ctx, fmt.Sprintf("%s already exists: %s was not renamed", newPath, oldPath))
	}
	r.event("act", "file", "", fmt.Sprintf("rename %s to %s (no file manager on screen): mv", oldPath, newPath))
	if err := os.Rename(oldPath, newPath); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not rename %s to %s: %v", oldPath, newPath, err))
	}
	if _, err := os.Lstat(oldPath); err == nil {
		return r.fail(ctx, fmt.Sprintf("%s is still there after the rename", oldPath))
	}
	if _, err := os.Lstat(newPath); err != nil {
		return r.fail(ctx, fmt.Sprintf("%s is not there after the rename", newPath))
	}
	r.s.Memory().SetFact("last.renamed", "file", filepath.Base(newPath), 0.95, "action", 0)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("renamed the %s %s to %s (no file manager on screen: renamed on disk and checked)", kind, oldPath, filepath.Base(newPath)))
}

// fileManagerDelete deletes an entry the way a person does in the file
// manager: the item is selected with a click in the folder the window shows,
// Delete removes it — the confirmation dialog (Thunar's Attention: "Are you
// sure that you want to permanently delete…?") is expected, never an
// interruption, and is confirmed — and the entry is checked to be gone from
// disk and from the window.
func (r *Runner) fileManagerDelete(ctx context.Context, path, name string) error {
	base := filepath.Base(name)
	dir := path
	absName := strings.HasPrefix(name, "/") || strings.HasPrefix(name, "~/")
	if absName {
		abs := filepath.Clean(expandPath(name))
		dir, base = filepath.Dir(abs), filepath.Base(abs)
	}
	if dir != "" {
		dir = filepath.Clean(expandPath(dir))
	}
	fm := r.fileManagerWindow(ctx)
	if fm == nil {
		if dir == "" && !absName {
			// The entry may be on the desktop, in the folder the file manager
			// showed last, in the terminal's folder or in home: "delete foo
			// dir" when foo is the folder on the desktop.
			if c := r.findEntryFolder(base, r.fmNearbyFolders(homeDir())); c != "" {
				dir = c
			}
		}
		if dir == "" {
			dir = homeDir()
		}
		if !r.deps.BehindTheScenes && r.deps.Actuator != nil && r.deps.Windows != nil {
			if cur, _, err := r.ensureFileManagerAt(ctx, dir); err == nil && cur != nil {
				fm = cur
			} else {
				r.event("judge", "desktop.file-manager", "", "the file manager could not be opened to delete visibly: deleting on disk instead")
			}
		}
		if fm == nil {
			return r.deleteOnHost(ctx, filepath.Join(dir, base))
		}
	}
	if dir == "" {
		dir = r.fmCurrentFolder(ctx, fm)
	}
	if dir == "" {
		return r.fail(ctx, fmt.Sprintf("the file manager is open but the folder it shows cannot be read (title %q): nothing was deleted", fm.Title))
	}
	if path != "" || absName {
		if cur, _, err := r.ensureFileManagerAt(ctx, dir); err != nil {
			return r.fail(ctx, err.Error())
		} else {
			fm = cur
		}
	} else if ok, ev := r.fileManagerShows(ctx, *fm, dir); !ok {
		return r.fail(ctx, fmt.Sprintf("the file manager is not showing %s (%s): nothing was deleted", dir, ev))
	}
	target := filepath.Join(dir, base)
	st, err := os.Lstat(target)
	if err != nil && path == "" && !absName {
		// The window may show another folder: the entry is looked for in the
		// folder it showed before, beside it, and home.
		for _, cand := range r.fmNearbyFolders(dir) {
			if cst, cerr := os.Lstat(filepath.Join(cand, base)); cerr == nil {
				st, err = cst, nil
				dir = cand
				target = filepath.Join(dir, base)
				if cur, _, eerr := r.ensureFileManagerAt(ctx, dir); eerr == nil && cur != nil {
					fm = cur
				}
				break
			}
		}
	}
	if err != nil {
		if trashHasEntry(base) {
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s is not in %s any more: it is already in the trash (~/.local/share/Trash/files/%s)", base, dir, base))
		}
		if r.deleteObjectWasPronoun() {
			return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s is not in %s any more: it was already deleted (there is nothing left to move to the trash)", base, dir))
		}
		return r.fail(ctx, fmt.Sprintf("%s is not in %s: nothing was deleted", base, dir))
	}
	kind := "file"
	if st.IsDir() {
		kind = "folder"
	}
	r.rememberFolder(dir)
	// "delete notes.md to trash", "move budget.csv to trash": where the
	// desktop has no trash backend (no gvfs: Thunar's Delete is permanent
	// and it has no Trash place), the entry is put into the freedesktop
	// trash folder itself instead of being deleted for good.
	if reTrashTailReq.MatchString(strings.ToLower(r.deps.Request)) && !trashBackendInstalled() {
		label, found := r.fmSelectItemIn(ctx, *fm, dir, base)
		if !found {
			return r.fail(ctx, fmt.Sprintf("the %s %s is not shown in the file manager window (%s): nothing was moved to the trash", kind, base, fm.Title))
		}
		_ = label
		r.subtask(3, fmt.Sprintf("move the %s %s to the trash (%s)", kind, base, dir), true, nil)
		dest, terr := trashMove(target)
		if terr != nil {
			return r.fail(ctx, fmt.Sprintf("could not move the %s %s to the trash: %v", kind, base, terr))
		}
		r.event("act", "desktop.file-manager", "", fmt.Sprintf("move %s to the trash folder %s (this file manager has no Move to Trash: no trash backend): %s -> %s", base, filepath.Dir(dest), target, dest))
		// The file manager no longer lists it: the view is refreshed and the
		// caption read to be gone.
		_ = r.deps.Actuator.TapKey(ctx, "f5", nil)
		sleepCtx(ctx, 500*time.Millisecond)
		if ok, note := r.fmWaitGone(ctx, fm, base, 3*time.Second); !ok {
			return r.fail(ctx, fmt.Sprintf("%s was moved to the trash (%s) but is still read in the file manager window (%s)", base, dest, note))
		}
		r.s.Memory().SetFact("last.deleted", "file", base, 0.95, "action", 0)
		return r.finish(executionengine.StatusCompleted, fmt.Sprintf("moved the %s %s from %s to the trash (%s): this desktop's file manager has no Move to Trash (no trash backend), so the trash folder was used and its window no longer lists it", kind, base, dir, dest))
	}
	label, found := r.fmSelectItemIn(ctx, *fm, dir, base)
	if !found {
		return r.fail(ctx, fmt.Sprintf("the %s %s is not shown in the file manager window (%s): nothing was deleted", kind, base, fm.Title))
	}
	r.subtask(3, fmt.Sprintf("delete the %s %s in the file manager", kind, base), true, nil)
	cx, cy := label.Rect.Center()
	before := r.fmWindowIDs(ctx)
	r.event("act", "desktop.file-manager", "", fmt.Sprintf("delete the %s %s in %s: selected %q at (%d,%d), Delete, confirm if asked", kind, base, dir, strings.TrimSpace(label.Text), cx, cy))
	r.event("expect", "fm.delete-confirmation", "", fmt.Sprintf("Delete asks to confirm deleting %s (expected: the confirmation is confirmed, never dismissed)", base))
	_ = r.deps.Actuator.TapKey(ctx, "delete", nil)
	dlg := r.fmWaitNewDialog(ctx, before, 1800*time.Millisecond)
	if dlg != nil {
		r.event("met", "fm.delete-confirmation", "x11.windows", fmt.Sprintf("the delete confirmation is open: %q (%s)", dlg.Title, dlg.Class), 0, 1800, 0)
		sleepCtx(ctx, 200*time.Millisecond)
		// Delete is the default button of the confirmation (Thunar's
		// Attention dialog focuses Delete): Enter confirms.
		_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
	}
	// Gone from disk: a moment is given, and a confirmation still waiting
	// is confirmed once more.
	deadline := scaledDeadline(6 * time.Second)
	gone, retried := false, false
	for time.Now().Before(deadline) && ctx.Err() == nil {
		if _, err := os.Lstat(target); err != nil {
			gone = true
			break
		}
		if dlg != nil && !retried && time.Since(deadline.Add(-6*time.Second)) > 1500*time.Millisecond {
			retried = true
			if r.fmDialogOpen(ctx, dlg.ID) {
				_ = r.deps.Actuator.TapKey(ctx, "enter", nil)
			}
		}
		sleepCtx(ctx, 200*time.Millisecond)
	}
	if !gone {
		if dlg != nil && r.fmDialogOpen(ctx, dlg.ID) {
			return r.fail(ctx, fmt.Sprintf("the delete confirmation stayed open: %s was not deleted", base))
		}
		return r.fail(ctx, fmt.Sprintf("%s is still in %s: it was not deleted", base, dir))
	}
	// Gone from the window too: no caption in the file area reads as it.
	if ok, note := r.fmWaitGone(ctx, fm, base, 3*time.Second); !ok {
		return r.fail(ctx, fmt.Sprintf("%s was deleted from %s on disk but is still read in the file manager window (%s)", base, dir, note))
	}
	r.s.Memory().SetFact("last.deleted", "file", base, 0.95, "action", 0)
	where := ""
	if trashHasEntry(base) {
		where = fmt.Sprintf(" (moved to the trash: ~/.local/share/Trash/files/%s)", base)
	}
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("deleted the %s %s from %s: it is gone from disk and no longer shown in the file manager window (%s)%s", kind, base, dir, fm.Title, where))
}

// deleteOnHost deletes an entry on disk when no file manager is on screen,
// checked afterwards.
func (r *Runner) deleteOnHost(ctx context.Context, target string) error {
	st, err := os.Lstat(target)
	if err != nil {
		return r.fail(ctx, fmt.Sprintf("%s is not there: nothing was deleted", target))
	}
	if st.IsDir() {
		if names := dirNames(target); len(names) > 0 {
			return r.fail(ctx, fmt.Sprintf("the folder %s is not empty (%d entries): deleting it and its content needs the file manager or the terminal", target, len(names)))
		}
		if err := os.Remove(target); err != nil {
			return r.fail(ctx, fmt.Sprintf("could not delete the folder %s: %v", target, err))
		}
	} else if err := os.Remove(target); err != nil {
		return r.fail(ctx, fmt.Sprintf("could not delete %s: %v", target, err))
	}
	if _, err := os.Lstat(target); err == nil {
		return r.fail(ctx, fmt.Sprintf("%s is still there after deleting it", target))
	}
	r.s.Memory().SetFact("last.deleted", "file", filepath.Base(target), 0.95, "action", 0)
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("deleted %s (no file manager on screen: deleted on disk and checked)", target))
}

// ---- What the file manager window shows -------------------------------------

// fmIsDialog reports whether a window manager entry is a dialog of a
// program (a prompt, a confirmation, a name entry) rather than its main
// window: by its window type or its modal flag.
func fmIsDialog(w x11Window) bool {
	if w.Modal {
		return true
	}
	t := strings.ToLower(w.Type)
	if i := strings.LastIndex(t, "_"); i >= 0 && strings.HasPrefix(t, "_net_") {
		t = t[i+1:]
	}
	for _, k := range []string{"dialog", "utility", "popup", "notification", "splash"} {
		if strings.Contains(t, k) {
			return true
		}
	}
	return false
}

// fmLabel is one text read off the file manager's file area (an entry's
// caption or a row's name).
type fmLabel struct {
	Text string
	Rect Rect
}

// fmFileAreaLabels reads the captions drawn in the file manager's file area:
// below its toolbar, right of the places sidebar, above the status bar. Only
// the area is probed (a whole-screen look at every label is slow) and the
// text is read with the geometric letter reader.
func (r *Runner) fmFileAreaLabels(ctx context.Context, fm x11Window) []fmLabel {
	// A fresh frame: the view was just changed (a click, a key, a file made)
	// and a cached frame would show the folder as it was before.
	obs := r.observe(ctx, false, time.Now())
	if obs == nil {
		return nil
	}
	return r.fmFileAreaLabelsIn(ctx, obs, fm)
}

func (r *Runner) fmFileAreaLabelsIn(ctx context.Context, obs *Observation, fm x11Window) []fmLabel {
	wr := fm.rect().Clamp(obs.W, obs.H)
	if wr.W() < 200 || wr.H() < 150 {
		return nil
	}
	area := Rect{X0: wr.X0 + 180, Y0: wr.Y0 + 100, X1: wr.X1, Y1: wr.Y1 - 30}
	if area.W() < 60 || area.H() < 40 {
		return nil
	}
	return r.textLabelsIn(obs, area)
}

// textLabelsIn reads the text drawn in a region of the frame: the text
// prober's glyph segments plus the word-sized runs its shape test drops, each
// read with the geometric letter reader. Any region of a window (the file
// area, a menu bar, an open menu) is read the same way.
func (r *Runner) textLabelsIn(obs *Observation, area Rect) []fmLabel {
	if obs == nil || area.Empty() {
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
	// The text prober's glyph shape test drops a word whose letters touch:
	// at 12px "reports" or "drafts" is one wide segment. A caption like that
	// is read from its line band's segments as well (a short line, one
	// word-sized run, twice as wide as high).
	bg := regionColor(px, area)
	for _, band := range textBands(px, area, bg) {
		if band.H() < 6 || band.H() > 26 {
			continue
		}
		sp := px.bandProfile(band, bg, 60)
		for _, sg := range px.segments(sp, 0) {
			w, h := sg.X1-sg.X0+1, sg.YMax-sg.YMin+1
			if w <= 34 || w > 240 || h < 6 || h > 24 || w < h*2 {
				continue
			}
			rct := Rect{X0: sg.X0 - 1, Y0: band.Y0, X1: sg.X1 + 2, Y1: band.Y1}.Clamp(obs.W, obs.H)
			dup := false
			for _, e := range evs {
				if e != nil && e.Rect.IoU(rct) >= 0.5 {
					dup = true
					break
				}
			}
			if dup {
				continue
			}
			evs = append(evs, &Evidence{ConceptID: "desktop.label", ProberID: "pixel.text", Conf: 0.6, Rect: rct})
		}
	}
	lpx := &Pixels{obs: obs, prober: "pixel.letters"}
	vocab := r.s.words()
	var out []fmLabel
	for _, e := range evs {
		if e == nil || e.Rect.Empty() {
			continue
		}
		rd := readLine(lpx, e.Rect, vocab)
		txt := strings.TrimSpace(rd.Text)
		if txt == "" {
			continue
		}
		out = append(out, fmLabel{Text: txt, Rect: e.Rect})
	}
	return out
}

// fmClearSelection clears the selection and the focus ring of the view: a
// selected caption is drawn white on the selection highlight and a focused
// one has a dotted ring around it, and neither can be read by the letter
// reader. A click on an empty spot of the file area does both (a person
// clicks in the empty space to deselect); where the folder has no empty spot
// Escape unselects (Thunar: unselect-all-files).
func (r *Runner) fmClearSelection(ctx context.Context, fm x11Window) {
	if r.deps.Actuator == nil {
		return
	}
	if obs := r.observe(ctx, false, time.Now()); obs != nil {
		wr := fm.rect().Clamp(obs.W, obs.H)
		area := Rect{X0: wr.X0 + 180, Y0: wr.Y0 + 100, X1: wr.X1, Y1: wr.Y1 - 30}
		if area.W() > 60 && area.H() > 40 {
			if x, y, ok := r.fmEmptyPoint(obs, area); ok {
				_ = r.deps.Actuator.Click(ctx, x, y)
				sleepCtx(ctx, 180*time.Millisecond)
				return
			}
		}
	}
	_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
	sleepCtx(ctx, 180*time.Millisecond)
}

// fmEmptyPoint finds a spot in the file area with no ink around it (empty
// space of the view). It tries a few places from the lower half upward.
func (r *Runner) fmEmptyPoint(obs *Observation, area Rect) (int, int, bool) {
	px := &Pixels{obs: obs, prober: "pixel.fm"}
	bg := regionColor(px, area)
	for _, f := range [][2]float64{{0.8, 0.8}, {0.5, 0.8}, {0.2, 0.8}, {0.8, 0.55}, {0.5, 0.55}, {0.2, 0.55}, {0.8, 0.35}, {0.5, 0.35}, {0.2, 0.35}, {0.8, 0.15}, {0.5, 0.15}, {0.2, 0.15}} {
		x := area.X0 + int(float64(area.W())*f[0])
		y := area.Y0 + int(float64(area.H())*f[1])
		clear := true
		for dy := -18; dy <= 18 && clear; dy += 6 {
			for dx := -18; dx <= 18; dx += 6 {
				xx, yy := x+dx, y+dy
				if xx < area.X0 || xx >= area.X1 || yy < area.Y0 || yy >= area.Y1 {
					continue
				}
				if dist(px.At(xx, yy), bg) > 40 {
					clear = false
					break
				}
			}
		}
		if clear {
			return x, y, true
		}
	}
	return 0, 0, false
}

// fmWindowIDs is the set of windows the window manager lists now.
func (r *Runner) fmWindowIDs(ctx context.Context) map[uint32]bool {
	set := map[uint32]bool{}
	obs := r.observe(ctx, false)
	if obs == nil {
		return set
	}
	for _, w := range x11WindowsOf(obs) {
		set[w.ID] = true
	}
	return set
}

// fmWaitNewDialog waits for a dialog window that was not listed before — the
// dialog a way opens (the rename dialog, a delete confirmation, a name
// entry). It returns nil when none appeared in time.
func (r *Runner) fmWaitNewDialog(ctx context.Context, before map[uint32]bool, timeout time.Duration) *x11Window {
	deadline := scaledDeadline(timeout)
	for {
		if obs := r.observe(ctx, false, time.Now()); obs != nil {
			for _, w := range x11WindowsOf(obs) {
				if before[w.ID] || !w.app() || w.Minimized || w.Width <= 0 || w.Height <= 0 {
					continue
				}
				if fmIsDialog(w) || isDialogWindow(w) {
					ww := w
					return &ww
				}
			}
		}
		if time.Now().After(deadline) || ctx.Err() != nil {
			return nil
		}
		sleepCtx(ctx, 150*time.Millisecond)
	}
}

// fmDialogOpen reports whether the window manager still lists the dialog.
func (r *Runner) fmDialogOpen(ctx context.Context, id uint32) bool {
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

// fmSelectItem selects an entry of the folder shown the way a person does:
// the view is unselected (so captions are readable), the caption naming the
// entry is read in the file area and clicked. It returns the label read and
// whether the entry was found on screen.
func (r *Runner) fmSelectItem(ctx context.Context, fm x11Window, item string) (fmLabel, bool) {
	return r.fmSelectItemIn(ctx, fm, "", item)
}

// fmSelectItemIn selects the caption of the entry item of folder dir in the
// file manager. With the folder on disk known, a caption is the entry it
// reads closest to: another file's name can read as a similar name
// ("agendas.txt" and "taxes.txt" share most of their letters), so the
// folder's own entries decide which caption is the file named — never a
// caption that is a better reading of another entry.
func (r *Runner) fmSelectItemIn(ctx context.Context, fm x11Window, dir, item string) (fmLabel, bool) {
	if r.deps.Actuator == nil {
		return fmLabel{}, false
	}
	pick := func(labels []fmLabel) (fmLabel, bool) {
		return fmPickLabelFor(labels, dir, item)
	}
	// The file manager's window has to be in front for the click on the
	// caption to reach it (an editor or a terminal may cover it).
	r.focusWindow(ctx, fm)
	r.fmClearSelection(ctx, fm)
	label, ok := pick(r.fmFileAreaLabels(ctx, fm))
	if !ok {
		// A re-read after a refresh: a caption can be cut short or misread
		// once.
		_ = r.deps.Actuator.TapKey(ctx, "f5", nil)
		sleepCtx(ctx, 350*time.Millisecond)
		r.fmClearSelection(ctx, fm)
		label, ok = pick(r.fmFileAreaLabels(ctx, fm))
	}
	if !ok {
		// The folder may hold more entries than fit in the window (a crowded
		// folder): the view is scrolled a page at a time until the caption is
		// in view, the way a person scrolls down to find a file.
		label, ok = r.fmScrollFindIn(ctx, fm, dir, item)
	}
	if !ok {
		return fmLabel{}, false
	}
	cx, cy := label.Rect.Center()
	_ = r.deps.Actuator.Click(ctx, cx, cy)
	sleepCtx(ctx, 250*time.Millisecond)
	return label, true
}

// fmPickLabelFor picks, among the captions read off the file manager, the
// one that names the entry item of the folder dir: when the folder is known
// on disk every caption is matched to the folder's own entries (the closest
// one), and only the caption that is that entry is taken.
func fmPickLabelFor(labels []fmLabel, dir, item string) (fmLabel, bool) {
	want := normalizeName(item)
	if dir == "" || want == "" {
		return fmFindReadLabel(labels, item)
	}
	entries, err := os.ReadDir(dir)
	if err != nil || len(entries) == 0 {
		return fmFindReadLabel(labels, item)
	}
	best := fmLabel{}
	bestScore := -1
	for _, l := range labels {
		got := entryNameFor(l.Text, entries)
		if got == "" || normalizeName(got) != want {
			continue
		}
		if sc := lcsLen(normalizeName(l.Text), want); sc > bestScore {
			best, bestScore = l, sc
		}
	}
	return best, bestScore >= 0
}

// fmScrollFind scrolls the file manager's view down a page at a time looking
// for the caption of an entry that is below the fold of a crowded folder.
// The view is left scrolled back to the top when the entry is not found (and
// the found caption's screen position is what is clicked).
func (r *Runner) fmScrollFindIn(ctx context.Context, fm x11Window, dir, item string) (fmLabel, bool) {
	if r.deps.Actuator == nil || fm.Width < 200 || fm.Height < 150 {
		return fmLabel{}, false
	}
	wr := fm.rect()
	area := Rect{X0: wr.X0 + 180, Y0: wr.Y0 + 100, X1: wr.X1, Y1: wr.Y1 - 30}
	if area.W() < 60 || area.H() < 40 {
		return fmLabel{}, false
	}
	cx, cy := area.Center()
	_ = r.deps.Actuator.MoveTo(ctx, cx, cy)
	// The view may still be scrolled down from an earlier look at a crowded
	// folder: go back to the top first, so the entries above the fold are
	// seen (a person scrolls up to look for a file they cannot see).
	for page := 0; page < 4; page++ {
		if ctx.Err() != nil {
			return fmLabel{}, false
		}
		if err := r.deps.Actuator.Scroll(ctx, cx, cy, 8); err != nil {
			break
		}
		sleepCtx(ctx, 200*time.Millisecond)
	}
	r.fmClearSelection(ctx, fm)
	if labels := r.fmFileAreaLabels(ctx, fm); len(labels) > 0 {
		if l, ok := fmPickLabelFor(labels, dir, item); ok {
			return l, true
		}
	}
	// The set of captions read (not their exact reading): a view that does
	// not move any more has reached the end of the folder, even when the
	// letter reader slips on a letter from one frame to the next.
	captionSet := func(labels []fmLabel) string {
		var ns []string
		for _, l := range labels {
			if n := normalizeName(l.Text); n != "" {
				ns = append(ns, n)
			}
		}
		sort.Strings(ns)
		return strings.Join(ns, ",")
	}
	prev := ""
	stalled := 0
	for page := 0; page < 12; page++ {
		if ctx.Err() != nil {
			return fmLabel{}, false
		}
		if err := r.deps.Actuator.Scroll(ctx, cx, cy, -4); err != nil {
			break
		}
		sleepCtx(ctx, 650*time.Millisecond)
		r.fmClearSelection(ctx, fm)
		labels := r.fmFileAreaLabels(ctx, fm)
		cur := fmLabelSummary(labels)
		r.event("explore", "desktop.file-manager", "pixel.letters", fmt.Sprintf("scrolled down (page %d) looking for %s: captions read: %s", page+1, item, cur))
		if l, ok := fmPickLabelFor(labels, dir, item); ok {
			return l, true
		}
		set := captionSet(labels)
		if set == prev {
			stalled++
			if stalled >= 2 {
				break // the view does not move any more: the end of the folder
			}
		} else {
			stalled = 0
		}
		prev = set
	}
	// Back to the top of the folder: the next look starts where a person
	// expects it.
	for page := 0; page < 3; page++ {
		if ctx.Err() != nil {
			break
		}
		if err := r.deps.Actuator.Scroll(ctx, cx, cy, 6); err != nil {
			break
		}
		sleepCtx(ctx, 250*time.Millisecond)
	}
	sleepCtx(ctx, 300*time.Millisecond)
	r.fmClearSelection(ctx, fm)
	return fmLabel{}, false
}

// fmWaitVisible waits until the entry's caption is read in the file manager
// window (unselecting first; refreshing the view once when it is not read).
func (r *Runner) fmWaitVisible(ctx context.Context, fm *x11Window, name string, timeout time.Duration) (bool, string) {
	deadline := scaledDeadline(timeout)
	refreshed := false
	last := ""
	for time.Now().Before(deadline) && ctx.Err() == nil {
		cur := r.fileManagerWindow(ctx)
		if cur == nil {
			cur = fm
		}
		if cur == nil {
			return false, "no file manager window"
		}
		r.fmClearSelection(ctx, *cur)
		labels := r.fmFileAreaLabels(ctx, *cur)
		last = fmLabelSummary(labels)
		if l, ok := fmFindReadLabel(labels, name); ok {
			return true, l.Text
		}
		if !refreshed && time.Since(deadline.Add(-timeout)) > timeout/2 {
			refreshed = true
			_ = r.deps.Actuator.TapKey(ctx, "f5", nil) // refresh the view
			sleepCtx(ctx, 350*time.Millisecond)
		} else {
			sleepCtx(ctx, 300*time.Millisecond)
		}
	}
	return false, "captions read: " + last
}

// fmWaitGone waits until no caption in the file manager window reads as the
// entry any more.
func (r *Runner) fmWaitGone(ctx context.Context, fm *x11Window, name string, timeout time.Duration) (bool, string) {
	deadline := scaledDeadline(timeout)
	refreshed := false
	last := ""
	for time.Now().Before(deadline) && ctx.Err() == nil {
		cur := r.fileManagerWindow(ctx)
		if cur == nil {
			cur = fm
		}
		if cur == nil {
			return false, "no file manager window"
		}
		r.fmClearSelection(ctx, *cur)
		labels := r.fmFileAreaLabels(ctx, *cur)
		last = fmLabelSummary(labels)
		if l, still := fmFindReadLabel(labels, name); !still {
			return true, name
		} else {
			last = fmt.Sprintf("%q still read", l.Text)
		}
		if !refreshed && time.Since(deadline.Add(-timeout)) > timeout/2 {
			refreshed = true
			_ = r.deps.Actuator.TapKey(ctx, "f5", nil) // refresh the view
			sleepCtx(ctx, 350*time.Millisecond)
		} else {
			sleepCtx(ctx, 300*time.Millisecond)
		}
	}
	return false, "captions read: " + last
}

// fmLabelSummary joins the captions read into a short line for a note.
func fmLabelSummary(labels []fmLabel) string {
	if len(labels) == 0 {
		return "(none)"
	}
	var parts []string
	for _, l := range labels {
		if len(parts) >= 12 {
			parts = append(parts, "…")
			break
		}
		parts = append(parts, strings.TrimSpace(l.Text))
	}
	return strings.Join(parts, ", ")
}

// fmFindReadLabel finds the caption that reads as name: the closest reading
// when more than one fits.
func fmFindReadLabel(labels []fmLabel, name string) (fmLabel, bool) {
	want := normalizeName(name)
	best := fmLabel{}
	bestScore := -1
	for _, l := range labels {
		if !nameReadMatch(l.Text, name) {
			continue
		}
		if sc := lcsLen(normalizeName(l.Text), want); sc > bestScore {
			best, bestScore = l, sc
		}
	}
	return best, bestScore >= 0
}

// normalizeName keeps only the letters and digits of a name read off the
// screen (a misread space or punctuation does not matter).
func normalizeName(s string) string {
	var b strings.Builder
	for _, r := range strings.ToLower(s) {
		if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') {
			b.WriteRune(r)
		}
	}
	return b.String()
}

// nameReadMatch reports whether a caption read off the screen names want:
// the same after normalization, one containing the other, or a close reading
// (the geometric letter reader misses or misreads a letter now and then).
func nameReadMatch(read, want string) bool {
	a, b := normalizeName(read), normalizeName(want)
	if a == "" || b == "" {
		return false
	}
	if a == b {
		return true
	}
	// A caption is about the length of the name: a warning line or a menu
	// label is not one ("... may harm your system" is not junk.txt).
	if len(a) > len(b)*2+2 {
		return false
	}
	if len(a) >= 3 && len(b) >= 4 && (strings.Contains(a, b) || strings.Contains(b, a)) {
		return true
	}
	if len(a) >= 3 && len(b) >= 4 {
		if lcs := lcsLen(a, b); float64(lcs) >= 0.6*float64(len(b)) {
			return true
		}
	}
	return false
}

// lcsLen is the length of the longest common subsequence of two short
// strings (how much of one reading the other still reads as).
func lcsLen(a, b string) int {
	if a == "" || b == "" {
		return 0
	}
	ra, rb := []rune(a), []rune(b)
	prev := make([]int, len(rb)+1)
	cur := make([]int, len(rb)+1)
	for i := 1; i <= len(ra); i++ {
		for j := 1; j <= len(rb); j++ {
			switch {
			case ra[i-1] == rb[j-1]:
				cur[j] = prev[j-1] + 1
			case prev[j] >= cur[j-1]:
				cur[j] = prev[j]
			default:
				cur[j] = cur[j-1]
			}
		}
		prev, cur = cur, prev
		for j := range cur {
			cur[j] = 0
		}
	}
	return prev[len(rb)]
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
	deadline := scaledDeadline(3 * time.Second)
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
// python repl", "open a python shell", "start python") — a terminal running
// python3, its ">>>" prompt read off the screen is the proof it is up — or
// exits it ("exit repl", "close repl", "quit python"): exit() is typed at the
// >>> prompt and the shell prompt coming back is the proof it closed.
func (r *Runner) interpreterStep(ctx context.Context, res *Resolution) (bool, error) {
	if res == nil || r.deps.Actuator == nil {
		return false, nil
	}
	prog := res.ActOn
	if prog == "" {
		prog = res.ConceptID
	}
	if !r.isInterpreter(prog) {
		return false, nil
	}
	if res.ActionID == "act.close" {
		return r.closeInterpreterREPL(ctx, prog)
	}
	if res.ActionID != "act.open" {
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
	deadline := scaledDeadline(10 * time.Second)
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

// replTerminalOnScreen finds the terminal window that shows a ">>>" prompt:
// the visible terminals first, then (a terminal may be covered by another
// window, whose pixels would be read instead) each terminal window brought
// to the front and looked at again.
func (r *Runner) replTerminalOnScreen(ctx context.Context) (*Observation, *x11Window) {
	if obs := r.observe(ctx, false); obs != nil {
		for _, w := range r.terminalWindowsIn(obs) {
			ww := w
			if replPromptLine(obs, &ww) != "" {
				return obs, &ww
			}
		}
	}
	for _, w := range r.terminalWindows(ctx) {
		ww := w
		cur := r.raiseTerminal(ctx, &ww)
		if cur == nil {
			cur = &ww
		}
		if obs := r.observe(ctx, false); obs != nil && replPromptLine(obs, cur) != "" {
			return obs, cur
		}
	}
	return nil, nil
}

// closeInterpreterREPL exits the interactive prompt a terminal is running
// ("exit repl", "close repl", "quit python"): exit() is typed at the >>>
// prompt of the terminal that shows it, and the shell prompt coming back
// with the >>> prompt gone is the proof the REPL really closed. A REPL whose
// prompt is still on screen when the wait ends is reported as not closed —
// never as done.
func (r *Runner) closeInterpreterREPL(ctx context.Context, prog string) (bool, error) {
	obs, term := r.replTerminalOnScreen(ctx)
	if term == nil || obs == nil {
		return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("no %s REPL is running in the terminal: no >>> prompt is on screen", shortName(prog)))
	}
	if cur := r.raiseTerminal(ctx, term); cur != nil {
		term = cur
	}
	if wide := r.widenTerminal(ctx); wide != nil && wide.ID == term.ID {
		term = wide
	}
	tr := term.rect()
	tx, ty := tr.X0+tr.W()/2, tr.Y1-max(24, tr.H()/10)
	r.event("act", "python.repl", "desktop.terminal", fmt.Sprintf("exit the %s REPL in the terminal: type exit() at the >>> prompt", shortName(prog)))
	r.subtask(3, "type exit() at the >>> prompt", true, nil)
	r.lastActionAt = time.Now()
	defer func() { r.lastActionAt = time.Now() }()
	_ = r.deps.Actuator.Click(ctx, tx, ty)
	sleepCtx(ctx, 200*time.Millisecond)
	if err := r.deps.Actuator.TypeText(ctx, "exit()"); err != nil {
		return true, r.fail(ctx, fmt.Sprintf("could not type exit() at the >>> prompt: %v", err))
	}
	if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
		return true, r.fail(ctx, fmt.Sprintf("could not press Enter at the >>> prompt: %v", err))
	}
	// Python ends after exit() and the shell draws its prompt on the line
	// below: the REPL has closed when the shell prompt is the terminal's last
	// line and the >>> prompt is gone.
	deadline := scaledDeadline(10 * time.Second)
	still := ""
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 300*time.Millisecond)
		o := r.observe(ctx, false)
		if o == nil {
			continue
		}
		cur := r.terminalByIDIn(o, term.ID)
		if cur == nil {
			cur = r.visibleTerminalIn(o)
		}
		if cur == nil {
			continue
		}
		term = cur
		if l := replPromptLine(o, term); l != "" {
			still = l
			continue
		}
		if r.terminalAtPrompt(o, term) {
			r.s.Memory().SetFact("last.opened", "", "", 0.5, "action", 0)
			return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("exited the %s REPL: exit() was typed at the >>> prompt and the shell prompt is back in the terminal", shortName(prog)))
		}
	}
	if still != "" {
		return true, r.fail(ctx, fmt.Sprintf("exit() was typed at the >>> prompt but the %s REPL is still running: the >>> prompt is still on the screen (%q)", shortName(prog), strings.TrimSpace(still)))
	}
	return true, r.fail(ctx, fmt.Sprintf("exit() was typed at the >>> prompt but the shell prompt did not come back: the %s REPL could not be confirmed closed", shortName(prog)))
}

// desktopFolderPath is where the desktop's icons live (the desktop folder:
// ~/Desktop on Xfce, XDG_DESKTOP_DIR when the session sets it).
func desktopFolderPath() string {
	if p := strings.TrimSpace(os.Getenv("XDG_DESKTOP_DIR")); p != "" {
		return filepath.Clean(expandPath(p))
	}
	return filepath.Clean(filepath.Join(homeDir(), "Desktop"))
}

// findEntryFolder returns the first of the candidate folders that holds the
// entry called base, "" when none does.
func (r *Runner) findEntryFolder(base string, candidates []string) string {
	if base == "" {
		return ""
	}
	for _, c := range candidates {
		if c == "" {
			continue
		}
		c = filepath.Clean(expandPath(c))
		if _, err := os.Lstat(filepath.Join(c, base)); err == nil {
			return c
		}
	}
	return ""
}

// stripTrailingKindWord drops the kind said after a name ("delete foo dir" →
// "foo", "remove the file notes.txt" → "notes.txt") while keeping a name that
// is only the kind word.
func stripTrailingKindWord(s string) string {
	t := strings.TrimSpace(s)
	low := strings.ToLower(t)
	for _, suf := range []string{" directory", " folder", " document", " dir", " file", " item"} {
		if strings.HasSuffix(low, suf) && len(strings.TrimSpace(t)) > len(suf) {
			return strings.TrimSpace(t[:len(t)-len(suf)])
		}
	}
	return t
}

// ensureDirForCreate makes a folder that does not exist yet together with the
// missing folders above it (mkdir -p, as a person would), stating plainly
// when it creates folders under a system directory.
func (r *Runner) ensureDirForCreate(ctx context.Context, dir string) error {
	dir = filepath.Clean(expandPath(dir))
	if st, err := os.Stat(dir); err == nil && st.IsDir() {
		return nil
	}
	p := dir
	for {
		st, err := os.Stat(p)
		if err == nil {
			if !st.IsDir() {
				return fmt.Errorf("%s is a file, not a folder: %s cannot be made there", p, dir)
			}
			break
		}
		parent := filepath.Dir(p)
		if parent == p {
			break
		}
		p = parent
	}
	note := fmt.Sprintf("the folder %s does not exist yet: making it and its missing parent folders (mkdir -p)", clipText(dir, 90))
	if isSystemDir(dir) {
		note = fmt.Sprintf("the folder %s is under a system directory: making the missing intermediate folders there with mkdir -p — say so if you did not want that", clipText(dir, 90))
	}
	r.event("plan", "folder", "", note)
	r.subtask(3, note, true, nil)
	act := r.deps.Actuator
	if act == nil {
		return fmt.Errorf("there is no way to make the folder %s", dir)
	}
	if err := act.RunSync(ctx, "mkdir -p -- "+shellQuote(dir)); err != nil {
		return fmt.Errorf("could not make the folder %s and its missing parent folders: %v", dir, err)
	}
	if st, err := os.Stat(dir); err != nil || !st.IsDir() {
		return fmt.Errorf("the folder %s is still not there after mkdir -p", dir)
	}
	return nil
}

// isSystemDir reports whether a path is inside a system directory (a change
// there affects the whole computer, so it is stated plainly).
func isSystemDir(p string) bool {
	p = filepath.Clean(p)
	for _, root := range []string{"/etc", "/usr", "/var", "/opt", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/proc", "/sys", "/dev", "/root"} {
		if p == root || strings.HasPrefix(p, root+"/") {
			return true
		}
	}
	return false
}
