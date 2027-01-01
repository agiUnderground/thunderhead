package conceptspace

import (
	"archive/zip"
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"sort"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- What a task made: the file downloaded, the folder unpacked ---------------
//
// A task that downloads a file and works with it ("download latest stable
// kernel, unpack the downloaded archive, go to the unpacked folder and list
// files there") names what the earlier steps made by its state: "the
// downloaded archive", "the unpacked folder", "there". Those are bound to the
// file and folder working memory holds, so the steps that follow know what
// they work on. Unpacking is done in the visible terminal (the command typed
// at its prompt, its output on the screen); the folder is shown in the file
// manager, and the files there are read off the screen.

// bindArtifactContext connects what a request names by state ("the downloaded
// archive", "the unpacked folder", "there") to the file or folder an earlier
// step made.
func (r *Runner) bindArtifactContext(res *Resolution) {
	if res == nil {
		return
	}
	if res.Params == nil {
		res.Params = map[string]any{}
	}
	low := strings.ToLower(r.deps.Request)
	switch {
	case strings.Contains(low, "unpacked") || strings.Contains(low, "extracted"):
		if p := r.artifactPath("last.extracted"); p != "" {
			if _, set := res.Params["path"]; !set {
				res.Params["path"] = p
			}
		}
	case strings.Contains(low, "downloaded"):
		if p := r.artifactPath("last.downloaded"); p != "" {
			if _, set := res.Params["file"]; !set {
				res.Params["file"] = p
			}
		}
	case strings.Contains(low, "there") || strings.Contains(low, " in it") || strings.Contains(low, " inside it"):
		if p := r.artifactPath("last.extracted"); p != "" {
			if _, set := res.Params["path"]; !set {
				res.Params["path"] = p
			}
		}
	}
}

// artifactPath is the path of the file or folder a working-memory fact names,
// "" when there is none.
func (r *Runner) artifactPath(fact string) string {
	f, ok := r.s.Memory().GetFact(fact)
	if !ok {
		return ""
	}
	p, _ := f.Value.(string)
	return p
}

// artifactStep does the steps of working with a downloaded file the way a
// person does: unpacking the archive in a visible terminal, opening the folder
// it unpacked to in the file manager and reading the files shown there. It
// reports whether the request was such a step (false: the usual ways).
func (r *Runner) artifactStep(ctx context.Context, res *Resolution) (bool, error) {
	if res == nil || r.deps.Actuator == nil {
		return false, nil
	}
	// A command line the user named ("run the command echo hi > /root/x",
	// "run /root/hello.sh") or a file-system job done at a shell prompt
	// (count the .txt files in … — a folder with "files" in its words used
	// to be opened in the file manager instead of counted; find, read a
	// file, rename/move/copy/delete): done in the visible terminal.
	if did, err := r.terminalCommandStep(ctx, res); did {
		return true, err
	}
	low := strings.ToLower(r.deps.Request)
	file, _ := res.Params["file"].(string)
	path, _ := res.Params["path"].(string)
	if path != "" {
		// The path a request names may be written from home ("~/Downloads"):
		// it is expanded here, before anything stats or opens it.
		path = filepath.Clean(expandPath(path))
	}
	// Unpack the downloaded archive: the verb is unpacking ("unpack",
	// "extract", "untar"), not the adjective of the folder unpacked before it
	// ("go to the unpacked folder").
	unpackVerb := false
	for _, w := range Tokenize(low) {
		switch w {
		case "unpack", "extract", "untar", "unzip", "decompress", "unarchive":
			unpackVerb = true
		}
	}
	if res.ActionID == "act.extract" || unpackVerb {
		note := ""
		if file == "" {
			file, note = r.archiveForUnpackRequest(path)
		}
		if file != "" {
			// A folder the request names as the place to unpack into
			// ("extract the downloaded zip to /root/out").
			dest := ""
			if path != "" && (strings.Contains(low, " into ") || strings.Contains(low, " to ")) {
				if st, err := os.Stat(path); err == nil && st.IsDir() {
					dest = path
				}
			}
			if note != "" {
				r.event("plan", "file.archive", "", "the request does not name the archive: "+note)
			}
			return true, r.extractArchive(ctx, file, dest, note)
		}
		// Still an unpacking request with no archive to unpack: say what is
		// missing instead of falling through to a way that cannot work ("no
		// way to extract file"). A request that only borrows the word
		// ("extract the text from the image") is left to its own way.
		if res.ActionID == "act.extract" || strings.Contains(low, "archive") || strings.Contains(low, "downloaded") ||
			strings.Contains(low, "zip") || strings.Contains(low, "tar") || strings.Contains(low, "compress") {
			return true, r.fail(ctx, "no archive file was found to unpack: there is no archive in the Downloads folder")
		}
	}
	// Go to the (unpacked) folder and list what is there: opening a folder
	// (the file manager shows it), not a file search that happens to name a
	// directory ("find notes.txt in /tmp").
	if path == "" || res.ActionID != "act.open" {
		return false, nil
	}
	// Only a folder an earlier step made ("the unpacked folder", "there") is
	// an artifact: opening a folder the request names ("open the Downloads
	// folder in the file manager") is the file manager's own step, which
	// expands the path and verifies the window.
	if !r.isArtifactFolder(path) {
		return false, nil
	}
	if strings.Contains(low, "folder") || strings.Contains(low, "directory") || strings.Contains(low, "files") || strings.Contains(low, "there") {
		return true, r.showFolder(ctx, path)
	}
	return false, nil
}

// archiveForUnpackRequest finds the archive an unpacking request means when
// the request does not name the file directly ("unpack downloaded archive",
// "extract the archive", "unzip it"): the path the request wrote out, the
// file a download left (last.downloaded), else an archive in the Downloads
// folder. "" when there is no archive to unpack.
//
// When the request names no archive and the Downloads folder holds more than
// one, the newest is taken — a person who says "unpack the downloaded
// archive" after downloading one means that one — but the choice is never
// silent: note says which archive was taken and which others were there
// ("the newest of 2 archives in Downloads: a.tar.gz (newest), b.zip"), and
// the reply repeats it. One archive, or a named one: note is "".
func (r *Runner) archiveForUnpackRequest(pathParam string) (file, note string) {
	candidates := []string{}
	if pathParam != "" {
		candidates = append(candidates, pathParam)
	}
	named := pathsIn(r.deps.Request)
	candidates = append(candidates, named...)
	if p := r.artifactPath("last.downloaded"); p != "" {
		candidates = append(candidates, p)
	}
	for _, c := range candidates {
		p := filepath.Clean(expandPath(c))
		st, err := os.Stat(p)
		if err != nil || st.IsDir() {
			continue
		}
		if isArchiveFile(p) || c == pathParam {
			return p, ""
		}
	}
	// A file name written without a folder ("unpack test.tar.gz"): look for
	// it in the working folder and the Downloads folders before taking
	// whatever archive is newest.
	for _, f := range strings.Fields(strings.ToLower(r.deps.Request)) {
		name := strings.Trim(f, "\"'`.,;:!?()[]{}")
		if name == "" || !isArchiveFile(name) {
			continue
		}
		if st, err := os.Stat(name); err == nil && !st.IsDir() {
			if abs, aerr := filepath.Abs(name); aerr == nil {
				return abs, ""
			}
			return name, ""
		}
		for _, d := range downloadsFolders() {
			p := filepath.Join(d, filepath.Base(name))
			if st, err := os.Stat(p); err == nil && !st.IsDir() {
				return p, ""
			}
		}
	}
	archs := downloadsArchives()
	if len(archs) == 0 {
		return "", ""
	}
	if len(archs) == 1 {
		return archs[0].path, ""
	}
	names := make([]string, 0, len(archs))
	for i, a := range archs {
		n := filepath.Base(a.path)
		if i == 0 {
			n += " (newest)"
		}
		names = append(names, n)
	}
	return archs[0].path, fmt.Sprintf("the newest of %d archives in Downloads was taken: %s", len(archs), strings.Join(names, ", "))
}

// downloadsFolders lists the folders a download lands in on this computer
// (the XDG download folder, ~/Downloads).
func downloadsFolders() []string {
	var out []string
	add := func(d string) {
		if d != "" && !containsString(out, d) {
			if st, err := os.Stat(d); err == nil && st.IsDir() {
				out = append(out, d)
			}
		}
	}
	if d := downloadsDir(); d != "" {
		add(d)
	}
	if h, err := os.UserHomeDir(); err == nil && h != "" {
		add(filepath.Join(h, "Downloads"))
	}
	return out
}

// archiveCandidate is one archive file in a Downloads folder.
type archiveCandidate struct {
	path    string
	modTime time.Time
}

// downloadsArchives lists the archive files in the Downloads folders, the
// most recently written first (equal times in name order). An archive being
// downloaded (.part, .crdownload, .tmp) is not one yet.
func downloadsArchives() []archiveCandidate {
	var out []archiveCandidate
	for _, dir := range downloadsFolders() {
		entries, err := os.ReadDir(dir)
		if err != nil {
			continue
		}
		for _, e := range entries {
			name := e.Name()
			if e.IsDir() || strings.HasPrefix(name, ".") || !isArchiveFile(name) {
				continue
			}
			if strings.HasSuffix(name, ".part") || strings.HasSuffix(name, ".crdownload") || strings.HasSuffix(name, ".tmp") {
				continue
			}
			p := filepath.Join(dir, name)
			st, err := os.Stat(p)
			if err != nil || st.Size() == 0 {
				continue
			}
			out = append(out, archiveCandidate{path: p, modTime: st.ModTime()})
		}
	}
	sort.SliceStable(out, func(i, j int) bool {
		if !out[i].modTime.Equal(out[j].modTime) {
			return out[i].modTime.After(out[j].modTime)
		}
		return out[i].path < out[j].path
	})
	return out
}

// newestArchiveInDownloads returns the most recently written archive file in
// the Downloads folders: what "the downloaded archive" is when no download
// was recorded in this session. "" when there is none.
func newestArchiveInDownloads() string {
	if archs := downloadsArchives(); len(archs) > 0 {
		return archs[0].path
	}
	return ""
}

// archiveSuffixes are the archive file suffixes, longest first so that
// ".tar.gz" is stripped before ".gz".
var archiveSuffixes = []string{
	".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst", ".tar.lz", ".tar.lzma",
	".tgz", ".txz", ".tbz2", ".tbz", ".tar",
	".zip", ".jar", ".7z", ".rar", ".deb", ".rpm",
	".gz", ".xz", ".bz2", ".zst",
}

// archiveStem is the name an archive unpacks to: its file name without the
// archive suffix ("test.tar.gz" → "test", "pkg.deb" → "pkg").
func archiveStem(base string) string {
	low := strings.ToLower(base)
	for _, suf := range archiveSuffixes {
		if strings.HasSuffix(low, suf) && len(base) > len(suf) {
			return base[:len(base)-len(suf)]
		}
	}
	if i := strings.LastIndex(base, "."); i > 0 {
		return base[:i]
	}
	return base
}

// archiveEntries lists the entries an archive holds: a zip is read with
// Go's zip reader, a tarball with tar's own listing (tar -tf). nil when the
// archive cannot be listed (not an archive, a format with no reader here).
func archiveEntries(path string) []string {
	low := strings.ToLower(path)
	if strings.HasSuffix(low, ".zip") || strings.HasSuffix(low, ".jar") {
		zr, err := zip.OpenReader(path)
		if err != nil {
			return nil
		}
		defer zr.Close()
		var out []string
		for _, f := range zr.File {
			out = append(out, f.Name)
		}
		return out
	}
	if isTarArchive(low) && commandWorksCached("tar") {
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		out, err := exec.CommandContext(ctx, "tar", "-tf", path).Output()
		if err != nil {
			return nil
		}
		var names []string
		for _, ln := range strings.Split(string(out), "\n") {
			if ln = strings.TrimSpace(ln); ln != "" {
				names = append(names, ln)
			}
		}
		return names
	}
	return nil
}

// archiveTopDir reads the entries of an archive and reports the one folder
// every entry is inside (a tarball of a source tree: linux-6.1.197), "" when
// the entries sit loose at the top level (or the archive cannot be listed).
func archiveTopDir(path string) string {
	names := archiveEntries(path)
	top := ""
	for _, n := range names {
		n = strings.TrimPrefix(n, "./")
		n = strings.TrimPrefix(n, "/")
		if n == "" || n == "." {
			continue
		}
		if i := strings.IndexByte(n, '/'); i > 0 {
			first := n[:i]
			if top == "" {
				top = first
			} else if top != first {
				return ""
			}
			continue
		}
		// A loose file at the top level: the archive does not unpack into
		// one folder of its own.
		if !strings.HasSuffix(n, "/") {
			return ""
		}
	}
	return top
}

// countFilesIn counts the regular files below dir (recursively), stopping
// once limit is reached.
func countFilesIn(dir string, limit int) int {
	n := 0
	_ = filepath.WalkDir(dir, func(path string, d os.DirEntry, err error) error {
		if err != nil {
			return nil
		}
		if !d.IsDir() {
			n++
			if limit > 0 && n >= limit {
				return filepath.SkipAll
			}
		}
		return nil
	})
	return n
}

// archiveUnpackLine returns the shell line that unpacks the archive at
// archive into the folder dest (made with mkdir -p when missing), using a
// tool that is installed on this computer: tar for tarballs, unzip (or a
// 7-Zip, or Python's zipfile) for a zip, dpkg-deb for a .deb, 7z for a 7z,
// unrar for a rar, gzip/xz/bzip2 for a single compressed file. why says what
// tool is missing when the format cannot be unpacked here.
func archiveUnpackLine(archive, dest string) (line, why string) {
	low := strings.ToLower(archive)
	q := shellQuote(archive)
	dq := shellQuote(dest)
	mk := "mkdir -p -- " + dq + " && "

	switch {
	case strings.HasSuffix(low, ".zip") || strings.HasSuffix(low, ".jar"):
		if commandWorksCached("unzip") {
			return mk + "unzip -o -q " + q + " -d " + dq, ""
		}
		if t := pickTool([]string{"7z", "7za", "7zr"}); t != "" {
			return mk + t + " x -y -o" + dq + " " + q, ""
		}
		if commandWorksCached("python3") {
			return mk + "python3 -m zipfile -e " + q + " " + dq, ""
		}
		return "", "no unzip tool is installed (needs unzip, p7zip or python3)"
	case strings.HasSuffix(low, ".deb"):
		if commandWorksCached("dpkg-deb") {
			return mk + "dpkg-deb -x " + q + " " + dq, ""
		}
		if commandWorksCached("ar") && commandWorksCached("tar") {
			return fmt.Sprintf("%s && cd %s && ar x %s && tar -xf data.tar.* && rm -f data.tar.* control.tar.* debian-binary", mk, dq, q), ""
		}
		return "", "no dpkg-deb (or ar) is installed to unpack a .deb"
	case strings.HasSuffix(low, ".7z"):
		if t := pickTool([]string{"7z", "7za", "7zr"}); t != "" {
			return mk + t + " x -y -o" + dq + " " + q, ""
		}
		return "", "no 7-Zip is installed to unpack a .7z (needs p7zip-full)"
	case strings.HasSuffix(low, ".rar"):
		if commandWorksCached("unrar") {
			return mk + "unrar x -o+ " + q + " " + dq + "/", ""
		}
		if t := pickTool([]string{"7z", "7za", "7zr"}); t != "" {
			return mk + t + " x -y -o" + dq + " " + q, ""
		}
		return "", "no RAR tool is installed to unpack a .rar (needs unrar or p7zip-full)"
	case isTarArchive(low):
		if commandWorksCached("tar") {
			return "mkdir -p -- " + dq + " && tar -xf " + q + " -C " + dq, ""
		}
		return "", "no tar is installed to unpack a tarball"
	case strings.HasSuffix(low, ".gz"):
		if commandWorksCached("gzip") {
			return mk + "gzip -dc " + q + " > " + shellQuote(filepath.Join(dest, archiveStem(filepath.Base(archive)))), ""
		}
		return "", "no gzip is installed to unpack a .gz"
	case strings.HasSuffix(low, ".xz"):
		if commandWorksCached("xz") {
			return mk + "xz -dc " + q + " > " + shellQuote(filepath.Join(dest, archiveStem(filepath.Base(archive)))), ""
		}
		return "", "no xz is installed to unpack a .xz"
	case strings.HasSuffix(low, ".bz2"):
		if commandWorksCached("bzip2") {
			return mk + "bzip2 -dc " + q + " > " + shellQuote(filepath.Join(dest, archiveStem(filepath.Base(archive)))), ""
		}
		return "", "no bzip2 is installed to unpack a .bz2"
	}
	return "", ""
}

// extractArchive unpacks an archive the way a person does: in the visible
// terminal, the unpack command typed at its prompt and watched on the screen.
// A tarball that already carries one top-level folder unpacks next to the
// archive into that folder; anything else (loose files, a zip, a .deb) into
// a folder named after the archive. The files on disk are the proof it
// unpacked, and what is there is reported.
func (r *Runner) extractArchive(ctx context.Context, file, destDir, note string) error {
	file = filepath.Clean(expandPath(file))
	st, err := os.Stat(file)
	if err != nil {
		return r.fail(ctx, fmt.Sprintf("the archive %s is not there: %v", file, err))
	}
	if st.IsDir() {
		return r.fail(ctx, fmt.Sprintf("%s is a folder, not an archive: nothing to extract", file))
	}
	// An important file is unpacked only once its checksum and signature have
	// been checked: a tampered kernel source is worse than none.
	if r.needsVerification(file) && !r.wasVerified(file) {
		return r.fail(ctx, fmt.Sprintf("%s is an important file and has not been verified (checksum and signature): it is not unpacked", filepath.Base(file)))
	}
	dir, base := filepath.Split(file)
	dir = strings.TrimSuffix(dir, "/")
	if dir == "" {
		dir = "."
	}
	// Where it unpacks: the folder the request named ("… to /root/out");
	// else the folder its own top-level directory names when the archive
	// carries exactly one (a source tarball unpacks next to the archive);
	// else a folder named after the archive next to it (a zip of loose
	// files, a .deb).
	top := archiveTopDir(file)
	dest := filepath.Join(dir, archiveStem(base))
	if top != "" {
		dest = dir
	}
	if strings.TrimSpace(destDir) != "" {
		dest = filepath.Clean(expandPath(destDir))
	}
	folder := dest
	if top != "" {
		folder = filepath.Join(dest, top)
	}
	line, why := archiveUnpackLine(file, dest)
	if line == "" {
		if why == "" {
			return r.fail(ctx, fmt.Sprintf("no way to unpack %s is known: it is not an archive format this computer can unpack", base))
		}
		return r.fail(ctx, fmt.Sprintf("%s cannot be unpacked: %s", base, why))
	}
	r.event("act", "file.archive", "", "unpack the downloaded archive in the terminal: "+line)
	done := func() bool { return countFilesIn(folder, 1) > 0 }
	ran, err := r.runVisible(ctx, line, "unpacking "+base, done)
	if !ran {
		// No terminal to be had: the command runs on the host.
		if err2 := r.deps.Actuator.RunSync(ctx, line); err2 != nil {
			return r.fail(ctx, fmt.Sprintf("unpacking %s failed: %v", base, err2))
		}
	} else if err != nil {
		return r.fail(ctx, err.Error())
	}
	n := countFilesIn(folder, 0)
	if n == 0 {
		return r.fail(ctx, fmt.Sprintf("%s was unpacked into %s but no files are there", base, folder))
	}
	r.closeVisibleTerminal(ctx) // a person closes the terminal when the job is done
	r.s.Memory().SetFact("last.extracted", "folder", folder, 0.95, "action", 30*time.Minute)
	names := dirNames(folder)
	shown := names
	if len(shown) > 8 {
		shown = shown[:8]
	}
	listing := strings.Join(shown, ", ")
	switch {
	case len(names) == 0:
		listing = fmt.Sprintf("%d file(s)", n)
	case len(names) > 8:
		listing += fmt.Sprintf(", … (%d entries in all)", len(names))
	default:
		listing = fmt.Sprintf("%s (%d file(s) in all)", listing, n)
	}
	detail := fmt.Sprintf("unpacked %s into %s: %s", base, folder, listing)
	if note != "" {
		// The request named no archive and several were in Downloads: say
		// which one was unpacked and which others were there, so the choice
		// is never silent.
		detail += " — " + note
	}
	return r.finish(executionengine.StatusCompleted, detail)
}

// isArtifactFolder reports whether a folder path is one an earlier step made
// ("the unpacked folder"): only that is shown as an artifact, never a folder
// the request names itself ("open the Downloads folder in the file manager").
func (r *Runner) isArtifactFolder(path string) bool {
	artifact := r.artifactPath("last.extracted")
	return artifact != "" && filepath.Clean(expandPath(path)) == filepath.Clean(expandPath(artifact))
}

// showFolder shows a folder in the file manager (opened at it, or the path
// typed into its location bar), the way a person opens a folder, verifies
// from its title and location bar that it really shows it, and reports the
// files it shows.
func (r *Runner) showFolder(ctx context.Context, path string) error {
	path = expandPath(path)
	fm, _, err := r.ensureFileManagerAt(ctx, path)
	if err != nil {
		return r.fail(ctx, err.Error())
	}
	r.rememberFolder(path)
	names := r.shownFileNames(ctx, path)
	if len(names) == 0 {
		names = dirNames(path)
	}
	return r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s is open in the file manager (%s); files there: %s", path, fm.Title, strings.Join(names, ", ")))
}

// fileManagerWindow is the file manager's main window on screen now (nil
// when none). A dialog of the file manager (the rename dialog, a delete
// confirmation, the new-folder name field) is a window of its own and is
// never taken for the main window: its title is not a folder and its pixels
// are not the folder's file list.
func (r *Runner) fileManagerWindow(ctx context.Context) *x11Window {
	obs := r.observe(ctx, false)
	if obs == nil {
		return nil
	}
	var best *x11Window
	for _, w := range r.x11ProgramWindows(obs, "desktop.file-manager") {
		if w.Minimized || w.Width <= 100 || w.Height <= 80 {
			continue
		}
		if fmIsDialog(w) {
			continue
		}
		if best == nil || betterFMWindow(w, *best) {
			ww := w
			best = &ww
		}
	}
	return best
}

// betterFMWindow ranks two file manager windows: the active one first (the
// window just opened or clicked), then the one on top of the stack, then the
// larger one. A second Thunar window left open by an earlier task must not
// hide the one being worked in.
func betterFMWindow(a, b x11Window) bool {
	if a.Active != b.Active {
		return a.Active
	}
	if a.StackRank != b.StackRank {
		return tagRank(a.StackRank) > tagRank(b.StackRank)
	}
	return a.Width*a.Height > b.Width*b.Height
}

// focusWindow brings a window forward by clicking its header away from the
// buttons. A window that is behind another one cannot be reached by clicking
// where its header is (the click lands on the window in front): the window
// manager raises it by its id first (wmctrl -a / xdotool windowactivate).
func (r *Runner) focusWindow(ctx context.Context, w x11Window) {
	if r.deps.Actuator == nil || w.Width <= 0 {
		return
	}
	if w.ID != 0 {
		_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("wmctrl -i -a 0x%x 2>/dev/null || xdotool windowactivate %d 2>/dev/null", w.ID, w.ID))
		sleepCtx(ctx, 250*time.Millisecond)
	}
	x := w.X + max(30, w.Width/3)
	y := w.Y + 10
	_ = r.deps.Actuator.Click(ctx, x, y)
	sleepCtx(ctx, 150*time.Millisecond)
}

