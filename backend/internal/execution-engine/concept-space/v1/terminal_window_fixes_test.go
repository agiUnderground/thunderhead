package conceptspace

import (
	"context"
	"image"
	"os"
	"path/filepath"
	"strings"
	"testing"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Terminal listing: ls -lah, a table, the terminal already open ----------

// "list files in terminal" lists in the terminal that is already open (never
// a second one), with `ls -lah` — the long format a person reads — and the
// listing reported is what the terminal printed.
func TestTerminalListPlainUsesLsLahInTheOpenTerminal(t *testing.T) {
	home := shortTempDir(t)
	work := filepath.Join(home, "samples")
	if err := os.MkdirAll(work, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(work, "notes.txt"), []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(work)
	r, rep := d.runner(s, "list files in terminal", true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	typed := strings.Join(d.typed, " | ")
	if !strings.Contains(typed, "ls -lah") {
		t.Fatalf("a plain listing should be ls -lah: typed %q", typed)
	}
	if !strings.Contains(rep.detail, "ls -lah") || !strings.Contains(rep.detail, "notes.txt") {
		t.Fatalf("detail = %q, want the command and the listing", rep.detail)
	}
}

// "in terminal, list files but arrange them in table": the listing is aligned
// into a table (column(1) when the computer has it, awk otherwise) and the
// table's columns are read back to the file names.
func TestTerminalListArrangesTable(t *testing.T) {
	home := shortTempDir(t)
	work := filepath.Join(home, "samples")
	if err := os.MkdirAll(work, 0o755); err != nil {
		t.Fatal(err)
	}
	for _, n := range []string{"alpha.txt", "beta.txt"} {
		if err := os.WriteFile(filepath.Join(work, n), []byte("x"), 0o644); err != nil {
			t.Fatal(err)
		}
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(work)
	r, rep := d.runner(s, "in terminal, list files but arrange them in table", true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	typed := strings.Join(d.typed, " | ")
	if !strings.Contains(typed, "ls -lah") || !(strings.Contains(typed, "column -t") || strings.Contains(typed, "awk")) {
		t.Fatalf("a table listing must align the columns: typed %q", typed)
	}
	if !strings.Contains(rep.detail, "arranged in a table") {
		t.Fatalf("detail = %q, want it to say the listing is arranged in a table", rep.detail)
	}
	if !strings.Contains(rep.detail, "alpha.txt") || !strings.Contains(rep.detail, "beta.txt") {
		t.Fatalf("detail = %q, want the file names read from the table", rep.detail)
	}
}

// readListFile reads the long format of ls -lah: the name is the last column,
// not the permission/size/date fields before it.
func TestReadListFileParsesLsLah(t *testing.T) {
	p := filepath.Join(shortTempDir(t), "list.txt")
	out := "total 12K\n" +
		"drwxr-xr-x 2 root root 4.0K Dec 31 10:00 bin\n" +
		"-rw-r--r-- 1 root root 2.3K Dec 31 10:00 my notes.txt\n" +
		"lrwxrwxrwx 1 root root   12 Dec 31 10:00 link -> target\n"
	if err := os.WriteFile(p, []byte(out), 0o644); err != nil {
		t.Fatal(err)
	}
	got := readListFile(p)
	want := []string{"bin", "my notes.txt", "link"}
	if strings.Join(got, "|") != strings.Join(want, "|") {
		t.Fatalf("readListFile = %q, want %q", got, want)
	}
}

// ---- "type uname -a": only the command is typed, the verification is invisible

func TestTypeUnameTypesOnlyTheCommandAndReportsItsOutput(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "type uname -a", true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	typed := strings.Join(d.typed, "|")
	if !strings.Contains(typed, "uname -a") {
		t.Fatalf("the command was not typed: %q", typed)
	}
	for _, bad := range []string{"echo $?", "cat ", "o=/tmp", "} > ", "| tee", ";"} {
		if strings.Contains(typed, bad) {
			t.Fatalf("the typed line carries a visible wrapper (%q): %q", bad, typed)
		}
	}
	if !strings.Contains(rep.detail, "ran uname -a") || !strings.Contains(rep.detail, "Linux") {
		t.Fatalf("detail = %q, want the command and its output", rep.detail)
	}
}

// ---- "check kernel version": a fact question, read with uname -r in the
// terminal that is open ------------------------------------------------

func TestCheckKernelVersionIsAFactQuestion(t *testing.T) {
	q := parseQuestion("check kernel version", "", "")
	if q == nil || q.Kind != "fact" || q.About != "os.kernel-version" {
		t.Fatalf("parseQuestion(check kernel version) = %+v, want a fact question about os.kernel-version", q)
	}
	if q := parseQuestion("check the hostname", "", ""); q == nil || q.Kind != "fact" || q.About != "os.hostname" {
		t.Fatalf("parseQuestion(check the hostname) = %+v, want os.hostname", q)
	}
}

func TestCheckKernelVersionReadsUnameInTheTerminal(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "check kernel version", true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	if !strings.Contains(rep.detail, "7.0.0-56-generic") {
		t.Fatalf("detail = %q, want the kernel version", rep.detail)
	}
	if typed := strings.Join(d.typed, "|"); !strings.Contains(typed, "uname -r") {
		t.Fatalf("the version should be read with uname -r in the open terminal: typed %q", typed)
	}
}

// ---- "close bigger terminal window": the window picked is the bigger one ---

func TestCloseBiggerTerminalWindowResolvesToSize(t *testing.T) {
	g := SeedGraph()
	res := ResolveLocal(g, "close bigger terminal window")
	if res == nil || res.ActionID != "act.close" {
		t.Fatalf("resolve = %+v, want act.close (not a resize)", res)
	}
	if res.Params["size"] != "bigger" {
		t.Fatalf("params = %v, want size=bigger", res.Params)
	}
}

func TestCloseBiggerTerminalWindowClosesTheMaximizedOne(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	big := d.add(&wdWin{id: 91, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{0, 27, 1920, 1053}, maximized: true})
	d.add(&wdWin{id: 92, title: "Terminal - root@host: ~", class: "Xfce4-terminal", instance: "xfce4-terminal",
		rect: Rect{40, 60, 840, 560}, active: true})
	rep, _, _ := runWD(t, d, "close bigger terminal window")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	if d.byID(91) != nil {
		t.Fatalf("the bigger (maximized) window was not closed: %q", rep.detail)
	}
	if d.byID(92) == nil {
		t.Fatalf("the small window was closed instead of the bigger one: %q", rep.detail)
	}
	_ = big
}

// ---- "move the calculator to workspace 2": the window moves with the switch

func TestMoveCalculatorWindowToWorkspace(t *testing.T) {
	d := newWD()
	d.docks = []Rect{{0, 1032, 1920, 1080}}
	calc := d.add(&wdWin{id: 95, title: "galculator", class: "Galculator", instance: "galculator",
		rect: Rect{200, 100, 600, 500}, active: true})
	rep, act, _ := runWD(t, d, "move the calculator window to workspace 2")
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %s (%q)", rep.status, rep.detail)
	}
	if calc.desktop != 1 {
		t.Fatalf("the calculator window's desktop = %d, want 1 (workspace 2)", calc.desktop)
	}
	if d.curDesktop != 1 {
		t.Fatalf("the current desktop = %d, want 1 (workspace 2)", d.curDesktop)
	}
	if !strings.Contains(rep.detail, "moved the window") {
		t.Fatalf("detail = %q, want it to say the window was moved", rep.detail)
	}
	moved := false
	for _, c := range act.commands {
		if strings.Contains(c, "-t 1") {
			moved = true
		}
	}
	if !moved {
		t.Fatalf("no wmctrl -t command ran: %v", act.commands)
	}
}

// ---- Frame reuse: the same capture costs nothing to recognize, and the
// verification skips a screen that did not change ------------------------------

func TestSameCaptureReusesPixels(t *testing.T) {
	s := newTestSpace(t)
	img := newSynthScreen(320, 200).img
	o1 := s.NewObservation(img, "", image.Point{}, false, 0)
	o2 := s.NewObservation(img, "", image.Point{}, false, 0)
	if !o2.SamePixels {
		t.Fatalf("the same capture was not marked as unchanged")
	}
	if !o2.HasSamePixels(o1) {
		t.Fatalf("HasSamePixels = false for the same capture")
	}
	if &o1.Pix[0] != &o2.Pix[0] {
		t.Fatalf("the pixel buffer was converted again for the same capture")
	}
	img2 := newSynthScreen(320, 200).withWindow(Rect{20, 20, 120, 120}).img
	o3 := s.NewObservation(img2, "", image.Point{}, false, 0)
	if o3.SamePixels {
		t.Fatalf("a different capture was marked as unchanged")
	}
	if o3.HasSamePixels(o1) {
		t.Fatalf("HasSamePixels = true for a different capture")
	}
}
