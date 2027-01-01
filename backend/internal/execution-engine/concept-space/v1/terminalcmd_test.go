package conceptspace

import (
	"archive/tar"
	"archive/zip"
	"compress/gzip"
	"context"
	"image"
	"image/color"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- A tiny shell for the terminal-command tests ---------------------------
//
// The engine types real shell lines (the wrapper that keepe a command's
// output, cat, mv, rm, cp, find, wc, grep, pwd, df, printf, tar). The fake
// terminal runs them against the real temporary directories the tests make,
// so the commands themselves are exercised, not just the words around them.

// splitShellFields splits a shell line into fields, keeping single-quoted
// pieces together (shellQuote's output) and unquoting them.
func splitShellFields(s string) []string {
	var out []string
	var cur strings.Builder
	inQ := false
	for i := 0; i < len(s); i++ {
		c := s[i]
		switch {
		case c == '\'' && !inQ:
			inQ = true
		case c == '\'' && inQ:
			inQ = false
		case (c == ' ' || c == '\t') && !inQ:
			if cur.Len() > 0 {
				out = append(out, cur.String())
				cur.Reset()
			}
		default:
			cur.WriteByte(c)
		}
	}
	if cur.Len() > 0 {
		out = append(out, cur.String())
	}
	return out
}

var rePrintfFake = regexp.MustCompile(`^printf\s+'%s\\n'\s+(.+?)\s+>\s+(\S+)$`)

// fakeShellExtra runs the shell commands the terminal-command layer types.
// handled is false for lines the older fake shell knows.
func (d *fakeFSDesktop) fakeShellExtra(core string) (lines []string, exit int, handled bool) {
	// The output-capturing wrapper: o=OUT; { cmd; } > $o 2>&1; r=$?; cat $o; (exit $r)
	if strings.HasPrefix(core, "o=") {
		if i := strings.Index(core, "; { "); i >= 0 {
			out := core[2:i]
			rest := core[i+4:]
			if j := strings.Index(rest, "; } > $o 2>&1; "); j >= 0 {
				inner := rest[:j]
				ilines, iex := d.fakeExecInner(inner)
				_ = os.WriteFile(out, []byte(strings.Join(ilines, "\n")+"\n"), 0o644)
				return ilines, iex, true
			}
		}
	}
	if strings.Contains(core, "| wc -l") || strings.HasPrefix(core, "wc -l") ||
		strings.HasPrefix(core, "cat -- ") || strings.HasPrefix(core, "mv -- ") ||
		strings.HasPrefix(core, "cp -r -- ") || strings.HasPrefix(core, "rm -f -- ") ||
		strings.HasPrefix(core, "rm -rf -- ") || strings.HasPrefix(core, "find ") ||
		strings.HasPrefix(core, "grep -n -- ") || core == "df -h /" ||
		strings.HasPrefix(core, "pwd > ") || (strings.HasPrefix(core, "cd ") && strings.Contains(core, " && pwd")) ||
		strings.HasPrefix(core, "tar -czf ") || strings.HasPrefix(core, "printf ") ||
		strings.Contains(core, " && tar -xf ") || strings.Contains(core, " && unzip ") ||
		strings.Contains(core, " && python3 -m zipfile ") || strings.Contains(core, " && dpkg-deb -x ") ||
		strings.HasPrefix(core, "ls -d -- ") || strings.Contains(core, " && ls -d -- ") ||
		strings.Contains(core, " && mv -- ") || strings.Contains(core, " && cp -r -- ") ||
		strings.Contains(core, " > ") {
		lines, exit = d.fakeExecInner(core)
		return lines, exit, true
	}
	return nil, 0, false
}

func (d *fakeFSDesktop) fakeExecInner(core string) (lines []string, exit int) {
	unq := shellUnquote
	switch {
	case strings.HasPrefix(core, "echo "):
		body := strings.TrimPrefix(core, "echo ")
		if i := strings.Index(body, " > "); i >= 0 {
			text := strings.TrimSpace(body[:i])
			target := unq(strings.TrimSpace(body[i+3:]))
			if err := os.WriteFile(target, []byte(text+"\n"), 0o644); err != nil {
				return []string{"bash: " + err.Error()}, 1
			}
			return nil, 0
		}
		return []string{body}, 0
	case strings.HasPrefix(core, "printf "):
		m := rePrintfFake.FindStringSubmatch(core)
		if m == nil {
			return []string{"bash: syntax error"}, 2
		}
		text, target := unq(m[1]), unq(m[2])
		if err := os.WriteFile(target, []byte(text+"\n"), 0o644); err != nil {
			return []string{"bash: " + err.Error()}, 1
		}
		return nil, 0
	case strings.HasPrefix(core, "pwd > "):
		target := unq(strings.TrimPrefix(core, "pwd > "))
		if err := os.WriteFile(target, []byte(d.term.cwd+"\n"), 0o644); err != nil {
			return []string{"bash: " + err.Error()}, 1
		}
		return nil, 0
	case core == "pwd":
		return []string{d.term.cwd}, 0
	case core == "df -h /":
		return []string{"Filesystem      Size  Used Avail Use% Mounted on", "/dev/sda1        50G   12G   38G  25% /"}, 0
	case strings.HasPrefix(core, "cd ") && strings.Contains(core, " && pwd"):
		f := splitShellFields(core)
		path := f[1]
		if st, err := os.Stat(path); err != nil || !st.IsDir() {
			return []string{"bash: cd: " + path + ": No such file or directory"}, 1
		}
		d.term.cwd = path
		return []string{path}, 0
	case strings.HasPrefix(core, "cat -- "):
		p := unq(strings.TrimPrefix(core, "cat -- "))
		b, err := os.ReadFile(p)
		if err != nil {
			return []string{"cat: " + p + ": No such file or directory"}, 1
		}
		return splitLines(string(b)), 0
	case strings.HasPrefix(core, "mv -- "):
		f := splitShellFields(core)
		if err := os.Rename(f[2], f[3]); err != nil {
			return []string{"mv: " + err.Error()}, 1
		}
		return nil, 0
	case strings.Contains(core, " && mv -- "):
		// mkdir -p -- DEST && mv -- SRC DEST
		parts := strings.SplitN(core, " && ", 2)
		dest := strings.TrimSpace(strings.TrimPrefix(parts[0], "mkdir -p -- "))
		dest = unq(dest)
		if err := os.MkdirAll(dest, 0o755); err != nil {
			return []string{"mkdir: " + err.Error()}, 1
		}
		f := splitShellFields(parts[1])
		if err := os.Rename(f[2], filepath.Join(dest, filepath.Base(f[2]))); err != nil {
			return []string{"mv: " + err.Error()}, 1
		}
		return nil, 0
	case strings.HasPrefix(core, "cp -r -- "):
		f := splitShellFields(core) // cp -r -- SRC DST
		if err := fakeCopy(f[3], f[4]); err != nil {
			return []string{"cp: " + err.Error()}, 1
		}
		return nil, 0
	case strings.Contains(core, " && cp -r -- "):
		parts := strings.SplitN(core, " && ", 2)
		dest := unq(strings.TrimSpace(strings.TrimPrefix(parts[0], "mkdir -p -- ")))
		if err := os.MkdirAll(dest, 0o755); err != nil {
			return []string{"mkdir: " + err.Error()}, 1
		}
		f := splitShellFields(parts[1]) // cp -r -- SRC DST
		if err := fakeCopy(f[3], dest); err != nil {
			return []string{"cp: " + err.Error()}, 1
		}
		return nil, 0
	case strings.HasPrefix(core, "rm -rf -- "), strings.HasPrefix(core, "rm -f -- "):
		f := splitShellFields(core)
		p := f[len(f)-1]
		if err := os.RemoveAll(p); err != nil {
			return []string{"rm: " + err.Error()}, 1
		}
		return nil, 0
	case strings.HasPrefix(core, "find "):
		return fakeFind(core)
	case strings.HasPrefix(core, "wc -l < "):
		p := unq(strings.TrimPrefix(core, "wc -l < "))
		b, err := os.ReadFile(p)
		if err != nil {
			return []string{"bash: " + p + ": No such file or directory"}, 1
		}
		n := 0
		for _, ln := range splitLines(string(b)) {
			if strings.TrimSpace(ln) != "" {
				n++
			}
		}
		return []string{itoa(n)}, 0
	case strings.HasPrefix(core, "grep -n -- "):
		f := splitShellFields(core)
		word, path := f[3], f[4]
		b, err := os.ReadFile(path)
		if err != nil {
			return []string{"grep: " + path + ": No such file or directory"}, 2
		}
		for i, ln := range splitLines(string(b)) {
			if strings.Contains(ln, word) {
				return []string{itoa(i+1) + ":" + ln}, 0
			}
		}
		return nil, 1
	case strings.HasPrefix(core, "ls -d -- "):
		p := unq(strings.TrimPrefix(core, "ls -d -- "))
		if _, err := os.Stat(p); err != nil {
			return []string{"ls: cannot access '" + p + "': No such file or directory"}, 2
		}
		return []string{p}, 0
	case strings.Contains(core, " && ls -d -- "):
		parts := strings.SplitN(core, " && ", 2)
		dest := unq(strings.TrimSpace(strings.TrimPrefix(parts[0], "mkdir -p -- ")))
		if err := os.MkdirAll(dest, 0o755); err != nil {
			return []string{"mkdir: cannot create directory: " + err.Error()}, 1
		}
		return []string{dest}, 0
	case strings.Contains(core, " && tar -xf "):
		// mkdir -p -- DEST && tar -xf ARCHIVE -C DEST (or into the archive's folder)
		parts := strings.SplitN(core, " && ", 2)
		dest := unq(strings.TrimSpace(strings.TrimPrefix(parts[0], "mkdir -p -- ")))
		f := splitShellFields(parts[1]) // tar -xf ARCHIVE -C DEST
		if len(f) < 4 {
			return []string{"tar: usage error"}, 2
		}
		archive, target := f[2], dest
		for i := 3; i+1 < len(f); i++ {
			if f[i] == "-C" {
				target = f[i+1]
			}
		}
		return d.fakeUnpack(archive, target)
	case strings.Contains(core, " && unzip "):
		// mkdir -p -- DEST && unzip -o -q ARCHIVE -d DEST
		parts := strings.SplitN(core, " && ", 2)
		dest := unq(strings.TrimSpace(strings.TrimPrefix(parts[0], "mkdir -p -- ")))
		f := splitShellFields(parts[1]) // unzip -o -q ARCHIVE -d DEST
		archive, target := "", dest
		for i := 1; i < len(f); i++ {
			switch f[i] {
			case "-d":
				if i+1 < len(f) {
					target = f[i+1]
				}
			default:
				if !strings.HasPrefix(f[i], "-") && archive == "" {
					archive = f[i]
				}
			}
		}
		return d.fakeUnpack(archive, target)
	case strings.Contains(core, " && python3 -m zipfile "):
		// mkdir -p -- DEST && python3 -m zipfile -e ARCHIVE DEST
		parts := strings.SplitN(core, " && ", 2)
		f := splitShellFields(parts[1]) // python3 -m zipfile -e ARCHIVE DEST
		if len(f) < 6 {
			return []string{"zipfile: usage error"}, 2
		}
		return d.fakeUnpack(f[4], f[5])
	case strings.Contains(core, " && dpkg-deb -x "):
		// mkdir -p -- DEST && dpkg-deb -x ARCHIVE DEST
		parts := strings.SplitN(core, " && ", 2)
		dest := unq(strings.TrimSpace(strings.TrimPrefix(parts[0], "mkdir -p -- ")))
		f := splitShellFields(parts[1]) // dpkg-deb -x ARCHIVE DEST
		if len(f) < 4 {
			return []string{"dpkg-deb: usage error"}, 2
		}
		return d.fakeDeb(f[2], f[3], dest)
	case strings.HasPrefix(core, "tar -czf "):
		f := splitShellFields(core)
		if err := os.WriteFile(f[2], []byte("tar"), 0o644); err != nil {
			return []string{"tar: " + err.Error()}, 1
		}
		return nil, 0
	case strings.Contains(core, " > "):
		// echo TEXT > FILE and other simple redirections.
		parts := strings.SplitN(core, " > ", 2)
		target := unq(strings.TrimSpace(parts[1]))
		text := strings.TrimSpace(parts[0])
		text = strings.TrimPrefix(text, "echo ")
		if err := os.WriteFile(target, []byte(text+"\n"), 0o644); err != nil {
			return []string{"bash: " + err.Error()}, 1
		}
		return nil, 0
	}
	return []string{"bash: " + core + ": command not found"}, 127
}

// fakeUnpack extracts a real tar(.gz) or zip archive into dir the way
// tar/unzip would: the fake terminal runs the commands with Go's stdlib so
// the files really appear on disk.
func (d *fakeFSDesktop) fakeUnpack(archive, dir string) ([]string, int) {
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return []string{"mkdir: " + err.Error()}, 1
	}
	low := strings.ToLower(archive)
	if strings.HasSuffix(low, ".zip") || strings.HasSuffix(low, ".jar") {
		zr, err := zip.OpenReader(archive)
		if err != nil {
			return []string{"unzip: " + err.Error()}, 9
		}
		defer zr.Close()
		for _, f := range zr.File {
			target := filepath.Join(dir, f.Name)
			if f.FileInfo().IsDir() || strings.HasSuffix(f.Name, "/") {
				_ = os.MkdirAll(target, 0o755)
				continue
			}
			_ = os.MkdirAll(filepath.Dir(target), 0o755)
			rc, err := f.Open()
			if err != nil {
				return []string{"unzip: " + err.Error()}, 9
			}
			b, _ := io.ReadAll(rc)
			_ = rc.Close()
			_ = os.WriteFile(target, b, 0o644)
		}
		return nil, 0
	}
	f, err := os.Open(archive)
	if err != nil {
		return []string{"tar: " + err.Error()}, 2
	}
	defer f.Close()
	var r io.Reader = f
	if strings.HasSuffix(low, ".gz") || strings.HasSuffix(low, ".tgz") {
		gz, err := gzip.NewReader(f)
		if err != nil {
			return []string{"tar: " + err.Error()}, 2
		}
		defer gz.Close()
		r = gz
	}
	tr := tar.NewReader(r)
	for {
		hdr, err := tr.Next()
		if err == io.EOF {
			break
		}
		if err != nil {
			return []string{"tar: " + err.Error()}, 2
		}
		target := filepath.Join(dir, hdr.Name)
		switch hdr.Typeflag {
		case tar.TypeDir:
			_ = os.MkdirAll(target, 0o755)
		case tar.TypeReg:
			_ = os.MkdirAll(filepath.Dir(target), 0o755)
			b, _ := io.ReadAll(tr)
			_ = os.WriteFile(target, b, 0o644)
		}
	}
	return nil, 0
}