// fileManagerLaunch is the file manager's own command with the folder to open.
func (r *Runner) fileManagerLaunch(path string) string {
	cmds := r.commandsFor(&Resolution{ConceptID: "desktop.file-manager", ActOn: "desktop.file-manager", ActionID: "act.open", ConceptName: "file manager"}, Plan{Command: true})
	for _, c := range cmds {
		if strings.Contains(c, "{") {
			continue
		}
		if commandWorksCached(commandBinary(c)) {
			return c + " " + shellQuote(path)
		}
	}
	return ""
}

// shownFileNames reads the file names the file manager shows in a folder: the
// labels inside its window, read as text, kept when they name an entry of the
// folder on disk.
func (r *Runner) shownFileNames(ctx context.Context, path string) []string {
	entries, err := os.ReadDir(path)
	if err != nil {
		return nil
	}
	want := map[string]string{}
	for _, e := range entries {
		name := e.Name()
		if strings.HasPrefix(name, ".") {
			continue
		}
		want[strings.ToLower(name)] = name
	}
	if len(want) == 0 {
		return nil
	}
	fm := r.fileManagerWindow(ctx)
	if fm == nil {
		return nil
	}
	obs := r.observe(ctx, true)
	if obs == nil {
		return nil
	}
	_ = r.s.ensureEvidence(ctx, obs, "desktop.label", 0)
	px := &Pixels{obs: obs, prober: "pixel.letters"}
	vocab := r.s.words()
	var out []string
	seen := map[string]bool{}
	wr := fm.rect()
	for _, l := range obs.Evidence("desktop.label") {
		cx, cy := l.Rect.Center()
		if !wr.ContainsPoint(cx, cy) {
			continue
		}
		rd := readLine(px, l.Rect, vocab)
		text := strings.ToLower(strings.TrimSpace(rd.Text))
		if text == "" {
			continue
		}
		for low, name := range want {
			if seen[name] {
				continue
			}
			if text == low || (len(low) >= 4 && (strings.Contains(text, low) || strings.Contains(low, text))) {
				seen[name] = true
				out = append(out, name)
				break
			}
		}
	}
	sort.Strings(out)
	return out
}

