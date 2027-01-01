package conceptspace

import (
	"archive/tar"
	"archive/zip"
	"compress/gzip"
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- helpers: real archives on disk ----------------------------------------

// writeTarGz writes a real gzip-compressed tar archive holding files (name →
// content), so the tar listing and extraction read a genuine archive.
func writeTarGz(t *testing.T, path string, files map[string]string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	f, err := os.Create(path)
	if err != nil {
		t.Fatal(err)
	}
	gz := gzip.NewWriter(f)
	tw := tar.NewWriter(gz)
	for name, body := range files {
		if strings.HasSuffix(name, "/") {
			if err := tw.WriteHeader(&tar.Header{Name: name, Mode: 0o755, Typeflag: tar.TypeDir}); err != nil {
				t.Fatal(err)
			}
			continue
		}
		hdr := &tar.Header{Name: name, Mode: 0o644, Size: int64(len(body)), Typeflag: tar.TypeReg}
		if err := tw.WriteHeader(hdr); err != nil {
			t.Fatal(err)
		}
		if _, err := tw.Write([]byte(body)); err != nil {
			t.Fatal(err)
		}
	}
	if err := tw.Close(); err != nil {
		t.Fatal(err)
	}
	if err := gz.Close(); err != nil {
		t.Fatal(err)
	}
	if err := f.Close(); err != nil {
		t.Fatal(err)
	}
}

// writeZip writes a real zip archive holding files (name → content).
func writeZip(t *testing.T, path string, files map[string]string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	f, err := os.Create(path)
	if err != nil {
		t.Fatal(err)
	}
	zw := zip.NewWriter(f)
	for name, body := range files {
		w, err := zw.Create(name)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := w.Write([]byte(body)); err != nil {
			t.Fatal(err)
		}
	}
	if err := zw.Close(); err != nil {
		t.Fatal(err)
	}
	if err := f.Close(); err != nil {
		t.Fatal(err)
	}
}

// ---- 'exit repl' / 'close repl': the REPL really closes --------------------

// A request to close the Python REPL that is running in a terminal types
// exit() at the >>> prompt and confirms the shell prompt came back; the
// answer says it exited, never that something was already closed.
func TestExitReplClosesTheRunningPythonREPL(t *testing.T) {
	for _, req := range []string{"exit repl", "close repl", "quit python", "close the python repl"} {
		home := shortTempDir(t)
		s := newTestSpace(t)
		d := newFakeFSDesktop(t, home)
		d.openTerminal(home)
		pythonReplTerminal(d)
		r, rep := d.runner(s, req, false)
		if err := r.Run(context.Background()); err != nil {
			t.Fatalf("%q: run: %v", req, err)
		}
		if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
			t.Fatalf("%q: outcome = %+v (%s), want completed", req, r.Episode(), rep.detail)
		}
		if !strings.Contains(strings.Join(d.typed, "|"), "exit()") {
			t.Fatalf("%q: exit() was not typed at the >>> prompt: %q", req, d.typed)
		}
		if d.term == nil || d.term.repl {
			t.Fatalf("%q: the REPL is still running after the request", req)
		}
		if !strings.Contains(rep.detail, "exited") || !strings.Contains(rep.detail, "shell prompt") {
			t.Fatalf("%q: detail = %q, want the shell prompt reported back", req, rep.detail)
		}
		if f, ok := s.Memory().GetFact("last.opened"); ok && f.ConceptID == "app.python" {
			t.Fatalf("%q: last.opened still names Python after it exited: %+v", req, f)
		}
	}
}