// fakeDeb is dpkg-deb -x in the fake: the test registers the files a .deb
// holds (fakeFSDesktop.debFiles) and they are written under dir.
func (d *fakeFSDesktop) fakeDeb(archive, dir, _ string) ([]string, int) {
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return []string{"mkdir: " + err.Error()}, 1
	}
	files := d.debFiles[archive]
	if len(files) == 0 {
		return []string{"dpkg-deb: error: '" + archive + "' is not a Debian format archive"}, 2
	}
	for _, name := range files {
		target := filepath.Join(dir, name)
		_ = os.MkdirAll(filepath.Dir(target), 0o755)
		_ = os.WriteFile(target, []byte("deb\n"), 0o644)
	}
	return nil, 0
}

func fakeCopy(src, dst string) error {
	if st, err := os.Stat(dst); err == nil && st.IsDir() {
		dst = filepath.Join(dst, filepath.Base(src))
	}
	b, err := os.ReadFile(src)
	if err != nil {
		return err
	}
	return os.WriteFile(dst, b, 0o644)
}

func splitLines(s string) []string {
	s = strings.TrimRight(s, "\n")
	if s == "" {
		return nil
	}
	return strings.Split(s, "\n")
}

// fakeFind runs the find lines the terminal-command layer types.
func fakeFind(core string) (lines []string, exit int) {
	f := splitShellFields(core)
	dir := f[1]
	limitDepth := -1
	name := ""
	for i := 2; i < len(f); i++ {
		switch f[i] {
		case "-maxdepth":
			if i+1 < len(f) {
				limitDepth = atoi(f[i+1])
			}
		case "-name":
			if i+1 < len(f) {
				name = f[i+1]
			}
		}
	}
	wantCount := strings.Contains(core, "| wc -l")
	if st, err := os.Stat(dir); err != nil || !st.IsDir() {
		return []string{"find: '" + dir + "': No such file or directory"}, 1
	}
	var out []string
	entries, _ := os.ReadDir(dir)
	for _, e := range entries {
		if e.IsDir() || strings.HasPrefix(e.Name(), ".") {
			continue
		}
		if name != "" {
			ok, _ := filepath.Match(name, e.Name())
			if !ok {
				continue
			}
		}
		out = append(out, filepath.Join(dir, e.Name()))
	}
	_ = limitDepth
	if wantCount {
		return []string{itoa(len(out))}, 0
	}
	return out, 0
}