// dirNames lists a folder's entries (no hidden files), sorted.
func dirNames(dir string) []string {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil
	}
	var out []string
	for _, e := range entries {
		if !strings.HasPrefix(e.Name(), ".") {
			out = append(out, e.Name())
		}
	}
	sort.Strings(out)
	return out
}

// dirEntries is the set of a folder's entries by name.
func dirEntries(dir string) map[string]bool {
	out := map[string]bool{}
	entries, err := os.ReadDir(dir)
	if err != nil {
		return out
	}
	for _, e := range entries {
		out[e.Name()] = true
	}
	return out
}

// newEntry is a folder entry that was not in before: the folder an archive
// unpacked to (the newest such one).
func newEntry(before map[string]bool, dir string) string {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return ""
	}
	var fresh []string
	for _, e := range entries {
		if !before[e.Name()] {
			fresh = append(fresh, e.Name())
		}
	}
	if len(fresh) == 0 {
		return ""
	}
	sort.Strings(fresh)
	for _, n := range fresh {
		p := filepath.Join(dir, n)
		if st, err := os.Stat(p); err == nil && st.IsDir() {
			return p
		}
	}
	return filepath.Join(dir, fresh[0])
}

// unpackCommand is the command that unpacks an archive, by its extension
// (the plain form: a tool is picked for the format; the installed tools are
// checked by archiveUnpackLine).
func unpackCommand(base string) string {
	low := strings.ToLower(base)
	switch {
	case strings.HasSuffix(low, ".zip") || strings.HasSuffix(low, ".jar"):
		return "unzip -o " + shellQuote(base)
	case isTarArchive(low):
		return "tar -xf " + shellQuote(base)
	case strings.HasSuffix(low, ".deb"):
		return "dpkg-deb -x " + shellQuote(base) + " " + shellQuote(archiveStem(base))
	case strings.HasSuffix(low, ".7z"):
		return "7z x -y " + shellQuote(base)
	case strings.HasSuffix(low, ".rar"):
		return "unrar x -o+ " + shellQuote(base)
	}
	return ""
}

