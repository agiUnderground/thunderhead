package conceptspace

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// A request that names its own file ("rename report.txt to summary.txt",
// "delete notes.md", "move summary.txt to archive") is self-contained: the
// follow-up completion must not append the previous request's subject
// ("create a new folder called invoices" once turned the rename into
// "… to summary.txt folder", and "move summary.txt to archive" turned the
// delete into "delete notes.md archive manager").
func TestR3anFollowupKeepsOwnFileName(t *testing.T) {
	g := SeedGraph()
	for _, tc := range []struct{ req, prev string }{
		{"rename report.txt to summary.txt", "create a new folder called invoices"},
		{"rename invoices to bills", "rename report.txt to summary.txt"},
		{"delete notes.md", "move summary.txt to archive"},
		{"delete budget.csv to trash", "delete notes.md"},
		{"move summary.txt to archive", "copy notes.md to archive"},
		{"copy notes.md to archive", "create a new folder called invoices"},
		{"change the permissions of script.sh to executable", "find all .txt files in /root/docs"},
	} {
		eff, ok := CompleteFollowup(g, tc.req, tc.prev)
		if ok || eff != tc.req {
			t.Errorf("CompleteFollowup(%q after %q) = %q ok=%v, want the request unchanged", tc.req, tc.prev, eff, ok)
		}
	}
	// A subject-less follow-up still takes the previous subject.
	if eff, ok := CompleteFollowup(g, "maximize", "open a calculator"); !ok || !strings.Contains(eff, "calculator") {
		t.Errorf("CompleteFollowup(maximize after open a calculator) = %q ok=%v, want the calculator maximized", eff, ok)
	}
}

// At menu size the geometric letter reader loses letters from long words
// ("Arrange Items" reads as "A=nge Items"); the menu entry is still found.
func TestR3anMenuLabelLongWordTolerance(t *testing.T) {
	for _, tc := range []struct {
		read, want string
		ok         bool
	}{
		{"A=nge Items", "arrange items", true},
		{"Armnge items", "arrange items", true},
		{"By Sze", "by size", true},
		{"By Nme", "by name", true},
		{"Show Hidden Files", "show hidden files", true},
		{"Compact View", "icon view", false},
		{"Zoom Out", "zoom in", false},
	} {
		if got := labelNamesText(tc.read, tc.want); got != tc.ok {
			t.Errorf("labelNamesText(%q, %q) = %v, want %v", tc.read, tc.want, got, tc.ok)
		}
	}
}

// "what files are in this folder?" is a question about a folder's listing,
// answered from disk; a command to list keeps its own way.
func TestR3anFolderListQuestion(t *testing.T) {
	for _, text := range []string{"what files are in this folder?", "what is in this folder?", "what's in /root/docs?", "which files are in /root/docs"} {
		q := parseQuestion(text, "", "")
		if q == nil || q.Kind != "files" {
			t.Errorf("parseQuestion(%q) = %+v, want a files question", text, q)
			continue
		}
		if strings.Contains(text, "/root/docs") && q.Query != "/root/docs" {
			t.Errorf("parseQuestion(%q).Query = %q, want /root/docs", text, q.Query)
		}
	}
	if q := parseQuestion("list the files in /root/docs", "", ""); q != nil && q.Kind == "files" {
		t.Errorf("a list command was read as a question: %+v", q)
	}
	if q := parseQuestion("what does the file say?", "", ""); q == nil || q.Kind != "file" {
		t.Errorf("what does the file say? = %+v, want a file read", q)
	}
}