// A REPL that does not exit after exit() (the >>> prompt still on screen)
// is reported as not closed — broken, never a false success.
func TestExitReplReportsAReplStillRunning(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	pythonReplTerminal(d)
	d.stuckRepl = true
	r, rep := d.runner(s, "exit repl", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusBroken {
		t.Fatalf("outcome = %+v (%s), want broken (the REPL is still on screen)", r.Episode(), rep.detail)
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "exit()") {
		t.Fatalf("exit() was not typed at the >>> prompt: %q", d.typed)
	}
	if !strings.Contains(rep.detail, "still running") {
		t.Fatalf("detail = %q, want it to say the REPL is still running", rep.detail)
	}
}

// With no REPL on screen (a terminal at its shell prompt), "exit repl" says
// no REPL is running instead of pretending it closed one.
func TestExitReplWithNoReplRunningSaysSo(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "exit repl", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if !strings.Contains(rep.detail, "no python REPL") {
		t.Fatalf("detail = %q, want it to say no REPL is running", rep.detail)
	}
	if strings.Contains(strings.Join(d.typed, "|"), "exit()") {
		t.Fatalf("exit() was typed where no REPL runs: %q", d.typed)
	}
}

// The words a person uses to end the REPL name the close action on Python.
func TestReplExitResolutionIsCloseOnPython(t *testing.T) {
	g := SeedGraph()
	for _, req := range []string{"exit repl", "close repl", "quit python", "exit python", "close the python repl"} {
		res := ResolveLocalCtx(g, req, ResolveContext{})
		if res == nil || res.ActionID != "act.close" || res.ConceptID != "app.python" {
			t.Fatalf("%q → %+v, want act.close on app.python", req, res)
		}
	}
}

// ---- 'unpack downloaded archive': the archive is found and unpacked --------

// After a download with no working-memory fact (a fresh session), "unpack
// downloaded archive" finds the archive in Downloads, unpacks it into a
// folder named after it, checks the files exist and reports them.
func TestUnpackDownloadedArchiveFindsItInDownloads(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	dl := filepath.Join(home, "Downloads")
	archive := filepath.Join(dl, "test.tar.gz")
	writeTarGz(t, archive, map[string]string{"hello.txt": "hello archive\n", "notes.txt": "second file\n"})

	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "unpack downloaded archive", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s), want completed", r.Episode(), rep.detail)
	}
	folder := filepath.Join(dl, "test")
	if _, err := os.Stat(filepath.Join(folder, "hello.txt")); err != nil {
		t.Fatalf("hello.txt was not unpacked into %s: %v (detail %q)", folder, err, rep.detail)
	}
	if _, err := os.Stat(filepath.Join(folder, "notes.txt")); err != nil {
		t.Fatalf("notes.txt was not unpacked into %s: %v", folder, err)
	}
	if f, ok := s.Memory().GetFact("last.extracted"); !ok || f.Value != folder {
		t.Fatalf("last.extracted = %+v (ok=%v), want %s", f, ok, folder)
	}
	if !strings.Contains(rep.detail, "unpacked") || !strings.Contains(rep.detail, folder) || !strings.Contains(rep.detail, "hello.txt") {
		t.Fatalf("detail = %q, want the folder and what is in it", rep.detail)
	}
}

// A tarball that carries one top-level folder unpacks next to the archive:
// the unpacked folder is that folder (not a folder inside a folder).
func TestUnpackTarballWithTopFolderUnpacksNextToIt(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	dl := filepath.Join(home, "Downloads")
	archive := filepath.Join(dl, "mytool-1.0.tar.gz")
	writeTarGz(t, archive, map[string]string{"mytool-1.0/README.md": "readme\n", "mytool-1.0/src/main.c": "int main(){}\n"})

	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "unpack the downloaded archive", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	folder := filepath.Join(dl, "mytool-1.0")
	if _, err := os.Stat(filepath.Join(folder, "README.md")); err != nil {
		t.Fatalf("README.md is not in %s: %v", folder, err)
	}
	if _, err := os.Stat(filepath.Join(dl, "mytool-1.0", "mytool-1.0")); err == nil {
		t.Fatalf("the archive was nested into a folder inside its own folder")
	}
	if f, ok := s.Memory().GetFact("last.extracted"); !ok || f.Value != folder {
		t.Fatalf("last.extracted = %+v (ok=%v), want %s", f, ok, folder)
	}
}

// A zip unpacked with no download fact: its loose files go into a folder
// named after the archive, and the files are verified on disk.
func TestUnpackZipIntoFolderNamedAfterIt(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	dl := filepath.Join(home, "Downloads")
	archive := filepath.Join(dl, "bundle.zip")
	writeZip(t, archive, map[string]string{"docs/readme.txt": "hi\n", "run.sh": "echo hi\n"})

	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "unzip it", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	folder := filepath.Join(dl, "bundle")
	if _, err := os.Stat(filepath.Join(folder, "run.sh")); err != nil {
		t.Fatalf("run.sh was not unpacked into %s: %v (detail %q)", folder, err, rep.detail)
	}
	if _, err := os.Stat(filepath.Join(folder, "docs", "readme.txt")); err != nil {
		t.Fatalf("docs/readme.txt was not unpacked into %s: %v", folder, err)
	}
	typed := strings.Join(d.typed, "|")
	if !strings.Contains(typed, "unzip") && !strings.Contains(typed, "python3 -m zipfile") {
		t.Fatalf("the zip was not unpacked with unzip or python3 -m zipfile: %q", typed)
	}
}