// shellQuote quotes a path for a shell command line.
func shellQuote(s string) string {
	if s == "" {
		return "''"
	}
	return "'" + strings.ReplaceAll(s, "'", `'\''`) + "'"
}

// ---- Checking a downloaded file: its checksum and its signature -----------------

// needsVerification reports whether a downloaded file is important enough to
// be checked before it is used: the concepts the graph marks "verify" (the
// operating system's core — the kernel — decides the security of the whole
// machine) are what a request about them, the site it came from or the file
// itself names.
func (r *Runner) needsVerification(path string) bool {
	base := strings.ToLower(filepath.Base(path))
	// A signature or checksum file is the verification material itself: it is
	// what the other file is checked against, not a file that is checked.
	if strings.HasSuffix(base, ".sign") || strings.HasSuffix(base, ".asc") || strings.HasSuffix(base, ".sig") ||
		strings.HasSuffix(base, ".sha256") || strings.Contains(base, "sha256sum") || strings.Contains(base, "checksum") {
		return false
	}
	hay := strings.ToLower(r.deps.Context + " " + r.deps.Request + " " + base)
	for _, c := range r.s.graph.Concepts() {
		if c.Attributes == nil {
			continue
		}
		if v, _ := c.Attributes["verify"].(string); v == "" {
			continue
		}
		for _, n := range append([]string{c.Name}, c.Aliases...) {
			n = strings.ToLower(strings.TrimSpace(n))
			if len(n) >= 4 && strings.Contains(hay, n) {
				return true
			}
		}
	}
	return false
}

