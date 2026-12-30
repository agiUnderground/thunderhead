package conceptspace

import (
	"context"
	"image"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// A site name read off the address bar ("kernel.org" read as "kerneI.org",
// "kernel.or") is the same site as the one the request names.
func TestSameSiteName(t *testing.T) {
	for _, c := range []struct {
		a, b string
		want bool
	}{
		{"kernel.org", "kernel", true},
		{"kerneI.org", "kernel", true},
		{"kernel.or", "kernel", true},
		{"github.com", "kernel", false},
		{"example", "", false},
	} {
		if got := sameSite(c.a, c.b); got != c.want {
			t.Errorf("sameSite(%q, %q) = %v, want %v", c.a, c.b, got, c.want)
		}
	}
}

// The version of a downloaded file picks its row on the page even when a
// digit is misread: "7.3.11" read as "7.3.)1" still starts with 731.
func TestVersionInLine(t *testing.T) {
	line := "stable 7.3.)1 2()26--12-23 [tarba[(l pgp patch [inc. patchl [vievV diff browse [changelog]"
	if !versionInLine(line, "7.3.11") {
		t.Fatal("the stable row must match 7.3.11")
	}
	if versionInLine("rnainl.ine-. 7.4 2()2%12-2() [tarball] [pgp] patch", "7.3.11") {
		t.Fatal("the mainline row must not match 7.3.11")
	}
	if got := versionIn("linux-7.3.11.tar.xz"); got != "7.3.11" {
		t.Fatalf("versionIn = %q", got)
	}
}

// The signature is looked for next to the archive: a ".tar.sign" signs the
// uncompressed tar of "linux-7.3.11.tar.xz".
func TestFindSignatureFor(t *testing.T) {
	dir := t.TempDir()
	archive := filepath.Join(dir, "linux-7.3.11.tar.xz")
	if err := os.WriteFile(archive, []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	if sig := findSignatureFor(archive); sig != "" {
		t.Fatalf("no signature was written yet, found %q", sig)
	}
	sigPath := filepath.Join(dir, "linux-7.3.11.tar.sign")
	if err := os.WriteFile(sigPath, []byte("sig"), 0o644); err != nil {
		t.Fatal(err)
	}
	if sig := findSignatureFor(archive); sig != sigPath {
		t.Fatalf("findSignatureFor = %q, want %q", sig, sigPath)
	}
	if cmd := unpackCommand("linux-7.3.11.tar.xz"); cmd != "tar -xf 'linux-7.3.11.tar.xz'" {
		t.Fatalf("unpackCommand = %q", cmd)
	}
	if cmd := unpackCommand("notes.txt"); cmd != "" {
		t.Fatalf("a text file is not an archive: %q", cmd)
	}
}

// The window buttons are named on the glyphs of the header: the maximize
// slot is centred on the maximize glyph, not on the close one (a click on it
// maximised nothing and closed the window instead).
func TestWindowButtonSlotsOnTheGlyphs(t *testing.T) {
	s := newTestSpace(t)
	win := Rect{400, 200, 1200, 800}
	img := newSynthScreen(1920, 1080).withWindow(win).img
	obs := s.NewObservation(img, "", image.Point{}, false, 0)
	ctx := context.Background()
	// The synthesised header has three buttons: minimize, maximize, close
	// (rightmost), each 28 wide at X1-96, X1-64, X1-32, with its glyph at
	// bx+9..bx+19, Y0+9..Y0+19.
	for _, c := range []struct {
		concept string
		cx, cy  int
	}{
		{"desktop.window-button.maximize", win.X1 - 50, win.Y0 + 14},
		{"desktop.window-button.close", win.X1 - 18, win.Y0 + 14},
		{"desktop.window-button.minimize", win.X1 - 82, win.Y0 + 14},
	} {
		var best *Instance
		for _, inst := range s.NewEvaluator(obs).Evaluate(ctx, c.concept, 8) {
			if inst.Identified && (best == nil || inst.Posterior > best.Posterior) {
				best = inst
			}
		}
		if best == nil {
			t.Fatalf("%s not identified", c.concept)
		}
		cx, cy := best.Rect.Center()
		if abs64(cx-c.cx) > 4 || abs64(cy-c.cy) > 4 {
			t.Fatalf("%s at (%d,%d), want the glyph centre (%d,%d)", c.concept, cx, cy, c.cx, c.cy)
		}
	}
}

// The page's links and rows: a link read from the page carries its row's
// text; a word that names a file is a download link.
func TestWordNamesFile(t *testing.T) {
	g := SeedGraph()
	for _, w := range []string{"tarball", "tarba[(l", "tar.xz", "zip"} {
		if !wordNamesFile(g, w) {
			t.Errorf("%q should name a file", w)
		}
	}
	for _, w := range []string{"pgp", "patch", "browse"} {
		if wordNamesFile(g, w) {
			t.Errorf("%q should not name a file", w)
		}
	}
	if !strings.Contains(archiveAliasesForTest(g), "tarball") {
		t.Error("file.archive has no tarball alias")
	}
}

func archiveAliasesForTest(g *Graph) string {
	c, ok := g.Get("file.archive")
	if !ok {
		return ""
	}
	return strings.Join(c.Aliases, ",")
}