// A delete request that says where the entry goes ("delete notes.md to
// trash", "delete it to trash") names the entry, not the trash.
func TestR3anDeleteNameToTrash(t *testing.T) {
	s := newTestSpace(t)
	for _, tc := range []struct{ req, want string }{
		{"delete notes.md", "notes.md"},
		{"delete notes.md to trash", "notes.md"},
		{"delete the file report.txt to the trash", "report.txt"},
		{"move budget.csv into the trash", "budget.csv"},
	} {
		r := NewRunner(RunnerDeps{Space: s, Request: tc.req})
		if got := r.deleteName(&Resolution{Params: map[string]any{}}); got != tc.want {
			t.Errorf("deleteName(%q) = %q, want %q", tc.req, got, tc.want)
		}
	}
	// "delete it to trash": the entry the session named last.
	s.Memory().SetFact("last.deleted", "file", "notes.md", 0.95, "action", 0)
	r := NewRunner(RunnerDeps{Space: s, Request: "delete it to trash"})
	if got := r.deleteName(&Resolution{Params: map[string]any{}}); got != "notes.md" {
		t.Errorf("deleteName(delete it to trash) = %q, want the entry named last (notes.md)", got)
	}
}

// The file manager's deeper requests are recognised before the general
// resolution (a "show hidden files" request once navigated the file manager
// to /root, and "hide hidden files" resolved to closing the file manager).
func TestR3anFmDepthRequestRecognition(t *testing.T) {
	for _, req := range []string{"show hidden files", "hide hidden files", "show dotfiles", "toggle hidden files"} {
		if !reHiddenFilesReq.MatchString(req) {
			t.Errorf("reHiddenFilesReq does not match %q", req)
		}
	}
	for _, req := range []string{"open a terminal in this folder", "open terminal here", "open a terminal in the current folder"} {
		if !reTerminalHereReq.MatchString(req) {
			t.Errorf("reTerminalHereReq does not match %q", req)
		}
	}
	if reTerminalHereReq.MatchString("open a terminal") {
		t.Error("reTerminalHereReq matches a plain open terminal")
	}
	if reTerminalHereReq.MatchString("list files in terminal") {
		t.Error("reTerminalHereReq matches a terminal listing")
	}
	for _, req := range []string{"change the permissions of script.sh to executable", "make script.sh executable", "chmod +x script.sh"} {
		if !rePermissionsReq.MatchString(req) {
			t.Errorf("rePermissionsReq does not match %q", req)
		}
	}
	for _, req := range []string{"empty the trash", "empty trash"} {
		if !reEmptyTrashReq.MatchString(req) {
			t.Errorf("reEmptyTrashReq does not match %q", req)
		}
	}
	if !reEmptyTrashReq.MatchString("empty the trash") || reEmptyTrashReq.MatchString("empty the folder") {
		t.Error("reEmptyTrashReq matches the wrong requests")
	}
}

// hiddenDirEntries lists only the dot-entries of a folder.
func TestR3anHiddenDirEntries(t *testing.T) {
	dir := t.TempDir()
	for _, n := range []string{"report.txt", ".hidden_note.txt", ".config", "notes.md"} {
		if err := os.WriteFile(filepath.Join(dir, n), []byte("x"), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	got := hiddenDirEntries(dir)
	if len(got) != 2 || got[0] != ".config" || got[1] != ".hidden_note.txt" {
		t.Fatalf("hiddenDirEntries = %v, want [.config .hidden_note.txt]", got)
	}
}

// procHasCwd finds the working directory of a process on this computer: the
// test's own folder is found.
func TestR3anProcHasCwd(t *testing.T) {
	cwd, err := os.Getwd()
	if err != nil {
		t.Fatal(err)
	}
	if !procHasCwd(cwd) {
		t.Errorf("procHasCwd(%q) = false, want true (this test process runs there)", cwd)
	}
	if procHasCwd("/nonexistent-folder-for-r3an") {
		t.Error("procHasCwd(nonexistent) = true")
	}
}

// trashHasEntry reads the freedesktop trash folder of the user.
func TestR3anTrashHasEntry(t *testing.T) {
	dir := trashFilesDir()
	if dir == "" || !filepath.IsAbs(dir) {
		t.Fatalf("trashFilesDir = %q", dir)
	}
	if !strings.HasSuffix(dir, filepath.Join(".local", "share", "Trash", "files")) {
		t.Fatalf("trashFilesDir = %q, want the freedesktop trash folder", dir)
	}
	if trashHasEntry("no-such-file-r3an-xyz") {
		t.Error("trashHasEntry found a file that is not in the trash")
	}
}