// wasVerified reports whether a file passed its checksum and signature check.
func (r *Runner) wasVerified(path string) bool {
	f, ok := r.s.Memory().GetFact("verified:" + path)
	if !ok {
		return false
	}
	v, _ := f.Value.(bool)
	return v
}

// verifyDownloadedFile checks an important downloaded file the way a person
// does before trusting it: the file's checksum (sha256sum) and the
// publisher's signature (gpg) — typed in the visible terminal. The signature
// is looked for next to the file; when it is not there it is fetched from
// the page the file came from (the "pgp" link on the same row); the signer's
// public key is brought in from a key server by the key id the signature
// carries. A failed check stops the task: the file is not used unverified.
func (r *Runner) verifyDownloadedFile(ctx context.Context, path string) error {
	defer r.closeVisibleTerminal(ctx) // a person closes the terminal when the check is done
	dir := filepath.Dir(path)
	base := filepath.Base(path)
	r.event("judge", "file", "", fmt.Sprintf("%s is an important file: its checksum and signature are checked before it is used", base))
	r.subtask(3, fmt.Sprintf("Checking the checksum and signature of %s", base), true, nil)
	// The browser shows its downloads panel after a download: a click on the
	// page would only close it first, and the panel's pixels hide the page's
	// text lines. It is closed as a person closes it (Escape).
	if r.deps.Actuator != nil {
		_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
	}
	sleepCtx(ctx, 300*time.Millisecond)
	sig := findSignatureFor(path)
	if sig == "" {
		r.event("act", "signature-file", "", "no signature next to the file: the page's signature link on its row is clicked")
		if err := r.clickSiblingSignatureLink(ctx, path); err == nil {
			deadline := scaledDeadline(25 * time.Second)
			for time.Now().Before(deadline) && sig == "" && ctx.Err() == nil {
				sleepCtx(ctx, 400*time.Millisecond)
				sig = findSignatureFor(path)
			}
			if sig == "" {
				r.event("explore", "signature-file", "", "the signature link was clicked but no signature file appeared next to the archive")
			}
		} else if err != nil {
			r.event("explore", "signature-file", "", "the signature link could not be clicked: "+err.Error())
		}
	}
	if sig == "" {
		// No signature file is next to the archive and the row's signature
		// link gave none either (kernel.org rows sign the tarball with a
		// separate [pgp] link): the download itself is what the request asked
		// for and it landed — say honestly that it was not verified instead
		// of failing the whole task over a check the page did not offer.
		r.s.Memory().SetFact("verified:"+path, "file", false, 0.95, "action", 30*time.Minute)
		r.verifyNote = fmt.Sprintf("downloaded %s; no signature file next to the link — checksum/sig not verified", base)
		r.event("met", "file", "", r.verifyNote)
		r.s.Memory().RecordEvent("goal-met", "file", "file", r.verifyNote, 0)
		r.subtask(3, r.verifyNote, false, nil)
		return nil
	}
	tmp := filepath.Join(os.TempDir(), fmt.Sprintf(".thunderhead-verify-%d", os.Getpid()))
	_ = os.MkdirAll(tmp, 0o755)
	shaFile := filepath.Join(tmp, "sha256.txt")
	keyFile := filepath.Join(tmp, "keyid.txt")
	gpgLog := filepath.Join(tmp, "gpg.log")
	for _, p := range []string{shaFile, keyFile, gpgLog} {
		_ = os.Remove(p)
	}
	sigBase := filepath.Base(sig)
	// The signature is checked with GnuPG: where the computer has no gpg
	// yet, it is installed first (as the concept space installs what a task
	// needs: with the package manager, in the visible terminal).
	if !r.ensureGPG(ctx) {
		// GnuPG is not installed and could not be installed: the signature
		// cannot be checked, and the file that did download is still the
		// answer to the request — reported honestly, not a failed task.
		r.s.Memory().SetFact("verified:"+path, "file", false, 0.95, "action", 30*time.Minute)
		r.verifyNote = fmt.Sprintf("downloaded %s; GnuPG is not installed so the signature (%s) was not verified", base, filepath.Base(sig))
		r.event("met", "file", "", r.verifyNote)
		r.s.Memory().RecordEvent("goal-met", "file", "file", r.verifyNote, 0)
		r.subtask(3, r.verifyNote, false, nil)
		return nil
	}
	// 1. The file's digest and the signature's key id, in the visible terminal.
	step1 := fmt.Sprintf("cd %s && sha256sum %s > %s && gpg --list-packets %s 2>/dev/null | sed -n 's/.*keyid \\([0-9A-Fa-f]\\{16\\}\\).*/\\1/p' | head -1 > %s",
		shellQuote(dir), shellQuote(base), shellQuote(shaFile), shellQuote(sigBase), shellQuote(keyFile))
	if ran, err := r.runVisible(ctx, step1, "computing the checksum of "+base, nil); ran && err != nil {
		return r.fail(ctx, fmt.Sprintf("checking %s failed: %v", base, err))
	}
	digest := ""
	if b, err := os.ReadFile(shaFile); err == nil {
		digest = strings.TrimSpace(string(b))
	}
	keyid := ""
	if b, err := os.ReadFile(keyFile); err == nil {
		keyid = strings.TrimSpace(string(b))
	}
	if digest != "" {
		r.event("act", "checksum", "", "sha256 of "+base+": "+digest)
	}
	// 2. The signer's public key from a key server, by the id the signature names.
	if keyid != "" {
		step2 := fmt.Sprintf("gpg --keyserver hkps://keyserver.ubuntu.com --recv-keys %s", keyid)
		if ran, err := r.runVisible(ctx, step2, "fetching the signing key "+keyid, nil); !ran {
			_ = r.deps.Actuator.RunSync(ctx, step2)
		} else if err != nil {
			r.event("explore", "signing-key", "", fmt.Sprintf("the key server did not give the key %s: %v", keyid, err))
		}
	}
	// 3. The signature check over the file (a .tar.sign signs the uncompressed
	//    tar, so the archive is decompressed into gpg).
	verify := fmt.Sprintf("cd %s && (%s | gpg --verify %s -) > %s 2>&1",
		shellQuote(dir), decompressCmd(base), shellQuote(sigBase), shellQuote(gpgLog))
	if !isTarArchive(base) {
		verify = fmt.Sprintf("cd %s && gpg --verify %s %s > %s 2>&1", shellQuote(dir), shellQuote(sigBase), shellQuote(base), shellQuote(gpgLog))
	}
	var err error
	if ran, verr := r.runVisible(ctx, verify, "verifying the signature of "+base, nil); ran {
		err = verr
	} else {
		err = r.deps.Actuator.RunSync(ctx, verify)
	}
	logText := ""
	if b, e := os.ReadFile(gpgLog); e == nil {
		logText = strings.TrimSpace(string(b))
	}
	if err != nil || !strings.Contains(logText, "Good signature") {
		r.s.Memory().SetFact("verified:"+path, "file", false, 0.95, "action", 30*time.Minute)
		why := strings.ReplaceAll(logText, "\n", " ")
		if why == "" && err != nil {
			why = err.Error()
		}
		return r.fail(ctx, fmt.Sprintf("%s did not pass the signature check — it is not what its publisher signed: %s", base, why))
	}
	// 4. The checksum against a published list, when one is next to the file
	//    (sha256sums.asc and friends): the digest must be in it.
	checked := ""
	if list := findChecksumList(dir); list != "" {
		step := fmt.Sprintf("cd %s && grep -F %s %s", shellQuote(dir), shellQuote(strings.Fields(digest)[0]), shellQuote(filepath.Base(list)))
		if ran, err := r.runVisible(ctx, step, "checking the checksum against "+filepath.Base(list), func() bool { return true }); ran && err != nil {
			r.s.Memory().SetFact("verified:"+path, "file", false, 0.95, "action", 30*time.Minute)
			return r.fail(ctx, fmt.Sprintf("%s does not match the published checksum list %s", base, filepath.Base(list)))
		}
		checked = " and matches " + filepath.Base(list)
	}
	r.s.Memory().SetFact("verified:"+path, "file", true, 0.95, "action", 60*time.Minute)
	r.s.Memory().RecordEvent("goal-met", "file", "file", fmt.Sprintf("%s verified: signature good (key %s), checksum %s%s", base, keyid, strings.Fields(digest)[0], checked), 0)
	r.event("met", "state.verified", "", fmt.Sprintf("%s verified: the signature is good (key %s) and its sha256 is %s%s", base, keyid, strings.Fields(digest)[0], checked))
	r.subtask(3, fmt.Sprintf("%s verified: signature good, checksum %s", base, strings.Fields(digest)[0]), false, nil)
	return nil
}

