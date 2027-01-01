package conceptspace

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// The readings of kernel.org's releases table as the page text prober read
// them off the live page (bold 13 px, subpixel antialiased): only some rows
// come back whole, the rest carry garbled digits — and none of them may stand
// for another version.
func TestR5aKernelVersionRowScores(t *testing.T) {
	rows := []struct {
		line  string
		score int // against 6.1.197
	}{
		{"longterm 6.1.197 2026-12-30 tarball pgp patch browse changelog", 300},
		{"longterm 6.18.71 2026-12-23 tarball pgp patch browse", 0},
		{"longterm 6.6.167 2026-12-30 tarball pgp patch browse", 0},
		{"longterm 6.12.124 2026-12-30 tarball pgp patch browse", 0},
		{"longterm 5.15.227 2026-12-01 tarball pgp patch browse", 0},
		// as read off the live page: the version column garbled
		{"[Cmgtemn-. (k18.71 2()2@]2-23 [tarba[t] [pgp] [patch]", 0},
		{"[Cmgtemn-. 6.(k167 2()2@]2-3() [tarba[t] [pgp] [patch]", 0},
		{"[Cmgtemn-. (k1;!.124 2()2@]2-3() [tarba[t] [pgp]", 0},
		{"[Cmgtemn-. (k1.m 2()2@]2-3() [tarba[t] [pgp] [patch]", 0},
		{"[Cmgtemn-. 5.15.227 [EC)L] 2()2@]2-m [tarba[t] [M]p]", 0},
		{"stabIe-. 7.%g 2()2@]2-23 [tarba[t] [pgp] [patch]", 0},
	}
	for _, r := range rows {
		if got := rowVersionScore(r.line, "6.1.197"); got != r.score {
			t.Errorf("rowVersionScore(%q, 6.1.197) = %d, want %d", r.line, got, r.score)
		}
	}
	// The leading group garbled while the rest of the version reads whole:
	// "(k18.71" is 6.18.71 (200), never 6.1.197.
	if got := rowVersionScore("[Cmgtemn-. (k18.71 2()2@]2-23 tarball", "6.18.71"); got != 200 {
		t.Errorf("(k18.71 vs 6.18.71 = %d, want 200", got)
	}
	if got := rowVersionScore("[Cmgtemn-. (k18.71 2()2@]2-23 tarball", "6.1.197"); got != 0 {
		t.Errorf("(k18.71 vs 6.1.197 = %d, want 0", got)
	}
	// A whole version read with one garbled group is not another version.
	if got := rowVersionScore("longterm 6.1.197 2026-12-30 tarball", "6.18.71"); got != 0 {
		t.Errorf("6.1.197 vs 6.18.71 = %d, want 0", got)
	}
	if !rowHasOtherVersion("[Cmgtemn-. 6.(k167 2()2@]2-3() [tarba[t]", "6.1.197") {
		t.Error("a row whose version reads (k167 is another version's row")
	}
	if rowHasOtherVersion("longterm 6.1.197 2026-12-30 tarball", "6.1.197") {
		t.Error("the 6.1.197 row is not another version's row")
	}
}

// The request's version is its run of digit words: "download version 6.1.197"
// → "6.1.197"; a name without a dotted version ("download the link hello
// 2 12") still counts as a version for a file name.
func TestR5aRequestedVersion(t *testing.T) {
	for _, c := range []struct {
		sel  string
		want string
	}{
		{"version 6 1 197", "6.1.197"},
		{"download version 6 1 197", "6.1.197"},
		{"hello 2 12 tar gz", "2.12"},
		{"click downloads", ""},
		{"checksum sha512", ""},
	} {
		if got := requestedVersion(strings.Fields(c.sel)); got != c.want {
			t.Errorf("requestedVersion(%q) = %q, want %q", c.sel, got, c.want)
		}
	}
}