// ---- Parsing: the command line the user named ------------------------------

func TestExplicitShellCommand(t *testing.T) {
	cases := []struct{ text, want string }{
		{"run the command echo hello world > /root/greeting.txt", "echo hello world > /root/greeting.txt"},
		{"run command ls -la", "ls -la"},
		{"execute the command ls /root", "ls /root"},
		{"execute ls -la", "ls -la"},
		{"run /root/hello.sh", "/root/hello.sh"},
		{"run echo hi > /tmp/x", "echo hi > /tmp/x"},
		{"type ls in the terminal", "ls"},
		{"type echo hello in the terminal and press enter", "echo hello"},
		{"run the command ls in the terminal", "ls"},
		{"run the browser", ""},
		{"open a terminal", ""},
		{"run the calculator", ""},
		{"open a terminal and run /root/hello.sh", ""}, // a clause, not this whole sentence
		{"count the .txt files in /root/samples", ""},
	}
	for _, c := range cases {
		if got := explicitShellCommand(c.text); got != c.want {
			t.Errorf("explicitShellCommand(%q) = %q, want %q", c.text, got, c.want)
		}
	}
}

func TestRedirectTarget(t *testing.T) {
	for _, c := range []struct{ cmd, want string }{
		{"echo hello world > /root/greeting.txt", "/root/greeting.txt"},
		{"echo hi >> /tmp/log.txt", "/tmp/log.txt"},
		{"ls -la", ""},
		{"echo hi 2>&1", ""},
	} {
		if got := redirectTarget(c.cmd); got != c.want {
			t.Errorf("redirectTarget(%q) = %q, want %q", c.cmd, got, c.want)
		}
	}
}