// clickSiblingSignatureLink clicks the signature link ("pgp") on the page row
// the downloaded file's link was on — the row that carries its version.
func (r *Runner) clickSiblingSignatureLink(ctx context.Context, path string) error {
	obs := r.observe(ctx, true)
	if obs == nil {
		return fmt.Errorf("no screen to look at")
	}
	if err := r.s.ensureEvidence(ctx, obs, "web.page.link", 0); err != nil && ctx.Err() != nil {
		return err
	}
	ver := versionIn(filepath.Base(path))
	var cands []*Evidence
	for _, e := range obs.Evidence("web.page.link") {
		w := strings.ToLower(e.DetailString("word"))
		if !strings.Contains(w, "pgp") && !strings.Contains(w, "sign") {
			continue
		}
		if ver != "" && !versionInLine(e.DetailString("line"), ver) {
			continue
		}
		cands = append(cands, e)
	}
	if len(cands) == 0 {
		return fmt.Errorf("no signature link on the page for %s", filepath.Base(path))
	}
	cx, cy := cands[0].Rect.Center()
	r.event("act", "web.page.link", "", fmt.Sprintf("click the signature link %q at (%d,%d)", cands[0].DetailString("word"), cx, cy))
	return r.deps.Actuator.Click(ctx, cx, cy)
}