// On kernel.org's releases table "download version 6.1.197" picks the
// tarball of the row whose version column reads 6.1.197 — never the tarball
// of another version row, whichever row is visually better or comes first.
func TestR5aKernelVersionRowPick(t *testing.T) {
	s := newTestSpace(t)
	r := &Runner{s: s}
	r.ep = &Episode{StartedAt: time.Now(), Target: &Resolution{ConceptID: "web.page.link", ActOn: "web.page.link", ActionID: "act.download",
		Params: map[string]any{"select": "version 6 1 197"}}}
	link := func(line, word string, file bool) *Instance {
		return &Instance{ConceptID: "web.page.link", Identified: true,
			Anchor: &Evidence{Details: map[string]any{"text": word, "word": word, "line": line, "file": file}}}
	}
	exact := link("[Cmgtemn-. 6.1.197 2()2@]2-3() [tarba[t] [pgp] [patch]", "tarba[t", true)
	other := link("[Cmgtemn-. (k18.71 2()2@]2-23 [tarba[t] [pgp] [patch]", "tarba[t", true)
	other2 := link("[Cmgtemn-. 6.(k167 2()2@]2-3() [tarba[t] [pgp] [patch]", "tarba[t", true)
	if n := r.instanceTextMatch(exact); n == 0 {
		t.Fatal("the 6.1.197 row's tarball does not match the named version")
	}
	if n := r.instanceTextMatch(other); n != 0 {
		t.Errorf("the 6.18.71 row's tarball matched the named 6.1.197 (score %d)", n)
	}
	if n := r.instanceTextMatch(other2); n != 0 {
		t.Errorf("the 6.6.167 row's tarball matched the named 6.1.197 (score %d)", n)
	}
	if !r.phraseMatch(exact) {
		t.Error("the 6.1.197 row is not a phrase match for the named version")
	}
	if r.phraseMatch(other) || r.phraseMatch(other2) {
		t.Error("another version's row was taken for the named version")
	}
	// The tarball (a link that names a file) beats the other links on the row.
	pgp := link("[Cmgtemn-. 6.1.197 2()2@]2-3() [tarba[t] [pgp] [patch]", "pgp", false)
	if r.instanceTextMatch(exact) <= r.instanceTextMatch(pgp) {
		t.Error("the tarball link on the 6.1.197 row does not beat its pgp link")
	}
	// A row with no version reading at all (the 197 blob merged into "m")
	// is not taken for the named version either.
	merged := link("[Cmgtemn-. (k1.m 2()2@]2-3() [tarba[t] [pgp]", "tarba[t", true)
	if n := r.instanceTextMatch(merged); n != 0 {
		t.Errorf("a row whose version reads (k1.m matched 6.1.197 (score %d)", n)
	}
}

// A downloaded kernel tarball whose row offers no signature file is reported
// honestly instead of failing the whole task with "no signature was found".
func TestR5aNoSignatureIsReportedNotFailed(t *testing.T) {
	s := newTestSpace(t)
	r := &Runner{s: s}
	r.ep = &Episode{StartedAt: time.Now()}
	dir := t.TempDir()
	path := filepath.Join(dir, "linux-6.1.197.tar.xz")
	if err := os.WriteFile(path, []byte("xz"), 0o644); err != nil {
		t.Fatal(err)
	}
	if !r.needsVerification(path) {
		t.Fatal("a kernel tarball is not judged important enough to be verified")
	}
	r.deps.Request = "download version 6.1.197"
	r.deps.Context = "kernel.org"
	if err := r.verifyDownloadedFile(context.Background(), path); err != nil {
		t.Fatalf("a tarball with no signature next to the link failed the task: %v", err)
	}
	if r.verifyNote == "" || !strings.Contains(r.verifyNote, "linux-6.1.197.tar.xz") || !strings.Contains(r.verifyNote, "not verified") {
		t.Errorf("verifyNote = %q, want an honest 'downloaded … not verified' note", r.verifyNote)
	}
	if r.wasVerified(path) {
		t.Error("the file was marked verified without a signature")
	}
}