// A .deb unpacks with dpkg-deb -x into a folder named after it.
func TestUnpackDebWithDpkgDeb(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	dl := filepath.Join(home, "Downloads")
	archive := filepath.Join(dl, "tool_1.0_amd64.deb")
	if err := os.MkdirAll(dl, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(archive, []byte("!<arch>\ndeb"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	d.debFiles = map[string][]string{archive: {"usr/bin/tool", "usr/share/doc/tool/README"}}
	r, rep := d.runner(s, "unpack the downloaded archive", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if _, err := os.Stat(filepath.Join(dl, "tool_1.0_amd64", "usr", "bin", "tool")); err != nil {
		t.Fatalf("dpkg-deb -x did not put usr/bin/tool under the folder named after the archive: %v (detail %q)", err, rep.detail)
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "dpkg-deb -x") {
		t.Fatalf("the .deb was not unpacked with dpkg-deb -x: %q", d.typed)
	}
}

// With no archive anywhere to unpack, the answer says so (broken), never
// "the concept space knows no way to extract file".
func TestUnpackWithNoArchiveFailsHonestly(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	if err := os.MkdirAll(filepath.Join(home, "Downloads"), 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "unpack downloaded archive", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusBroken {
		t.Fatalf("outcome = %+v (%s), want broken", r.Episode(), rep.detail)
	}
	if !strings.Contains(rep.detail, "no archive") {
		t.Fatalf("detail = %q, want it to say no archive was found", rep.detail)
	}
	if strings.Contains(rep.detail, "no way to extract") {
		t.Fatalf("detail = %q, still the old 'no way' failure", rep.detail)
	}
}

// ---- helpers: archive formats, names, tools --------------------------------

func TestArchiveStemAndTopDir(t *testing.T) {
	cases := map[string]string{
		"test.tar.gz":          "test",
		"linux-6.1.197.tar.xz": "linux-6.1.197",
		"pkg_1.0_amd64.deb":    "pkg_1.0_amd64",
		"bundle.zip":           "bundle",
		"notes.txt.gz":         "notes.txt",
	}
	for in, want := range cases {
		if got := archiveStem(in); got != want {
			t.Errorf("archiveStem(%q) = %q, want %q", in, got, want)
		}
	}
	dir := t.TempDir()
	top := filepath.Join(dir, "src.tar.gz")
	writeTarGz(t, top, map[string]string{"linux-6.1.197/Makefile": "all:\n", "linux-6.1.197/README": "x\n"})
	if got := archiveTopDir(top); got != "linux-6.1.197" {
		t.Errorf("archiveTopDir(loose tree) = %q, want linux-6.1.197", got)
	}
	loose := filepath.Join(dir, "loose.tar.gz")
	writeTarGz(t, loose, map[string]string{"hello.txt": "hi\n", "notes.txt": "x\n"})
	if got := archiveTopDir(loose); got != "" {
		t.Errorf("archiveTopDir(loose files) = %q, want none", got)
	}
	zp := filepath.Join(dir, "z.zip")
	writeZip(t, zp, map[string]string{"a/b.txt": "x\n", "a/c.txt": "y\n"})
	if got := archiveTopDir(zp); got != "a" {
		t.Errorf("archiveTopDir(zip with one folder) = %q, want a", got)
	}
}

// The archive formats and the extraction ways are in the concept space: an
// archive affords extracting, and act.extract has its shell way.
func TestArchiveConceptsAndWays(t *testing.T) {
	g := SeedGraph()
	for _, id := range []string{"file.archive.tar", "file.archive.zip", "file.archive.deb"} {
		if _, ok := g.Get(id); !ok {
			t.Fatalf("concept %q missing", id)
		}
		if !g.IsA(id, "file.archive") {
			t.Fatalf("%q must be a kind of file.archive", id)
		}
	}
	s := newTestSpace(t)
	if plans := s.Plans("act.extract", "file.archive"); len(plans) == 0 {
		t.Fatal("act.extract has no way on file.archive")
	}
	if plans := s.Plans("act.extract", "file.archive.zip"); len(plans) == 0 {
		t.Fatal("act.extract has no way on file.archive.zip")
	}
	for _, req := range []string{"unpack downloaded archive", "extract the archive", "unzip it", "extract the zip file"} {
		res := ResolveLocalCtx(g, req, ResolveContext{})
		if res == nil || res.ActionID != "act.extract" {
			t.Fatalf("%q → %+v, want act.extract", req, res)
		}
	}
}

// "What is in the archive?" lists the archive's entries (the newest archive
// in Downloads when the question names none), never its bytes read as text.
func TestArchiveListingQuestionAnswersEntries(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	dl := filepath.Join(home, "Downloads")
	archive := filepath.Join(dl, "test.tar.gz")
	writeTarGz(t, archive, map[string]string{"hello.txt": "hello archive\n", "notes.txt": "second file\n"})

	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "what is in the archive?"})
	got := r.fileContentsAnswer(nil, &Question{Kind: "file", About: "file"})
	if !strings.Contains(got, "hello.txt") || !strings.Contains(got, "notes.txt") {
		t.Errorf("answer = %q, want the archive's entries listed", got)
	}
	if !strings.Contains(got, archive) {
		t.Errorf("answer = %q, want the archive path named", got)
	}
	// A named archive (a .zip) is listed the same way.
	zp := filepath.Join(dl, "bundle.zip")
	writeZip(t, zp, map[string]string{"docs/readme.txt": "hi\n", "run.sh": "echo hi\n"})
	got = r.fileContentsAnswer(nil, &Question{Kind: "file", About: "file", Query: zp})
	if !strings.Contains(got, "docs/readme.txt") || !strings.Contains(got, "run.sh") {
		t.Errorf("zip answer = %q, want its entries listed", got)
	}
}

// An archive named by its path ("unpack /root/Downloads/test.tar.gz") with no
// destination named unpacks into a folder named after it (loose files) or
// next to the archive into its own top folder — never loose into Downloads.
func TestUnpackNamedArchivePathDefaultsItsFolder(t *testing.T) {
	dir := t.TempDir()
	loose := filepath.Join(dir, "test.tar.gz")
	writeTarGz(t, loose, map[string]string{"hello.txt": "hi\n"})
	req := "unpack " + loose
	op, why := extractOp(req, strings.ToLower(req), pathsIn(req))
	if op == nil || why != "" {
		t.Fatalf("extractOp = %v, %q", op, why)
	}
	wantDest := filepath.Join(dir, "test")
	if !strings.Contains(op.cmd, wantDest) {
		t.Fatalf("loose tarball command = %q, want it unpacked into %s", op.cmd, wantDest)
	}
	// A tarball with its own top folder unpacks next to the archive.
	top := filepath.Join(dir, "mytool-1.0.tar.gz")
	writeTarGz(t, top, map[string]string{"mytool-1.0/README.md": "x\n"})
	req = "unpack " + top
	op, why = extractOp(req, strings.ToLower(req), pathsIn(req))
	if op == nil || why != "" {
		t.Fatalf("extractOp(top folder) = %v, %q", op, why)
	}
	if strings.Contains(op.cmd, "mytool-1.0/mytool-1.0") || !strings.Contains(op.cmd, "-C "+shellQuote(dir)) {
		t.Fatalf("top-folder tarball command = %q, want it unpacked next to the archive into %s", op.cmd, dir)
	}
}

// "unpack test.tar.gz" names the file without a folder: it is looked for in
// Downloads.
func TestUnpackNamedArchiveInDownloads(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	dl := filepath.Join(home, "Downloads")
	writeTarGz(t, filepath.Join(dl, "test.tar.gz"), map[string]string{"hello.txt": "hi\n"})
	writeTarGz(t, filepath.Join(dl, "zzz-newer.tar.gz"), map[string]string{"other.txt": "x\n"})
	// Make the named archive the older one: the name decides, not the time.
	old := time.Now().Add(-time.Hour)
	_ = os.Chtimes(filepath.Join(dl, "test.tar.gz"), old, old)

	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "unpack test.tar.gz", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if _, err := os.Stat(filepath.Join(dl, "test", "hello.txt")); err != nil {
		t.Fatalf("test.tar.gz was not unpacked into %s: %v (detail %q)", filepath.Join(dl, "test"), err, rep.detail)
	}
}

// "extract the downloaded zip to DIR" unpacks into the folder the request
// names.
func TestUnpackIntoNamedDestination(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	dl := filepath.Join(home, "Downloads")
	writeZip(t, filepath.Join(dl, "bundle.zip"), map[string]string{"run.sh": "echo hi\n"})
	out := filepath.Join(home, "out")
	if err := os.MkdirAll(out, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "extract the downloaded zip to "+out, false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if _, err := os.Stat(filepath.Join(out, "run.sh")); err != nil {
		t.Fatalf("run.sh was not unpacked into %s: %v (detail %q)", out, err, rep.detail)
	}
}