// findSignatureFor is the signature file next to a file: base+".sign", or the
// archive's ".tar.sign" ("linux-7.3.11.tar.xz" → "linux-7.3.11.tar.sign").
func findSignatureFor(path string) string {
	dir, base := filepath.Dir(path), filepath.Base(path)
	var cands []string
	add := func(s string) {
		if s != "" && !containsString(cands, s) {
			cands = append(cands, s)
		}
	}
	add(base + ".sign")
	add(base + ".asc")
	add(base + ".sig")
	for _, suf := range []string{".xz", ".gz", ".bz2", ".zst"} {
		if strings.HasSuffix(base, suf) {
			t := strings.TrimSuffix(base, suf)
			add(t + ".sign")
			add(t + ".asc")
			break
		}
	}
	for _, c := range cands {
		p := filepath.Join(dir, c)
		if st, err := os.Stat(p); err == nil && st.Size() > 0 {
			return p
		}
	}
	return ""
}

// findChecksumList is a published checksum list in a folder (sha256sums.asc,
// SHA256SUMS, a .sha256 next to the file), "" when there is none.
func findChecksumList(dir string) string {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return ""
	}
	for _, e := range entries {
		if e.IsDir() {
			continue
		}
		low := strings.ToLower(e.Name())
		if strings.Contains(low, "sha256sum") || strings.Contains(low, "sha256sums") || strings.HasSuffix(low, ".sha256") || strings.Contains(low, "checksums") {
			p := filepath.Join(dir, e.Name())
			if st, err := os.Stat(p); err == nil && st.Size() > 0 {
				return p
			}
		}
	}
	return ""
}

// isTarArchive reports whether a file is a (possibly compressed) tar archive.
func isTarArchive(base string) bool {
	low := strings.ToLower(base)
	for _, suf := range []string{".tar", ".tar.xz", ".txz", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.zst"} {
		if strings.HasSuffix(low, suf) {
			return true
		}
	}
	return false
}

