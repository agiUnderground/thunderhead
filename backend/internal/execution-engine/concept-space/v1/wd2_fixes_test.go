package conceptspace

import (
	"image"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// A text line inside an application window whose reading happens to match a
// lock screen alias ("greeter") is not a lock screen: the screen is only
// locked when the lock surface (pixel.lock-screen / x11.env) or a locker
// window says so. A browser page's line once locked the whole desktop out.
func TestLockScreenCoversIgnoresLabelTextInAppWindow(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(1920, 1080).withPanel().img
	// A Chromium window covering half the screen.
	x11 := `{"windows":[{"id":35651590,"title":"Example Domain - Chromium","class":"Chromium-browser","instance":"chromium-browser","type":"normal","x":-6,"y":27,"width":977,"height":1075,"active":true,"state":[]}]}`
	obs := s.NewObservation(img, x11, image.Pt(500, 500), true, 0)
	// The letters prober's fuzzy reading of a page line as "greeter".
	obs.Add(&Evidence{ConceptID: "de.lock-screen", ProberID: "pixel.letters", Conf: 0.87,
		Rect: Rect{634, 403, 1148, 417}, Details: map[string]any{"text": "vlwl xdotool", "alias": "greeter", "match": 0.643}})
	if lockScreenCovers(obs) {
		t.Fatal("lockScreenCovers = true for a 514x14 text label inside an application window")
	}
	// The lock surface prober covering the screen IS a lock screen.
	obs2 := s.NewObservation(img, x11, image.Pt(500, 500), true, 0)
	obs2.Add(&Evidence{ConceptID: "de.lock-screen", ProberID: "pixel.lock-screen", Conf: 0.88, Rect: Rect{0, 0, 1920, 1080}})
	if !lockScreenCovers(obs2) {
		t.Fatal("lockScreenCovers = false for the lock surface prober over the whole screen")
	}
	// A locker window covering the screen IS a lock screen.
	obs3 := s.NewObservation(img, lockedX11JSON(), image.Pt(960, 540), true, 0)
	if !lockScreenCovers(obs3) {
		t.Fatal("lockScreenCovers = false for a locker program's window")
	}
}

func TestFindReplaceRequestParses(t *testing.T) {
	for _, tc := range []struct{ text, find, repl string }{
		{"find and replace draft with final", "draft", "final"},
		{"find & replace draft with final", "draft", "final"},
		{"replace draft with final", "draft", "final"},
		{"replace all occurrences of draft with final", "draft", "final"},
		{`find and replace "old text" with "new text"`, "old text", "new text"},
		{"replace todo with done in the file", "todo", "done"},
	} {
		f, r, ok := findReplaceRequest(tc.text)
		if !ok || f != tc.find || r != tc.repl {
			t.Errorf("findReplaceRequest(%q) = %q, %q, %v; want %q, %q", tc.text, f, r, ok, tc.find, tc.repl)
		}
	}
	for _, text := range []string{"find the word draft", "replace the file /root/a.txt", "type draft", "go to the end"} {
		if _, _, ok := findReplaceRequest(text); ok {
			t.Errorf("findReplaceRequest(%q) parsed as find-and-replace", text)
		}
	}
}

func TestFmTransferParts(t *testing.T) {
	for _, tc := range []struct{ text, verb, src, dst string }{
		{"copy summary.txt to /root/office/archive/", "copy", "summary.txt", "/root/office/archive/"},
		{"move taxes.txt to /root/office/drafts/", "move", "taxes.txt", "/root/office/drafts/"},
		{"copy the file summary.txt into the archive folder", "copy", "summary.txt", "archive folder"},
		{"move the file notes.txt to /root/archive", "move", "notes.txt", "/root/archive"},
	} {
		v, s, d, ok := fmTransferParts(tc.text)
		if !ok || v != tc.verb || s != tc.src || d != tc.dst {
			t.Errorf("fmTransferParts(%q) = %q, %q, %q, %v; want %q, %q, %q", tc.text, v, s, d, ok, tc.verb, tc.src, tc.dst)
		}
	}
	// A request with no destination is not a transfer.
	if _, _, _, ok := fmTransferParts("copy the file"); ok {
		t.Error("fmTransferParts(\"copy the file\") parsed as a transfer")
	}
}

func TestSearchTermKeepsCase(t *testing.T) {
	rest := "ERROR in /root/office/logs/app.log"
	low := strings.ToLower(rest)
	got := searchTerm(rest, low, "/root/office/logs/app.log")
	if got != "ERROR" {
		t.Fatalf("searchTerm = %q, want ERROR (the term is kept as written: grep is case-sensitive)", got)
	}
	if got := searchTerm("for banana in /root/fruits.txt", "for banana in /root/fruits.txt", "/root/fruits.txt"); got != "banana" {
		t.Fatalf("searchTerm(for banana) = %q, want banana", got)
	}
}

func TestGrepNoMatchIsNotAFailedCommand(t *testing.T) {
	dir := t.TempDir()
	f := filepath.Join(dir, "app.log")
	if err := os.WriteFile(f, []byte("INFO start\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	op, why := findOp("grep ERROR in "+f, []string{f})
	if op == nil || why != "" {
		t.Fatalf("findOp = %v, %q", op, why)
	}
	if !strings.Contains(op.cmd, "|| [ $? -eq 1 ]") {
		t.Fatalf("grep command %q does not turn exit 1 (no match) into an honest answer", op.cmd)
	}
	if !strings.Contains(op.cmd, `'ERROR'`) {
		t.Fatalf("grep command %q does not keep the search term's case", op.cmd)
	}
}

func TestUniqCountOpSortsAndCounts(t *testing.T) {
	dir := t.TempDir()
	f := filepath.Join(dir, "hosts.txt")
	if err := os.WriteFile(f, []byte("server1\nserver2\nserver1\nserver3\nserver2\nserver1\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	req := "how many times does each host appear in " + f
	op, why := uniqCountOp(req, pathsIn(req))
	if op == nil || why != "" {
		t.Fatalf("uniqCountOp = %v, %q", op, why)
	}
	if !strings.Contains(op.cmd, "sort --") || !strings.Contains(op.cmd, "| uniq -c") {
		t.Fatalf("uniq count command = %q, want sort | uniq -c", op.cmd)
	}
	if msg := op.message("      3 server1\n      2 server2\n      1 server3\n"); !strings.Contains(msg, "server1 (3)") || !strings.Contains(msg, "server2 (2)") {
		t.Fatalf("uniq count message = %q", msg)
	}
	// "count the .txt files in DIR" is still the file count, not uniq.
	req = "count the .txt files in " + dir
	if op, _ := uniqCountOp(req, pathsIn(req)); op != nil {
		t.Fatalf("uniqCountOp took the file-count request: %q", op.cmd)
	}
	// countOp still handles the file count.
	if op, _ := countOp(req, pathsIn(req)); op == nil || !strings.Contains(op.cmd, "wc -l") {
		t.Fatalf("countOp = %v, want a wc -l of files", op)
	}
}

func TestExtractAndCompressOps(t *testing.T) {
	dir := t.TempDir()
	archive := filepath.Join(dir, "logs.tar.gz")
	if err := os.WriteFile(archive, []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	dst := filepath.Join(dir, "drafts")
	if err := os.Mkdir(dst, 0o755); err != nil {
		t.Fatal(err)
	}
	req := "extract the archive " + archive + " into " + dst
	low := strings.ToLower(req)
	paths := pathsIn(req)
	op, why := extractOp(req, low, paths)
	if op == nil || why != "" {
		t.Fatalf("extractOp = %v, %q", op, why)
	}
	if !strings.Contains(op.cmd, "tar -xf") || !strings.Contains(op.cmd, "-C ") {
		t.Fatalf("extract command = %q, want tar -xf … -C …", op.cmd)
	}
	// The noun "archive" of the extract request must not compress anything.
	if cop, _ := compressOp(low, paths); cop != nil {
		t.Fatalf("compressOp took an extract request: %q", cop.cmd)
	}
	// A real compress request still compresses.
	src := filepath.Join(dir, "logs")
	_ = os.Mkdir(src, 0o755)
	creq := "compress the folder " + src + " into " + filepath.Join(dir, "out.tar.gz")
	if cop, _ := compressOp(strings.ToLower(creq), pathsIn(creq)); cop == nil || !strings.Contains(cop.cmd, "tar -czf") {
		t.Fatalf("compressOp = %v, want tar -czf", cop)
	}
}

func TestArchiveListOpListsEntries(t *testing.T) {
	dir := t.TempDir()
	archive := filepath.Join(dir, "logs.tar.gz")
	if err := os.WriteFile(archive, []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	low := strings.ToLower("list the contents of the archive " + archive)
	op, why := archiveListOp(low, archive, archive)
	if op == nil || why != "" {
		t.Fatalf("archiveListOp = %v, %q", op, why)
	}
	if !strings.Contains(op.cmd, "tar -tzf") {
		t.Fatalf("archive list command = %q, want tar -tzf", op.cmd)
	}
	if msg := op.message("app.log\nnotes.txt\n"); !strings.Contains(msg, "app.log") || !strings.Contains(msg, "notes.txt") {
		t.Fatalf("archive list message = %q", msg)
	}
	// A text file is not listed as an archive even with the word "archive".
	if op, _ := archiveListOp("read the file "+filepath.Join(dir, "a.txt"), "a.txt", filepath.Join(dir, "a.txt")); op != nil {
		t.Fatalf("archiveListOp took a text file: %q", op.cmd)
	}
}

func TestDuQuestionOpUsesDuForAFolder(t *testing.T) {
	dir := t.TempDir()
	req := "how much disk space does " + dir + " use?"
	op := duQuestionOp(strings.ToLower(req), pathsIn(req))
	if op == nil {
		t.Fatal("duQuestionOp = nil for \"how much disk space does <folder> use?\"")
	}
	if !strings.Contains(op.cmd, "du -sh") || !strings.Contains(op.cmd, dir) {
		t.Fatalf("du command = %q, want du -sh <folder>", op.cmd)
	}
	if msg := op.message("84M\t" + dir + "\n"); !strings.Contains(msg, "84M") {
		t.Fatalf("du message = %q", msg)
	}
	// "how much disk space is free?" stays df.
	if op := duQuestionOp("how much disk space is free?", nil); op != nil {
		t.Fatalf("duQuestionOp took the free-space question: %q", op.cmd)
	}
	if op := shellQuestionOp("how much disk space is free?"); op == nil || op.cmd != "df -h /" {
		t.Fatalf("shellQuestionOp = %v, want df -h /", op)
	}
}

func TestFmOrderMatches(t *testing.T) {
	dir := t.TempDir()
	for name, size := range map[string]int{"b.txt": 20, "a.txt": 10, "c.txt": 30} {
		if err := os.WriteFile(filepath.Join(dir, name), make([]byte, size), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	if ok, _ := fmOrderMatches(dir, []string{"a.txt", "b.txt", "c.txt"}, "name"); !ok {
		t.Error("name order a,b,c not accepted")
	}
	if ok, _ := fmOrderMatches(dir, []string{"c.txt", "b.txt", "a.txt"}, "name"); ok {
		t.Error("reversed name order accepted as sorted by name")
	}
	if ok, _ := fmOrderMatches(dir, []string{"a.txt", "b.txt", "c.txt"}, "size"); !ok {
		t.Error("size order a(10),b(20),c(30) not accepted")
	}
	if ok, _ := fmOrderMatches(dir, []string{"c.txt", "a.txt", "b.txt"}, "size"); ok {
		t.Error("wrong size order accepted")
	}
}

// In a crowded folder another file's caption can read as a similar name
// ("agendas.txt" shares 6 of the 8 letters of "taxes.txt"): the caption is
// matched against the folder's own entries, so a caption that is another
// file is never taken for the wanted one (the view is scrolled instead).
func TestFmPickLabelForDoesNotTakeASimilarName(t *testing.T) {
	dir := t.TempDir()
	for _, n := range []string{"agendas.txt", "budgets.txt", "contracts.txt", "taxes.txt", "summary.txt"} {
		if err := os.WriteFile(filepath.Join(dir, n), []byte("x"), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	labels := []fmLabel{
		{Text: "agendas.txt", Rect: Rect{100, 100, 180, 114}},
		{Text: "budgets.txt", Rect: Rect{200, 100, 280, 114}},
		{Text: "contracts.txt", Rect: Rect{300, 100, 390, 114}},
	}
	if l, ok := fmPickLabelFor(labels, dir, "taxes.txt"); ok {
		t.Fatalf("fmPickLabelFor(taxes.txt) took %q — a similar name, not the file", l.Text)
	}
	labels = append(labels, fmLabel{Text: "taxes.txt", Rect: Rect{100, 200, 170, 214}})
	l, ok := fmPickLabelFor(labels, dir, "taxes.txt")
	if !ok || l.Text != "taxes.txt" {
		t.Fatalf("fmPickLabelFor(taxes.txt) = %q, %v; want taxes.txt", l.Text, ok)
	}
	// A caption read with a dropped letter is still read as its entry.
	labels = []fmLabel{{Text: "taxes.tx", Rect: Rect{100, 200, 170, 214}}}
	if l, ok := fmPickLabelFor(labels, dir, "taxes.txt"); !ok || l.Rect.X0 != 100 {
		t.Fatalf("fmPickLabelFor(taxes.txt) on a clipped reading = %q, %v", l.Text, ok)
	}
}

// The geometric letter reader drops a leading "r" at caption size ("report"
// reads as "mport"): a caption is still matched to the folder's own entry
// by the share of the entry's letters it reads.
func TestFmPickLabelForHandlesMisreadCaptions(t *testing.T) {
	dir := t.TempDir()
	for _, n := range []string{"memos.txt", "minutes.txt", "orders.txt", "payments.txt", "payroll.txt", "receipts.txt", "rent.txt", "report.txt", "suppliers.txt", "taxes.txt", "travel.txt", "utilities.txt", "vendors.txt"} {
		if err := os.WriteFile(filepath.Join(dir, n), []byte("x"), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	cases := []struct{ read, want string }{
		{"mport'txt", "report.txt"},
		{"mnt'txt", "rent.txt"},
		{"tmvel'txt", "travel.txt"},
		{"mceipts'txt", "receipts.txt"},
		{"paymll'txt", "payroll.txt"},
		{"suppliers'txt", "suppliers.txt"},
	}
	for _, tc := range cases {
		labels := []fmLabel{{Text: tc.read, Rect: Rect{100, 100, 180, 114}}}
		l, ok := fmPickLabelFor(labels, dir, tc.want)
		if !ok {
			t.Errorf("fmPickLabelFor(%q, %s) did not match the misread caption", tc.want, tc.want)
			continue
		}
		if l.Text != tc.read {
			t.Errorf("fmPickLabelFor(%s) took %q", tc.want, l.Text)
		}
	}
	// A caption that is another file (read exactly) is still not the wanted one.
	labels := []fmLabel{{Text: "taxes.txt", Rect: Rect{100, 100, 180, 114}}}
	if l, ok := fmPickLabelFor(labels, dir, "report.txt"); ok {
		t.Fatalf("fmPickLabelFor(report.txt) took %q", l.Text)
	}
	// Too short to tell ("ii.."): no entry.
	labels = []fmLabel{{Text: "ii..", Rect: Rect{100, 100, 120, 114}}}
	if l, ok := fmPickLabelFor(labels, dir, "report.txt"); ok {
		t.Fatalf("fmPickLabelFor(report.txt) took garbage %q", l.Text)
	}
}

// A menu entry read with the letter reader's slips ("Armnge items", "By
// Nane") is still that entry.
func TestLabelNamesTextToleratesMenuMisreads(t *testing.T) {
	for _, tc := range []struct {
		read, want string
		ok         bool
	}{
		{"Armnge items", "arrange items", true},
		{"Arrange Items", "arrange items", true},
		{"By Name", "by name", true},
		{"By Nane", "by name", true},
		{"By Modification Date", "by modification date", true},
		{"Reload", "arrange items", false},
		{"Icon View", "by size", false},
	} {
		if got := labelNamesText(tc.read, tc.want); got != tc.ok {
			t.Errorf("labelNamesText(%q, %q) = %v, want %v", tc.read, tc.want, got, tc.ok)
		}
	}
}

// The buttons of the editor's Find and Replace dialog read with noise
// ("Cl Find", "(2 Repl", "x Close"); the dialog's own captions ("Replace
// with:") are not buttons.
func TestFindButtonLabelPicksTheButtonNotTheFieldCaption(t *testing.T) {
	labels := []fmLabel{
		{Text: "Search for", Rect: Rect{730, 475, 790, 489}},
		{Text: "Replace With", Rect: Rect{730, 515, 800, 529}},
		{Text: "Cl Find", Rect: Rect{900, 700, 960, 714}},
		{Text: "(2 Repl", Rect: Rect{990, 700, 1050, 714}},
		{Text: "x Close", Rect: Rect{1100, 700, 1150, 714}},
	}
	if b, ok := findButtonLabel(labels, "replace"); !ok || b.Text != "(2 Repl" {
		t.Fatalf("findButtonLabel(replace) = %q, %v; want the Replace button", b.Text, ok)
	}
	if b, ok := findButtonLabel(labels, "close"); !ok || b.Text != "x Close" {
		t.Fatalf("findButtonLabel(close) = %q, %v", b.Text, ok)
	}
	if b, ok := findButtonLabel(labels, "replace all"); ok {
		t.Fatalf("findButtonLabel(replace all) took %q", b.Text)
	}
}