// ---- Parsing: file operations asked in words -------------------------------

func TestShellOpForRequest(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	dir := t.TempDir()
	src := filepath.Join(dir, "oldname.txt")
	if err := os.WriteFile(src, []byte("data\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	dst := filepath.Join(dir, "newname.txt")
	keep := filepath.Join(dir, "keep.txt")
	_ = os.WriteFile(keep, []byte("keep\n"), 0o644)
	backup := filepath.Join(dir, "backup")
	samples := filepath.Join(dir, "samples")
	_ = os.MkdirAll(samples, 0o755)
	for _, n := range []string{"a.txt", "b.txt", "c.md"} {
		_ = os.WriteFile(filepath.Join(samples, n), []byte("x"), 0o644)
	}
	docs := filepath.Join(dir, "docs")
	_ = os.MkdirAll(docs, 0o755)
	_ = os.WriteFile(filepath.Join(docs, "plan.txt"), []byte("x"), 0o644)
	_ = os.WriteFile(filepath.Join(docs, "photo.png"), []byte("x"), 0o644)
	greet := filepath.Join(dir, "greeting.txt")
	_ = os.WriteFile(greet, []byte("hello world\n"), 0o644)

	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	mk := func(req string) *shellOp {
		r, _ := d.runner(s, req, false)
		op, why := r.shellOpForRequest(req)
		if why != "" {
			t.Fatalf("%q: unexpected refusal: %s", req, why)
		}
		return op
	}
	cases := []struct {
		req  string
		want string // substring of the command
	}{
		{"rename the file " + src + " to " + dst, "mv -- "},
		{"delete the file " + keep, "rm -f -- "},
		{"delete the folder " + samples + " and everything in it", "rm -rf -- "},
		{"copy " + keep + " to " + backup + "/", "mkdir -p -- "},
		{"copy " + keep + " to " + backup + "/", "cp -r -- "},
		{"move " + keep + " to " + samples + "/", "mv -- "},
		{"count the .txt files in " + samples, "-name '*.txt' | wc -l"},
		{"count the lines in " + greet, "wc -l < "},
		{"find all .txt files in " + docs, "-type f -name '*.txt'"},
		{"show me the contents of " + greet, "cat -- "},
		{"read " + greet + " back to me", "cat -- "},
		{"compress the folder " + samples + " into " + dir + "/samples.tar.gz", "tar -czf "},
		{"write the text hello world into " + greet, "printf '%s\\n' 'hello world' > "},
		{"create the folder " + dir + "/nest/a/b/c", "mkdir -p -- " + shellQuote(filepath.Join(dir, "nest/a/b/c"))},
		{"show the current directory", "pwd"},
		{"tell me how much disk space is free", "df -h /"},
	}
	for _, c := range cases {
		op := mk(c.req)
		if op == nil {
			t.Errorf("%q → no shell op", c.req)
			continue
		}
		if !strings.Contains(op.cmd, c.want) {
			t.Errorf("%q → cmd %q, want it to contain %q", c.req, op.cmd, c.want)
		}
	}
	// Not shell operations: the file manager's or a program's own.
	for _, req := range []string{
		"open a terminal",
		"open the Downloads folder in the file manager",
		"create a new folder called reports", // relative: the file manager's
		"rename the folder drafts to finals", // relative names: the file manager's
		"delete the file junk.txt",           // relative name: the file manager's
		"go to /etc in the file manager",     // the file manager's navigation
		"move the terminal window 300 pixels to the right",
		"open /root/todo.txt in the text editor",
	} {
		op, why := d.runnerMust(t, s, req).shellOpForRequest(req)
		if op != nil || why != "" {
			t.Errorf("%q → op %+v why %q, want none (not a terminal job)", req, op, why)
		}
	}
	// A missing file to delete is refused with a clear reason, not typed.
	r, _ := d.runner(s, "delete the file "+filepath.Join(dir, "missing.txt"), false)
	if op, why := r.shellOpForRequest("delete the file " + filepath.Join(dir, "missing.txt")); op != nil || !strings.Contains(why, "not there") {
		t.Errorf("deleting a missing file → op %+v why %q, want a clear refusal", op, why)
	}
}

// runnerMust builds a runner for a request (helper for the parser table).
func (d *fakeFSDesktop) runnerMust(t *testing.T, s *Space, req string) *Runner {
	t.Helper()
	r, _ := d.runner(s, req, false)
	return r
}

// ---- End to end: the command is typed in the terminal, run, and verified ---

func TestTerminalRunExplicitCommandWritesFile(t *testing.T) {
	home := t.TempDir()
	greet := filepath.Join(home, "greeting.txt")
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	req := "run the command echo hello world > " + greet
	r, rep := d.runner(s, req, false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	b, err := os.ReadFile(greet)
	if err != nil || !strings.Contains(string(b), "hello world") {
		t.Fatalf("greeting.txt = %q, %v; want hello world", string(b), err)
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "echo hello world > "+greet) {
		t.Fatalf("the command was not typed in the terminal: %q", d.typed)
	}
	if !strings.Contains(rep.detail, "ran echo hello world") {
		t.Fatalf("detail = %q", rep.detail)
	}
}

func TestTerminalRunExplicitCommandFailsWhenRedirectionFails(t *testing.T) {
	home := t.TempDir()
	// The redirection target is a directory: the command cannot write it, so
	// it fails and is reported broken — never as done with the file "there".
	greet := filepath.Join(home, "greeting.txt")
	if err := os.MkdirAll(greet, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	req := "run the command echo hi > " + greet
	r, rep := d.runner(s, req, false)
	_ = r.Run(context.Background())
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusBroken {
		t.Fatalf("outcome = %+v (%s), want broken", r.Episode(), rep.detail)
	}
}

func TestTerminalRenameFile(t *testing.T) {
	home := t.TempDir()
	oldname := filepath.Join(home, "oldname.txt")
	newname := filepath.Join(home, "newname.txt")
	if err := os.WriteFile(oldname, []byte("data\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "rename the file "+oldname+" to "+newname, false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if _, err := os.Stat(newname); err != nil {
		t.Fatalf("newname.txt was not made: %v", err)
	}
	if _, err := os.Stat(oldname); err == nil {
		t.Fatal("oldname.txt is still there")
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "mv -- ") {
		t.Fatalf("mv was not typed in the terminal: %q", d.typed)
	}
}

func TestTerminalDeleteFile(t *testing.T) {
	home := t.TempDir()
	junk := filepath.Join(home, "junk.txt")
	if err := os.WriteFile(junk, []byte("junk\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "delete the file "+junk, false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if _, err := os.Stat(junk); err == nil {
		t.Fatal("junk.txt is still there")
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "rm -f -- ") {
		t.Fatalf("rm was not typed in the terminal: %q", d.typed)
	}
	// Deleting a file that is not there is refused before typing anything.
	d.typed = nil
	r2, rep2 := d.runner(s, "delete the file "+junk, false)
	_ = r2.Run(context.Background())
	if ep := r2.Episode(); ep == nil || ep.Outcome != executionengine.StatusBroken {
		t.Fatalf("outcome = %+v, want broken", r2.Episode())
	}
	if len(d.typed) != 0 {
		t.Fatalf("nothing should have been typed: %q", d.typed)
	}
	if !strings.Contains(rep2.detail, "not there") {
		t.Fatalf("detail = %q", rep2.detail)
	}
}

func TestTerminalDeleteFolderTree(t *testing.T) {
	home := t.TempDir()
	drafts := filepath.Join(home, "drafts")
	if err := os.MkdirAll(drafts, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(drafts, "x.txt"), []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "delete the folder "+drafts+" and everything in it", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if _, err := os.Stat(drafts); err == nil {
		t.Fatal("drafts is still there")
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "rm -rf -- ") {
		t.Fatalf("rm -rf was not typed in the terminal: %q", d.typed)
	}
}

func TestTerminalCopyFileCreatesDestination(t *testing.T) {
	home := t.TempDir()
	keep := filepath.Join(home, "keep.txt")
	if err := os.WriteFile(keep, []byte("keep\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	backup := filepath.Join(home, "backup")
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "copy "+keep+" to "+backup+"/", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	b, err := os.ReadFile(filepath.Join(backup, "keep.txt"))
	if err != nil || !strings.Contains(string(b), "keep") {
		t.Fatalf("backup/keep.txt = %q, %v", string(b), err)
	}
	typed := strings.Join(d.typed, "|")
	if !strings.Contains(typed, "mkdir -p -- ") || !strings.Contains(typed, "cp -r -- ") {
		t.Fatalf("the copy was not typed in the terminal: %q", d.typed)
	}
}

func TestTerminalMoveFile(t *testing.T) {
	home := t.TempDir()
	src := filepath.Join(home, "a.txt")
	docs := filepath.Join(home, "docs")
	if err := os.MkdirAll(docs, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(src, []byte("data\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "move "+src+" to "+docs+"/", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if _, err := os.Stat(filepath.Join(docs, "a.txt")); err != nil {
		t.Fatalf("docs/a.txt was not made: %v", err)
	}
	if _, err := os.Stat(src); err == nil {
		t.Fatal("a.txt is still in the home folder")
	}
}

func TestTerminalCountTxtFiles(t *testing.T) {
	home := t.TempDir()
	samples := filepath.Join(home, "samples")
	if err := os.MkdirAll(samples, 0o755); err != nil {
		t.Fatal(err)
	}
	for _, n := range []string{"a.txt", "b.txt", "c.md"} {
		_ = os.WriteFile(filepath.Join(samples, n), []byte("x"), 0o644)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "count the .txt files in "+samples, true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if !strings.Contains(rep.detail, "2 .txt files") {
		t.Fatalf("detail = %q, want the count 2 read and reported", rep.detail)
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "-name '*.txt' | wc -l") {
		t.Fatalf("the count command was not typed in the terminal: %q", d.typed)
	}
}

func TestTerminalCountLines(t *testing.T) {
	home := t.TempDir()
	f := filepath.Join(home, "countme.txt")
	if err := os.WriteFile(f, []byte("one\ntwo\nthree\nfour\nfive\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "count the lines in "+f, true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if !strings.Contains(rep.detail, "5 lines") {
		t.Fatalf("detail = %q, want 5 lines", rep.detail)
	}
}

func TestTerminalFindTxtFiles(t *testing.T) {
	home := t.TempDir()
	docs := filepath.Join(home, "docs")
	if err := os.MkdirAll(docs, 0o755); err != nil {
		t.Fatal(err)
	}
	for _, n := range []string{"plan.txt", "budget.txt", "photo.png"} {
		_ = os.WriteFile(filepath.Join(docs, n), []byte("x"), 0o644)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "find all .txt files in "+docs, false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	for _, want := range []string{"plan.txt", "budget.txt"} {
		if !strings.Contains(rep.detail, want) {
			t.Errorf("detail %q lacks %s", rep.detail, want)
		}
	}
	if strings.Contains(rep.detail, "photo.png") {
		t.Errorf("detail %q should not list photo.png", rep.detail)
	}
}

func TestTerminalGrepFile(t *testing.T) {
	home := t.TempDir()
	fruits := filepath.Join(home, "fruits.txt")
	if err := os.WriteFile(fruits, []byte("apple\nbanana\ncherry\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "search for banana in "+fruits, false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if !strings.Contains(rep.detail, "banana") {
		t.Fatalf("detail = %q, want the match reported", rep.detail)
	}
	typed := strings.Join(d.typed, "|")
	if !strings.Contains(typed, "grep -n -- 'banana'") || !strings.Contains(typed, fruits) {
		t.Fatalf("grep was not typed in the terminal: %q", d.typed)
	}
}

func TestTerminalReadFileShowsContents(t *testing.T) {
	home := t.TempDir()
	greet := filepath.Join(home, "greeting.txt")
	if err := os.WriteFile(greet, []byte("hello world\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "show me the contents of "+greet, false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if !strings.Contains(rep.detail, "hello world") {
		t.Fatalf("detail = %q, want the file's text read off the terminal", rep.detail)
	}
	typed := strings.Join(d.typed, "|")
	if !strings.Contains(typed, "cat -- "+shellQuote(greet)) {
		t.Fatalf("cat was not typed in the terminal: %q", d.typed)
	}
}

func TestTerminalWriteTextIntoFile(t *testing.T) {
	home := t.TempDir()
	hello := filepath.Join(home, "hello.txt")
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "write the text hello world into "+hello, true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	b, err := os.ReadFile(hello)
	if err != nil || !strings.Contains(string(b), "hello world") {
		t.Fatalf("hello.txt = %q, %v", string(b), err)
	}
}

func TestTerminalCompressFolder(t *testing.T) {
	home := t.TempDir()
	samples := filepath.Join(home, "samples")
	if err := os.MkdirAll(samples, 0o755); err != nil {
		t.Fatal(err)
	}
	_ = os.WriteFile(filepath.Join(samples, "f.txt"), []byte("x"), 0o644)
	tgz := filepath.Join(home, "samples.tar.gz")
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "compress the folder "+samples+" into "+tgz, false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if _, err := os.Stat(tgz); err != nil {
		t.Fatalf("samples.tar.gz was not made: %v", err)
	}
}

func TestTerminalPwdAndDiskFree(t *testing.T) {
	home := t.TempDir()
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "show the current directory", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if !strings.Contains(rep.detail, home) {
		t.Fatalf("detail = %q, want the terminal's folder %s", rep.detail, home)
	}
}

// ---- mkdir in the terminal: the name and the place ---------------------------

func TestTerminalCreateFolderNameAndHome(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	// The terminal runs in /app (a folder the user is not in): the folder is
	// asked for "in your home folder", so it must land in the home folder.
	appDir := filepath.Join(t.TempDir(), "app")
	if err := os.MkdirAll(appDir, 0o755); err != nil {
		t.Fatal(err)
	}
	d.openTerminal(appDir)
	r, rep := d.runner(s, "create a folder called work in your home folder", true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if st, err := os.Stat(filepath.Join(home, "work")); err != nil || !st.IsDir() {
		t.Fatalf("the folder work was not made in the home folder %s: %v", home, err)
	}
	if _, err := os.Stat(filepath.Join(appDir, "work")); err == nil {
		t.Fatal("the folder work was made in the terminal's folder instead of the home folder")
	}
	typed := strings.Join(d.typed, "|")
	if strings.Contains(typed, "work in your home folder") {
		t.Fatalf("the whole phrase was used as the folder name: %q", typed)
	}
	if !strings.Contains(typed, "mkdir -p -- "+shellQuote(filepath.Join(home, "work"))) {
		t.Fatalf("mkdir did not name the real target: %q", typed)
	}
}

func TestTerminalCreateFolderNameAndPath(t *testing.T) {
	home := t.TempDir()
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "create a folder called work in "+filepath.Join(home, "sub"), true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if st, err := os.Stat(filepath.Join(home, "sub", "work")); err != nil || !st.IsDir() {
		t.Fatalf("the folder work was not made in %s: %v", filepath.Join(home, "sub"), err)
	}
}

func TestTerminalCreateFolderByPath(t *testing.T) {
	home := t.TempDir()
	nest := filepath.Join(home, "nest", "a", "b", "c")
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "create the folder "+nest, false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if st, err := os.Stat(nest); err != nil || !st.IsDir() {
		t.Fatalf("the nested folder was not made: %v", err)
	}
}

func TestTerminalCreateFolderInShellCwdAsksTheShell(t *testing.T) {
	home := t.TempDir()
	work := filepath.Join(home, "projects")
	if err := os.MkdirAll(work, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(work) // the shell is in projects, not in home
	r, rep := d.runner(s, "create a folder called notes in the terminal", true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if st, err := os.Stat(filepath.Join(work, "notes")); err != nil || !st.IsDir() {
		t.Fatalf("notes was not made in the terminal's folder %s: %v", work, err)
	}
}

func TestSplitCreateNameFolder(t *testing.T) {
	cases := []struct{ in, name, dir string }{
		{"work in your home folder", "work", "~"},
		{"work in my home directory", "work", "~"},
		{"drafts in the Downloads folder", "drafts", "~/Downloads"},
		{"report in /etc", "report", "/etc"},
		{"wassup", "wassup", ""},
		{"notes in ~/projects", "notes", "~/projects"},
	}
	for _, c := range cases {
		name, dir := splitCreateNameFolder(c.in)
		if name != c.name || dir != c.dir {
			t.Errorf("splitCreateNameFolder(%q) = (%q, %q), want (%q, %q)", c.in, name, dir, c.name, c.dir)
		}
	}
}

// ---- "list the files there" and "list all directories" ------------------------

func TestRequestNamesDirectories(t *testing.T) {
	s := newTestSpace(t)
	cases := []struct {
		req  string
		want bool
	}{
		{"list all directories", true},
		{"show the folders in it", true},
		{"list directories in downloads", true},
		{"list the files in the Downloads folder", false},
		{"list the files there", false},
		{"list files", false},
	}
	for _, c := range cases {
		r := &Runner{deps: RunnerDeps{Space: s, Request: c.req}}
		if got := r.requestNamesDirectories(); got != c.want {
			t.Errorf("requestNamesDirectories(%q) = %v, want %v", c.req, got, c.want)
		}
	}
}

func TestTerminalListUsesTheShellsFolderNotStaleMemory(t *testing.T) {
	home := t.TempDir()
	work := filepath.Join(home, "samples")
	other := filepath.Join(home, "downloads")
	for _, dir := range []string{work, other} {
		if err := os.MkdirAll(dir, 0o755); err != nil {
			t.Fatal(err)
		}
	}
	_ = os.WriteFile(filepath.Join(work, "note.txt"), []byte("x"), 0o644)
	_ = os.WriteFile(filepath.Join(other, "alpha.txt"), []byte("x"), 0o644)
	s := newTestSpace(t)
	// What an earlier task left in memory: another folder.
	s.Memory().SetFact("terminal.cwd", "folder", other, 0.95, "action", time.Minute)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(work) // the shell is really in samples
	r, rep := d.runner(s, "list the files there", true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if !strings.Contains(rep.detail, "note.txt") {
		t.Fatalf("detail = %q, want the shell's folder (note.txt), not the stale one", rep.detail)
	}
	if strings.Contains(rep.detail, "alpha.txt") {
		t.Fatalf("detail = %q listed the stale memory folder instead of the shell's", rep.detail)
	}
}

// ---- Reading the terminal's prompt when lines sit close together -----------

// TestTerminalTextLinesAClosePullOfLines: a terminal's lines can be close
// enough to merge into one band (reading it gives a jumble), and its
// scrollbar runs down the right edge (making every row look inked). The lines
// are still cut apart and the prompt is still recognized.
func TestTerminalTextLinesAClosePullOfLines(t *testing.T) {
	d := newTextDrawer(t)
	w, h := 900, 400
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	fill(img, Rect{0, 0, w, h}, color.RGBA{24, 24, 24, 255})
	// the scrollbar down the right edge
	fill(img, Rect{w - 12, 0, w, h}, color.RGBA{110, 110, 110, 255})
	ink := color.RGBA{232, 232, 232, 255}
	d.draw(img, 8, 40, "root@host:/app# cd '/root/samples' && pwd", ink)
	d.draw(img, 8, 57, "/root/samples", ink)            // 17 px below the line above
	d.draw(img, 8, 74, "root@host:/root/samples#", ink) // and 17 px again: lines touch
	s := newTestSpace(t)
	obs := s.NewObservation(img, `{"windows":[]}`, image.Point{0, 0}, false, 0)
	r := Rect{0, 0, w, h}
	px := &Pixels{obs: obs, prober: "desktop.output"}
	bg := lineBackground(px, r)
	bands := terminalTextLines(px, r, bg)
	if len(bands) != 3 {
		t.Fatalf("terminalTextLines = %d bands, want 3 (one per line): %v", len(bands), bands)
	}
	term := &x11Window{Width: w, Height: h}
	lines := terminalLastLines(obs, term, 3)
	if len(lines) == 0 || !strings.Contains(strings.ToLower(lines[len(lines)-1]), "samples") {
		t.Fatalf("last line = %q (all %q), want the prompt naming the folder", lastOf(lines), lines)
	}
	if at, ok := terminalAtShellPrompt(obs, term); !at || !ok {
		t.Fatalf("terminalAtShellPrompt = (%v, %v), want the prompt recognized (lines %q)", at, ok, lines)
	}
}

func lastOf(s []string) string {
	if len(s) == 0 {
		return ""
	}
	return s[len(s)-1]
}