// decompressCmd is the command that writes an archive's uncompressed tar to
// stdout (a .tar.sign signs the tar, not the compressed file).
func decompressCmd(base string) string {
	low := strings.ToLower(base)
	switch {
	case strings.HasSuffix(low, ".tar.xz"), strings.HasSuffix(low, ".txz"):
		return "xz -dc " + shellQuote(base)
	case strings.HasSuffix(low, ".tar.gz"), strings.HasSuffix(low, ".tgz"):
		return "gzip -dc " + shellQuote(base)
	case strings.HasSuffix(low, ".tar.bz2"), strings.HasSuffix(low, ".tbz2"):
		return "bzip2 -dc " + shellQuote(base)
	case strings.HasSuffix(low, ".tar.zst"):
		return "zstd -dc " + shellQuote(base)
	}
	return "cat " + shellQuote(base)
}

// versionIn finds a version number in a file name ("linux-7.3.11.tar.xz" →
// "7.3.11"), "" when there is none.
func versionIn(base string) string {
	for i := 0; i < len(base); i++ {
		if base[i] < '0' || base[i] > '9' {
			continue
		}
		j := i
		dots := 0
		for j < len(base) && (base[j] >= '0' && base[j] <= '9' || base[j] == '.') {
			if base[j] == '.' {
				dots++
			}
			j++
		}
		if dots >= 1 {
			return strings.Trim(base[i:j], ".")
		}
		i = j
	}
	return ""
}

// versionInLine reports whether a page line names a version: the version's
// digits are at the start of the line's own digits (a misread digit is
// tolerated — "7.3.11" read as "7.3.)1" still starts with 731).
func versionInLine(line, version string) bool {
	vd := digitsOf(version)
	if vd == "" {
		return false
	}
	if len(line) > 80 {
		line = line[:80]
	}
	ld := digitsOf(line)
	n := 0
	for n < len(vd) && n < len(ld) && vd[n] == ld[n] {
		n++
	}
	return n*10 >= len(vd)*6
}

// requestedVersion is the version number the selector names: its run of
// digit words ("version 6 1 197" → "6.1.197"), "" when it names none.
func requestedVersion(sel []string) string {
	var groups []string
	for _, w := range sel {
		if allDigits(w) {
			groups = append(groups, w)
			continue
		}
		if len(groups) > 0 {
			break
		}
	}
	if len(groups) < 2 {
		return ""
	}
	return strings.Join(groups, ".")
}

// versionGroups splits a word into its digit runs ("6.1.197" → ["6","1","197"],
// "(k18.71" → ["18","71"]).
func versionGroups(s string) []string {
	var out []string
	cur := ""
	for _, r := range s {
		if r >= '0' && r <= '9' {
			cur += string(r)
			continue
		}
		if cur != "" {
			out = append(out, cur)
			cur = ""
		}
	}
	if cur != "" {
		out = append(out, cur)
	}
	return out
}

// versionToken is the word on a page row that reads as its version number: a
// token with a dot and digits ("6.1.197", "5.15.227", "(k18.71"), never a
// file name ("inc.patch") or a bare number.
func rowVersionToken(line string) (string, []string) {
	for _, tok := range strings.Fields(line) {
		if !strings.Contains(tok, ".") {
			continue
		}
		g := versionGroups(tok)
		if len(g) == 0 {
			continue
		}
		return tok, g
	}
	return "", nil
}

// rowVersionScore rates how a row's version column reads against the asked
// version: the whole version is compared group by group, never a fragment of
// it. The exact reading scores highest; a reading whose leading group was
// garbled while the rest of the version reads exactly ("(k18.71" for 6.18.71)
// still scores; another version scores nothing.
func rowVersionScore(line, version string) int {
	want := versionGroups(version)
	if len(want) == 0 {
		return 0
	}
	tok, got := rowVersionToken(line)
	if tok == "" || len(got) == 0 {
		return 0
	}
	if len(got) == len(want) {
		same := true
		for i := range want {
			if got[i] != want[i] {
				same = false
				break
			}
		}
		if same {
			return 300
		}
	}
	// The first group may be garbled into symbols ("6." read as "(k"): the
	// rest of the version must still read whole and in order.
	if len(got) >= 2 && len(got) < len(want) {
		tail := want[len(want)-len(got):]
		same := true
		for i := range tail {
			if tail[i] != got[i] {
				same = false
				break
			}
		}
		if same {
			return 200
		}
	}
	return 0
}

// rowHasOtherVersion reports whether a row names a version number that is
// not the asked one (the row belongs to another version).
func rowHasOtherVersion(line, version string) bool {
	tok, _ := rowVersionToken(line)
	return tok != "" && rowVersionScore(line, version) == 0
}

func digitsOf(s string) string {
	var sb strings.Builder
	for _, r := range s {
		if r >= '0' && r <= '9' {
			sb.WriteRune(r)
		}
	}
	return sb.String()
}

// ensureGPG installs GnuPG when the computer has no gpg: the signature check
// needs it. It reports whether gpg is there afterwards.
func (r *Runner) ensureGPG(ctx context.Context) bool {
	if toolAvailable("gpg") {
		return true
	}
	res := &Resolution{ConceptID: "gnupg", ActOn: "gnupg", ActionID: "act.install", ConceptName: "GnuPG",
		Params: map[string]any{"name": "gnupg"}}
	cmd, err := r.fillCommand(res, "{installer} install -y {name}")
	if err != nil {
		return false
	}
	r.event("act", "act.install", "", "the signature check needs GnuPG: installing it — "+cmd)
	r.subtask(3, "Installing GnuPG (for the signature check): "+cmd, true, nil)
	if err := r.runInstall(ctx, "DEBIAN_FRONTEND=noninteractive "+cmd, "installing GnuPG", func() bool { return toolAvailable("gpg") }); err != nil {
		return false
	}
	forgetCommandWorks()
	return toolAvailable("gpg")
}
