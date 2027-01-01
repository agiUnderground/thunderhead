package conceptspace

import (
	"context"
	"encoding/json"
	"fmt"
	"image"
	"image/color"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"golang.org/x/image/font"
	"golang.org/x/image/font/opentype"
	"golang.org/x/image/math/fixed"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- A fake desktop with a terminal and a file manager ---------------------
//
// The fake shell runs the commands the engine types (cd, pwd, ls, mkdir,
// python3) and draws the terminal's lines on the synthetic screen with a real
// font: the pixel reader is exercised end to end, with no display.

type textDrawer struct {
	face font.Face
	mu   sync.Mutex // the sentinel goroutine draws on the same screen: the font face is not safe for concurrent use
}

func newTextDrawer(t *testing.T) *textDrawer {
	t.Helper()
	path := ""
	for _, p := range []string{
		"/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
		"/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
	} {
		if _, err := os.Stat(p); err == nil {
			path = p
			break
		}
	}
	if path == "" {
		t.Skip("no monospace font installed to draw the fake terminal")
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Skipf("font: %v", err)
	}
	f, err := opentype.Parse(raw)
	if err != nil {
		t.Fatalf("parse font: %v", err)
	}
	face, err := opentype.NewFace(f, &opentype.FaceOptions{Size: 14, DPI: 72, Hinting: font.HintingNone})
	if err != nil {
		t.Fatalf("font face: %v", err)
	}
	t.Cleanup(func() { face.Close() })
	return &textDrawer{face: face}
}

func (d *textDrawer) draw(img *image.RGBA, x, y int, text string, c color.RGBA) {
	d.mu.Lock()
	defer d.mu.Unlock()
	dr := &font.Drawer{Dst: img, Face: d.face, Src: image.NewUniform(c), Dot: fixed.P(x, y)}
	dr.DrawString(text)
}

type fakeTermWindow struct {
	rect   Rect
	cwd    string
	lines  []string
	repl   bool
	tui    string   // a terminal-hosted program running in it: "vim", "nvim", "nano"
	typed  []string // command lines run in this terminal
	dialog bool     // a failed-child error dialog ("Failed to execute child") sits on it
	dead   bool     // the child program failed to start: no shell behind the window
}

type fakeFMWindow struct {
	rect       Rect
	folder     string // the folder it shows
	location   bool   // Ctrl+L location entry is open
	createOpen bool   // Ctrl+Shift+N name field is open
	entry      string // what was typed into the open field
	// selected is the entry a click in the file area picked.
	selected string
	// renameOpen is the Rename dialog (F2): it holds the new name being
	// typed (renameEntry) for the selected entry (renameFrom).
	renameOpen  bool
	renameFrom  string
	renameEntry string
	// deletePending is the confirmation dialog a Delete key opened.
	deletePending bool
	deleteName    string
	// frozen: Ctrl+L + Enter does nothing (the navigation fails).
	frozen bool
}

type fakeFSDesktop struct {
	t        *testing.T
	draw     *textDrawer
	home     string
	noPython bool
	noVim    bool
	term     *fakeTermWindow
	fm       *fakeFMWindow
	typed    []string
	pending  string
	keys     []string
	commands []string
	clicks   [][2]int
	// tuiTyped records the keys typed in a TUI program running in a terminal.
	tuiTyped []string
	// runs records the commands the actuator ran on the host (Run/RunSync).
	lastRunCode int
	// activeID is the window-manager id of the focused window (0: no focus
	// information in the window list).
	activeID int
	// krunner adds a KDE KRunner-like run dialog window (id 99).
	krunner bool
	// newTerminalOnRun opens a fresh terminal window when a terminal
	// command is run (as a desktop does), even when one is already open.
	newTerminalOnRun bool
	// failTerminalRun makes terminal commands fail (no terminal can be had).
	failTerminalRun bool
	// stuckRepl makes exit() at a fake Python REPL prompt do nothing (a REPL
	// that refuses to exit): the honest answer is that it is still running.
	stuckRepl bool
	// debFiles maps a .deb path to the files dpkg-deb -x unpacks from it.
	debFiles map[string][]string
	// onRunSync answers a host command (RunSync) in a test: "" or nil result
	// means the default behaviour.
	onRunSync func(cmd string, ctx context.Context) error
}

func newFakeFSDesktop(t *testing.T, home string) *fakeFSDesktop {
	return &fakeFSDesktop{t: t, draw: newTextDrawer(t), home: home}
}

// shortTempDir is a temporary folder with a short name (the pixel reader
// reads a shorter path faster).
func shortTempDir(t *testing.T) string {
	t.Helper()
	d, err := os.MkdirTemp("", "tht")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(d) })
	return d
}

func (d *fakeFSDesktop) openTerminal(cwd string) {
	d.term = &fakeTermWindow{rect: Rect{40, 200, 1900, 880}, cwd: cwd}
	d.term.lines = []string{d.prompt()}
}

// fakeTermDialogRect is where the failed-child dialog of a dead terminal sits
// (inside the terminal window, as xfce4-terminal puts it).
var fakeTermDialogRect = Rect{120, 280, 760, 440}

// deadTerminal sets up the failure state: a terminal started with a program
// that is not installed (a "Failed to execute child process" dialog, no shell
// behind the window).
func (d *fakeFSDesktop) deadTerminal(cwd, missing string) {
	d.term = &fakeTermWindow{rect: Rect{40, 200, 1900, 880}, cwd: cwd, dead: true, dialog: true}
	_ = missing
}

func (d *fakeFSDesktop) prompt() string {
	cwd := d.term.cwd
	return fmt.Sprintf("user@host:%s$ ", cwd)
}

func (d *fakeFSDesktop) openFileManager(folder string) {
	d.fm = &fakeFMWindow{rect: Rect{100, 120, 1500, 900}, folder: folder}
}

func (d *fakeFSDesktop) fmTitle() string {
	if d.fm == nil {
		return ""
	}
	base := filepath.Base(d.fm.folder)
	if base == "/" || base == "." {
		base = "File System"
	}
	return base + " - Thunar"
}

func (d *fakeFSDesktop) screen() image.Image {
	img := image.NewRGBA(image.Rect(0, 0, 1920, 1080))
	fill(img, Rect{0, 0, 1920, 1080}, color.RGBA{30, 34, 40, 255})
	drawFM := func() {
		if d.fm == nil {
			return
		}
		r := d.fm.rect
		fill(img, r, color.RGBA{0xf4, 0xf4, 0xf4, 255})
		fill(img, Rect{r.X0, r.Y0, r.X1, r.Y0 + 28}, color.RGBA{0x88, 0x90, 0x9c, 255})
		// the location bar, as the file manager draws it
		d.draw.draw(img, r.X0+20, r.Y0+58, d.fm.folder+"/", color.RGBA{20, 20, 20, 255})
		d.draw.draw(img, r.X0+20, r.Y0+90, "File Edit View Go Bookmarks Help", color.RGBA{20, 20, 20, 255})
		// the folder's entries as captions in the file area (right of the
		// places sidebar, below the toolbar): what a look at the window reads
		for i, name := range fakeListDir(d.fm.folder, false, false) {
			col, row := i%5, i/5
			d.draw.draw(img, r.X0+200+col*170, r.Y0+180+row*52, name, color.RGBA{20, 20, 20, 255})
		}
	}
	drawTerm := func() {
		if d.term == nil {
			return
		}
		r := d.term.rect
		fill(img, r, color.RGBA{24, 24, 24, 255})
		if d.term.tui != "" {
			// A TUI program (vim, neovim, nano) owns the whole screen: its
			// ~ column down the left edge and its own text on the screen.
			for i := 0; i < 9; i++ {
				d.draw.draw(img, r.X0+8, r.Y0+60+i*46, "~", color.RGBA{90, 110, 200, 255})
			}
			cx := r.X0 + r.W()/2
			switch d.term.tui {
			case "nvim":
				d.draw.draw(img, cx-60, r.Y0+240, "NVIM v0.11.6", color.RGBA{232, 232, 232, 255})
				d.draw.draw(img, cx-230, r.Y0+280, "Nvim is open source and freely distributable", color.RGBA{232, 232, 232, 255})
				d.draw.draw(img, cx-190, r.Y0+320, "type :help nvim<Enter> to exit", color.RGBA{232, 232, 232, 255})
			case "vim":
				d.draw.draw(img, cx-70, r.Y0+240, "VIM - Vi IMproved", color.RGBA{232, 232, 232, 255})
				d.draw.draw(img, cx-100, r.Y0+280, "version 9.1.2141", color.RGBA{232, 232, 232, 255})
				d.draw.draw(img, cx-220, r.Y0+320, "Vim is open source and freely distributable", color.RGBA{232, 232, 232, 255})
			case "nano":
				d.draw.draw(img, cx-60, r.Y0+60, "GNU nano 8.3", color.RGBA{232, 232, 232, 255})
			}
			if len(d.tuiTyped) > 0 {
				d.draw.draw(img, r.X0+40, r.Y1-60, "keys: "+strings.Join(d.tuiTyped, " "), color.RGBA{232, 232, 232, 255})
			}
			return
		}
		lines := d.term.lines
		if len(lines) > 10 {
			lines = lines[len(lines)-10:]
		}
		y := r.Y0 + 16
		for _, ln := range lines {
			d.draw.draw(img, r.X0+16, y+14, ln, color.RGBA{232, 232, 232, 255})
			y += 22
		}
		if d.term.dialog {
			// The failed-child error dialog xfce4-terminal puts over the empty
			// window: a light box with its message and a Close button.
			dr := fakeTermDialogRect
			fill(img, dr, color.RGBA{0xf0, 0xf0, 0xf0, 255})
			d.draw.draw(img, dr.X0+24, dr.Y0+40, "Failed to execute child", color.RGBA{20, 20, 20, 255})
			d.draw.draw(img, dr.X0+24, dr.Y0+72, "No such file or directory", color.RGBA{20, 20, 20, 255})
			fill(img, Rect{dr.X0 + 20, dr.Y1 - 44, dr.X1 - 20, dr.Y1 - 12}, color.RGBA{0xdc, 0xdc, 0xdc, 255})
			d.draw.draw(img, (dr.X0+dr.X1)/2-24, dr.Y1-22, "Close", color.RGBA{20, 20, 20, 255})
		}
	}
	// The focused window is drawn on top, as the window manager stacks it.
	if d.activeID == 1 && d.fm != nil && d.term != nil {
		drawTerm()
		drawFM()
	} else {
		drawFM()
		drawTerm()
	}
	return img
}

func (d *fakeFSDesktop) windowsJSON() string {
	type win struct {
		ID           int            `json:"id"`
		Title        string         `json:"title"`
		Class        string         `json:"class"`
		Instance     string         `json:"instance"`
		Visible      bool           `json:"visible"`
		Active       bool           `json:"active"`
		Position     map[string]int `json:"position"`
		Size         map[string]int `json:"size"`
		WindowType   string         `json:"windowType"`
		TransientFor int            `json:"transientFor,omitempty"`
	}
	out := struct {
		Windows []win `json:"windows"`
	}{}
	if d.krunner {
		out.Windows = append(out.Windows, win{
			ID: 99, Title: "KRunner", Class: "krunner", Instance: "krunner", Visible: true,
			Active:   d.activeID == 99,
			Position: map[string]int{"x": 600, "y": 80}, Size: map[string]int{"width": 700, "height": 160}, WindowType: "NORMAL",
		})
	}
	if d.fm != nil {
		r := d.fm.rect
		out.Windows = append(out.Windows, win{
			ID: 1, Title: d.fmTitle(), Class: "Thunar", Instance: "thunar", Visible: true, Active: d.activeID == 1,
			Position: map[string]int{"x": r.X0, "y": r.Y0}, Size: map[string]int{"width": r.W(), "height": r.H()}, WindowType: "NORMAL",
		})
		// The dialogs the file manager opens: the name field (Ctrl+Shift+N),
		// the rename dialog (F2) and the delete confirmation (Delete).
		dialog := func(id int, title string) {
			out.Windows = append(out.Windows, win{
				ID: id, Title: title, Class: "Thunar", Instance: "thunar", Visible: true,
				Position: map[string]int{"x": 700, "y": 400}, Size: map[string]int{"width": 320, "height": 160}, WindowType: "DIALOG",
			})
		}
		if d.fm.createOpen {
			dialog(5, "Create New Folder")
		}
		if d.fm.renameOpen {
			dialog(3, `Rename "`+d.fm.renameFrom+`"`)
		}
		if d.fm.deletePending {
			dialog(4, "Attention")
		}
	}
	if d.term != nil {
		r := d.term.rect
		title := "Terminal - user@host: " + d.term.cwd
		if d.term.repl {
			title = "python3"
		}
		out.Windows = append(out.Windows, win{
			ID: 2, Title: title, Class: "Xfce4-terminal", Instance: "xfce4-terminal", Visible: true, Active: d.activeID == 2,
			Position: map[string]int{"x": r.X0, "y": r.Y0}, Size: map[string]int{"width": r.W(), "height": r.H()},
			WindowType: "_NET_WM_WINDOW_TYPE_NORMAL",
		})
		if d.term.dialog {
			// The failed-child dialog as the session's window list describes it:
			// a dialog of the terminal, transient for it, with NO title.
			dr := fakeTermDialogRect
			out.Windows = append(out.Windows, win{
				ID: 7, Title: "", Class: "Xfce4-terminal", Instance: "xfce4-terminal", Visible: true, Active: d.activeID == 0,
				Position: map[string]int{"x": dr.X0, "y": dr.Y0}, Size: map[string]int{"width": dr.W(), "height": dr.H()},
				WindowType: "_NET_WM_WINDOW_TYPE_DIALOG", TransientFor: 2,
			})
		}
	}
	b, _ := json.Marshal(out)
	return string(b)
}

func (d *fakeFSDesktop) actuator() *fakeFSActuator { return &fakeFSActuator{d: d} }

// shellUnquote is the inverse of shellQuote for the simple names the tests use.
func shellUnquote(s string) string {
	s = strings.TrimSpace(s)
	if len(s) >= 2 && s[0] == '\'' && s[len(s)-1] == '\'' {
		return strings.ReplaceAll(s[1:len(s)-1], `'\''`, `'`)
	}
	return s
}

// runLine executes one shell line the way the terminal's shell would, and
// writes the exit status to the marker when the line asks for it.
func (d *fakeFSDesktop) runLine(line string) {
	term := d.term
	if term == nil || term.dead {
		return // no shell behind the window: what is typed there goes nowhere
	}
	line = strings.TrimLeft(line, " ") // the engine types a leading space
	core := line
	marker := ""
	if i := strings.Index(line, "; echo $? > "); i >= 0 {
		core = line[:i]
		marker = strings.TrimSpace(line[i+len("; echo $? > "):])
	}
	exit := 0
	before := term.cwd
	term.lines = append(term.lines, fmt.Sprintf("user@host:%s$ %s", before, core))
	if extra, ex, ok := d.fakeShellExtra(core); ok {
		term.lines = append(term.lines, extra...)
		term.lines = append(term.lines, fmt.Sprintf("user@host:%s$ ", term.cwd))
		if marker != "" {
			_ = os.WriteFile(marker, []byte(fmt.Sprintf("%d\n", ex)), 0o644)
		}
		d.trim()
		return
	}
	switch {
	case core == "vim" || core == "vi" || core == "nvim" || core == "nano" || core == "htop":
		if d.noVim {
			term.lines = append(term.lines, "bash: "+core+": command not found")
			term.lines = append(term.lines, fmt.Sprintf("user@host:%s$ ", term.cwd))
			exit = 127
			break
		}
		term.tui = core
		if core == "vi" {
			term.tui = "vim"
		}
		if marker != "" {
			_ = os.WriteFile(marker, []byte("0\n"), 0o644)
		}
		return
	case core == "python3" || core == "python":
		if d.noPython {
			term.lines = append(term.lines, "bash: "+core+": command not found")
			exit = 127
			break
		}
		term.repl = true
		term.lines = append(term.lines, "Python 3.12.0 (main, test) [GCC 13.2.0] on linux")
		term.lines = append(term.lines, `Type "help", "copyright", "credits" or "license" for more information.`)
		term.lines = append(term.lines, ">>> ")
		if marker != "" {
			_ = os.WriteFile(marker, []byte("0\n"), 0o644)
		}
		d.trim()
		return
	case strings.Contains(core, "apt-get download "):
		// the package manager fetches the .deb into the folder cd'ed to
		dir := term.cwd
		if i := strings.Index(core, "cd "); i >= 0 {
			rest := core[i+3:]
			if j := strings.Index(rest, " && "); j >= 0 {
				dir = shellUnquote(rest[:j])
			}
		}
		pkg := ""
		if i := strings.Index(core, "apt-get download "); i >= 0 {
			pkg = shellUnquote(strings.TrimSpace(core[i+len("apt-get download "):]))
		}
		name := pkg + "_1.0_amd64.deb"
		term.lines = append(term.lines, fmt.Sprintf("Get:1 http://archive.ubuntu.com %s [%s]", pkg, name))
		if pkg != "" {
			if err := os.WriteFile(filepath.Join(dir, name), []byte("!<arch>\ndeb"), 0o644); err != nil {
				term.lines = append(term.lines, "E: "+err.Error())
				exit = 1
			} else {
				term.lines = append(term.lines, "Fetched 7349 kB in 1s (8000 kB/s)")
			}
		} else {
			exit = 1
		}
	case strings.HasPrefix(core, "cd "):
		rest := core[3:]
		pathPart, tail := rest, ""
		if j := strings.Index(rest, " && "); j >= 0 {
			pathPart, tail = rest[:j], rest[j+4:]
		}
		path := shellUnquote(pathPart)
		if st, err := os.Stat(path); err != nil || !st.IsDir() {
			term.lines = append(term.lines, "bash: cd: "+path+": No such file or directory")
			exit = 1
			break
		}
		term.cwd = path
		switch {
		case strings.Contains(tail, "pwd | grep"):
			term.lines = append(term.lines, term.cwd)
		case strings.Contains(tail, "ls -d */"):
			names := fakeListDir(term.cwd, true, true)
			d.writeTee(tail, names)
			for _, n := range names {
				term.lines = append(term.lines, n)
			}
		case strings.Contains(tail, "ls -lah") || strings.Contains(tail, "ls -la"):
			lines := fakeLsLong(term.cwd)
			d.writeTee(tail, lines)
			term.lines = append(term.lines, lines...)
		case strings.Contains(tail, "ls"):
			names := fakeListDir(term.cwd, false, true)
			d.writeTee(tail, names)
			for _, n := range names {
				term.lines = append(term.lines, n)
			}
		}
	case strings.HasPrefix(core, "{ ls"):
		dirsOnly := strings.Contains(core, "ls -d */")
		names := fakeListDir(term.cwd, dirsOnly, dirsOnly)
		d.writeTee(core, names)
		for _, n := range names {
			term.lines = append(term.lines, n)
		}
	case strings.HasPrefix(core, "ls -lah") || strings.HasPrefix(core, "ls -la"):
		lines := fakeLsLong(term.cwd)
		d.writeTee(core, lines)
		term.lines = append(term.lines, lines...)
		if strings.Contains(core, "column -t") || strings.Contains(core, "awk ") {
			term.lines = append(term.lines, "-- table --")
		}
	case core == "apt-get update":
		term.lines = append(term.lines, "Hit:1 http://archive.ubuntu.com/ubuntu noble InRelease")
		term.lines = append(term.lines, "Reading package lists... Done")
	case strings.HasPrefix(core, "ping "):
		host := strings.Fields(core)[1]
		term.lines = append(term.lines, "PING "+host+" ("+host+") 56(84) bytes of data.")
		term.lines = append(term.lines, "64 bytes from "+host+": icmp_seq=1 ttl=59 time=4.21 ms")
		term.lines = append(term.lines, "4 packets transmitted, 4 received, 0% packet loss")
	case core == "uname -a":
		term.lines = append(term.lines, "Linux testhost 7.0.0-56-generic #56-Ubuntu SMP PREEMPT_DYNAMIC x86_64 GNU/Linux")
	case core == "uname -r":
		term.lines = append(term.lines, "7.0.0-56-generic")
	case strings.HasPrefix(core, "echo "):
		term.lines = append(term.lines, strings.TrimSpace(strings.TrimPrefix(core, "echo ")))
	case strings.HasPrefix(core, "touch -- "):
		target := strings.TrimSpace(strings.TrimPrefix(core, "touch -- "))
		if j := strings.Index(target, " && "); j >= 0 {
			target = strings.TrimSpace(target[:j])
		}
		target = shellUnquote(target)
		if f, err := os.OpenFile(target, os.O_CREATE|os.O_WRONLY, 0o644); err != nil {
			term.lines = append(term.lines, "touch: cannot touch: "+err.Error())
			exit = 1
		} else {
			_ = f.Close()
		}
	case strings.HasPrefix(core, "mkdir -p -- "):
		rest := strings.TrimPrefix(core, "mkdir -p -- ")
		target := shellUnquote(rest)
		if j := strings.Index(rest, " && "); j >= 0 {
			target = shellUnquote(rest[:j])
		}
		if err := os.MkdirAll(target, 0o755); err != nil {
			term.lines = append(term.lines, "mkdir: cannot create directory: "+err.Error())
			exit = 1
		} else {
			term.lines = append(term.lines, target)
		}
	default:
		exit = 1
		term.lines = append(term.lines, "bash: "+core+": command not found")
	}
	term.lines = append(term.lines, fmt.Sprintf("user@host:%s$ ", term.cwd))
	if marker != "" {
		_ = os.WriteFile(marker, []byte(fmt.Sprintf("%d\n", exit)), 0o644)
	}
	d.trim()
}

func (d *fakeFSDesktop) trim() {
	if len(d.term.lines) > 16 {
		d.term.lines = d.term.lines[len(d.term.lines)-16:]
	}
}

// fakeLsLong is what `ls -lah` prints for a folder: the long format, one
// entry per line (permissions, links, owner, group, size, date, name).
func fakeLsLong(dir string) []string {
	entries, err := os.ReadDir(dir)
	if err != nil {
		return nil
	}
	out := []string{"total 12K"}
	for _, e := range entries {
		if strings.HasPrefix(e.Name(), ".") {
			continue
		}
		kind := "-rw-r--r--"
		if e.IsDir() {
			kind = "drwxr-xr-x"
		}
		out = append(out, kind+" 1 root root 1.0K Dec 31 10:00 "+e.Name())
	}
	return out
}

func fakeListDir(dir string, dirsOnly, trailingSlash bool) []string {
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
		n := e.Name()
		if trailingSlash && e.IsDir() {
			n += "/"
		}
		out = append(out, n)
	}
	if len(out) == 0 && dirsOnly {
		return []string{"(no directories)"}
	}
	return out
}

func (d *fakeFSDesktop) writeTee(cmd string, lines []string) {
	i := strings.Index(cmd, "| tee ")
	if i < 0 {
		return
	}
	p := shellUnquote(strings.TrimSpace(cmd[i+len("| tee "):]))
	if p == "" {
		return
	}
	_ = os.WriteFile(p, []byte(strings.Join(lines, "\n")+"\n"), 0o644)
}

type fakeFSActuator struct {
	d *fakeFSDesktop
}

func (a *fakeFSActuator) Click(ctx context.Context, x, y int) error {
	a.d.clicks = append(a.d.clicks, [2]int{x, y})
	if fm := a.d.fm; fm != nil && fm.rect.ContainsPoint(x, y) {
		fm.selected = a.d.fmEntryAt(x, y)
	}
	if t := a.d.term; t != nil && t.dialog && fakeTermDialogRect.ContainsPoint(x, y) {
		t.dialog = false // its Close button
	}
	return nil
}

// fmEntryAt is the entry whose caption is at (x,y) in the file manager's
// file area ("" when the point is on empty space).
func (d *fakeFSDesktop) fmEntryAt(x, y int) string {
	fm := d.fm
	if fm == nil {
		return ""
	}
	r := fm.rect
	for i, name := range fakeListDir(fm.folder, false, false) {
		col, row := i%5, i/5
		ex := r.X0 + 200 + col*170
		ey := r.Y0 + 180 + row*52
		if x >= ex-8 && x <= ex+150 && y >= ey-18 && y <= ey+8 {
			return name
		}
	}
	return ""
}

// Read answers the read-only commands the fact answers run on this computer
// (uname -r for the kernel version): the same values the fake terminal shows.
func (a *fakeFSActuator) Read(ctx context.Context, command string) (string, error) {
	switch strings.TrimSpace(command) {
	case "uname -r":
		return "7.0.0-56-generic\n", nil
	case "uname -a":
		return "Linux testhost 7.0.0-56-generic #56-Ubuntu SMP PREEMPT_DYNAMIC x86_64 GNU/Linux\n", nil
	case "hostname":
		return "testhost\n", nil
	}
	return "", fmt.Errorf("fake read: %q not known", command)
}

func (a *fakeFSActuator) DoubleClick(ctx context.Context, x, y int) error { return nil }
func (a *fakeFSActuator) RightClick(ctx context.Context, x, y int) error  { return nil }
func (a *fakeFSActuator) MoveTo(ctx context.Context, x, y int) error      { return nil }
func (a *fakeFSActuator) Scroll(ctx context.Context, x, y, amount int) error {
	return nil
}
func (a *fakeFSActuator) DragTo(ctx context.Context, x, y, toX, toY int) error { return nil }

func (a *fakeFSActuator) TypeText(ctx context.Context, text string) error {
	a.d.typed = append(a.d.typed, text)
	// A TUI program reads keys as they are typed: only an ex command (":"…)
	// or a search ("/"…) waits for Enter.
	if a.d.term != nil && a.d.term.tui != "" && (a.d.fm == nil) && !strings.HasPrefix(text, ":") && !strings.HasPrefix(text, "/") {
		if strings.TrimSpace(text) != "" {
			a.d.tuiTyped = append(a.d.tuiTyped, text)
		}
		return nil
	}
	a.d.pending += text
	if a.d.fm != nil {
		switch {
		case a.d.fm.location || a.d.fm.createOpen:
			a.d.fm.entry += text
		case a.d.fm.renameOpen:
			a.d.fm.renameEntry += text
		}
	}
	return nil
}

func (a *fakeFSActuator) TapKey(ctx context.Context, key string, mods []string) error {
	k := strings.Join(append(append([]string{}, mods...), key), "+")
	a.d.keys = append(a.d.keys, k)
	fm := a.d.fm
	term := a.d.term
	if term != nil && term.dialog && (k == "esc" || k == "escape") {
		term.dialog = false // Escape dismisses the focused dialog
		return nil
	}
	switch {
	case fm != nil && k == "ctrl+a" && fm.renameOpen:
		fm.renameEntry = "" // all selected: typing replaces it
	case fm != nil && k == "ctrl+l":
		fm.location = true
		fm.entry = ""
	case fm != nil && k == "ctrl+shift+n":
		fm.createOpen = true
		fm.entry = ""
	case fm != nil && key == "f2" && fm.selected != "" && !fm.renameOpen && !fm.createOpen && !fm.location:
		fm.renameOpen, fm.renameFrom, fm.renameEntry = true, fm.selected, ""
	case fm != nil && key == "delete" && fm.selected != "" && !fm.renameOpen && !fm.createOpen && !fm.location:
		fm.deletePending, fm.deleteName = true, fm.selected
	case fm != nil && key == "enter" && fm.renameOpen:
		a.d.pending = ""
		if fm.renameEntry != "" && fm.renameFrom != "" {
			oldP := filepath.Join(fm.folder, fm.renameFrom)
			newP := filepath.Join(fm.folder, fm.renameEntry)
			if _, err := os.Lstat(newP); err != nil {
				_ = os.Rename(oldP, newP)
			}
		}
		fm.renameOpen, fm.renameFrom, fm.renameEntry, fm.selected = false, "", "", ""
	case fm != nil && key == "enter" && fm.deletePending:
		a.d.pending = ""
		if fm.deleteName != "" {
			_ = os.RemoveAll(filepath.Join(fm.folder, fm.deleteName))
		}
		fm.deletePending, fm.deleteName, fm.selected = false, "", ""
	case fm != nil && key == "enter" && fm.location:
		a.d.pending = ""
		path := shellUnquote(fm.entry)
		if !fm.frozen {
			if st, err := os.Stat(path); err == nil && st.IsDir() {
				fm.folder = path
			}
		}
		fm.location = false
		fm.entry = ""
	case fm != nil && key == "enter" && fm.createOpen:
		a.d.pending = ""
		if fm.entry != "" {
			_ = os.MkdirAll(filepath.Join(fm.folder, fm.entry), 0o755)
		}
		fm.createOpen = false
		fm.entry = ""
	case term != nil && term.tui != "" && (key == "enter" || k == "esc"):
		// A TUI program owns the terminal: keys go to it, not to a shell.
		text := strings.TrimSpace(a.d.pending)
		a.d.pending = ""
		if text == "" && k == "esc" {
			return nil
		}
		quit := text == ":q" || text == ":q!" || text == ":wq" || text == ":qa" || text == ":qa!" || text == ":wqa"
		if term.tui == "nano" {
			quit = false
		}
		if term.tui == "htop" || term.tui == "btop" {
			quit = text == "q"
		}
		if quit {
			term.tui = ""
			term.lines = []string{a.d.prompt()}
			return nil
		}
		a.d.term.typed = append(a.d.term.typed, text)
		a.d.tuiTyped = append(a.d.tuiTyped, text)
	case term != nil && key == "enter" && term.repl && a.d.pending != "":
		// A Python REPL is running: what is typed is read by Python, not by
		// the shell. "exit()" ends it and the shell prompt comes back; any
		// other line is echoed behind the >>> prompt.
		line := a.d.pending
		a.d.pending = ""
		term.typed = append(term.typed, line)
		term.lines = append(term.lines, ">>> "+line)
		if strings.TrimSpace(line) == "exit()" || strings.TrimSpace(line) == "quit()" {
			if !a.d.stuckRepl {
				term.repl = false
				term.lines = append(term.lines, fmt.Sprintf("user@host:%s$ ", term.cwd))
			} else {
				term.lines = append(term.lines, ">>> ")
			}
		} else {
			term.lines = append(term.lines, ">>> ")
		}
		a.d.trim()
	case term != nil && key == "enter" && a.d.pending != "":
		line := a.d.pending
		a.d.pending = ""
		a.d.term.typed = append(a.d.term.typed, line)
		a.d.runLine(line)
	case k == "esc":
		if fm != nil {
			if fm.renameOpen {
				fm.renameOpen, fm.renameFrom, fm.renameEntry = false, "", ""
			} else if fm.deletePending {
				fm.deletePending, fm.deleteName = false, ""
			} else if !fm.location && !fm.createOpen {
				fm.selected = "" // unselect all
			}
			fm.location, fm.createOpen, fm.entry = false, false, ""
		}
	}
	return nil
}

func (a *fakeFSActuator) Run(ctx context.Context, command string) error {
	a.d.commands = append(a.d.commands, command)
	if a.d.failTerminalRun {
		return fmt.Errorf("cannot run %s", command)
	}
	if a.d.onRunSync != nil {
		if err := a.d.onRunSync(command, ctx); err != nil {
			return err
		}
	}
	// Opening the file manager or a terminal creates its window.
	if a.d.fm == nil && (strings.Contains(command, "thunar") || strings.Contains(command, "nautilus") || strings.Contains(command, "dolphin")) {
		folder := ""
		for _, f := range strings.Fields(command) {
			f = shellUnquote(f)
			if st, err := os.Stat(f); err == nil && st.IsDir() {
				folder = f
			}
		}
		if folder == "" {
			folder = homeDir()
		}
		a.d.openFileManager(folder)
		a.d.activeID = 1
	}
	if strings.Contains(command, "terminal") || command == "xterm" {
		if a.d.newTerminalOnRun || a.d.term == nil {
			a.d.openTerminal(a.d.homeDirOr())
		}
		a.d.activeID = 2
	}
	return nil
}

func (a *fakeFSActuator) RunSync(ctx context.Context, command string) error {
	a.d.commands = append(a.d.commands, command)
	if a.d.onRunSync != nil {
		return a.d.onRunSync(command, ctx)
	}
	if strings.Contains(command, "wmctrl -i -a 0x2") || strings.Contains(command, "windowactivate 2") {
		a.d.activeID = 2
	}
	if strings.Contains(command, "wmctrl -i -a 0x1") || strings.Contains(command, "windowactivate 1") {
		a.d.activeID = 1
	}
	if strings.Contains(command, "-i -c 0x2") || strings.Contains(command, "windowclose 2") {
		a.d.term = nil // closed through the window manager
	}
	if strings.HasPrefix(command, "mkdir -p -- ") {
		target := shellUnquote(strings.TrimPrefix(command, "mkdir -p -- "))
		if err := os.MkdirAll(target, 0o755); err != nil {
			return err
		}
	}
	if strings.HasPrefix(command, "touch -- ") {
		target := shellUnquote(strings.TrimPrefix(command, "touch -- "))
		f, err := os.OpenFile(target, os.O_CREATE|os.O_WRONLY, 0o644)
		if err != nil {
			return err
		}
		_ = f.Close()
	}
	return nil
}

func (d *fakeFSDesktop) homeDirOr() string {
	if d.home != "" {
		return d.home
	}
	return homeDir()
}

// runnerFor builds a Runner on a fake desktop for one request.
func (d *fakeFSDesktop) runner(s *Space, request string, preferTerminal bool) (*Runner, *fakeReporter) {
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "t-1", Request: request, Reporter: rep,
		Actuator:   d.actuator(),
		Capture:    func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:    func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		Cursor:     func() (image.Point, bool) { return image.Point{960, 540}, true },
		NoSentinel: true, PreferTerminal: preferTerminal,
		PollBase: time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 8 * time.Second,
	})
	return r, rep
}

// ---- Resolver: which folder, which action, which program --------------------

func TestFilesystemResolution(t *testing.T) {
	g := SeedGraph()
	cases := []struct {
		text    string
		inTerm  bool
		concept string
		action  string
		actOn   string
		path    string
	}{
		{"go to download dir", true, "desktop.terminal", "act.cd", "place.downloads", "~/Downloads"},
		{"go to download dir", false, "desktop.file-manager", "act.open", "place.downloads", "~/Downloads"},
		{"go to the downloads folder", false, "desktop.file-manager", "act.open", "place.downloads", "~/Downloads"},
		{"list all directories", true, "desktop.terminal", "act.list", "folder", ""},
		{"list all directories", false, "desktop.file-manager", "act.list", "folder", ""},
		{"list directories in downloads", false, "desktop.file-manager", "act.list", "place.downloads", "~/Downloads"},
		{"list directories in downloads", true, "desktop.terminal", "act.list", "place.downloads", "~/Downloads"},
		{"go to /etc in terminal", false, "desktop.terminal", "act.cd", "dir.etc", "/etc"},
		{"cd ~/Downloads", false, "desktop.terminal", "act.cd", "place.downloads", "~/Downloads"},
		{"create dir wassup in /etc", true, "desktop.terminal", "act.create", "dir.etc", "/etc"},
		{"create dir wassup in /etc", false, "folder", "act.create", "dir.etc", "/etc"},
		{"go to the /etc dir", false, "desktop.file-manager", "act.open", "dir.etc", "/etc"},
	}
	for _, c := range cases {
		res := ResolveLocalCtx(g, c.text, ResolveContext{InTerminal: c.inTerm})
		if res == nil {
			t.Errorf("%q (terminal=%v) → nil", c.text, c.inTerm)
			continue
		}
		if res.ConceptID != c.concept || res.ActionID != c.action || res.ActOn != c.actOn {
			t.Errorf("%q (terminal=%v) → %s/%s actOn=%s, want %s/%s actOn=%s", c.text, c.inTerm,
				res.ConceptID, res.ActionID, res.ActOn, c.concept, c.action, c.actOn)
		}
		if p, _ := res.Params["path"].(string); p != c.path {
			t.Errorf("%q (terminal=%v) path = %q, want %q", c.text, c.inTerm, p, c.path)
		}
	}
	// "create dir wassup in /etc" keeps the name to create.
	res := ResolveLocalCtx(g, "create dir wassup in /etc", ResolveContext{InTerminal: true})
	if name, _ := res.Params["name"].(string); name != "wassup" {
		t.Errorf("create name = %q, want wassup", name)
	}
	// "open terminal" still just opens the terminal (it is not a folder).
	if res := ResolveLocal(g, "open terminal"); res == nil || res.ConceptID != "desktop.terminal" || res.ActionID != "act.open" {
		t.Errorf("open terminal → %+v", res)
	}
	// "open my home folder" keeps the file manager's act.open shape.
	if res := ResolveLocal(g, "open my home folder"); res == nil || res.ConceptID != "desktop.file-manager" || res.ActionID != "act.open" {
		t.Errorf("open my home folder → %+v", res)
	}
}

func TestPythonReplResolution(t *testing.T) {
	g := SeedGraph()
	for _, text := range []string{"open python repl", "open a python shell", "start python", "open python"} {
		res := ResolveLocal(g, text)
		if res == nil || res.ConceptID != "app.python" || res.ActionID != "act.open" {
			t.Errorf("%q → %+v, want app.python / act.open", text, res)
		}
	}
	// The REPL prompt is a concept of its own, and python is an interpreter.
	if _, ok := g.Get("python.repl"); !ok {
		t.Fatal("python.repl concept missing")
	}
	if !g.IsA("app.python", "program") {
		t.Fatal("app.python must be a program")
	}
	if !NewRunner(RunnerDeps{Space: &Space{graph: g}}).isInterpreter("app.python") {
		t.Fatal("app.python must be known as an interpreter")
	}
	// The folder concepts carry the path they stand for.
	for id, want := range map[string]string{"dir.etc": "/etc", "place.downloads": "~/Downloads", "dir.home": "~"} {
		if got := folderPathFor(g, id); got != want {
			t.Errorf("folderPathFor(%s) = %q, want %q", id, got, want)
		}
	}
}

// ---- The terminal's side ---------------------------------------------------

func TestTerminalChangeDir(t *testing.T) {
	home := shortTempDir(t)
	target := filepath.Join(home, "Downloads")
	if err := os.MkdirAll(target, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "go to "+target+" in terminal", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	typed := strings.Join(d.typed, " | ")
	if !strings.Contains(typed, "cd "+shellQuote(target)) || !strings.Contains(typed, "pwd") {
		t.Fatalf("the terminal did not get cd + pwd: %q", typed)
	}
	if f, ok := s.Memory().GetFact("terminal.cwd"); !ok || f.Value != target {
		t.Fatalf("terminal.cwd = %+v (ok=%v), want %s", f, ok, target)
	}
	if !strings.Contains(rep.detail, "the terminal is in "+target) {
		t.Fatalf("detail = %q", rep.detail)
	}
}

func TestTerminalChangeDirMissingFolderFails(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	missing := filepath.Join(home, "not-there")
	r, rep := d.runner(s, "go to "+missing+" in terminal", false)
	_ = r.Run(context.Background())
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusBroken {
		t.Fatalf("outcome = %+v, want broken", r.Episode())
	}
	if !strings.Contains(rep.detail, "is not there") {
		t.Fatalf("detail = %q, want a clear reason", rep.detail)
	}
	if len(d.typed) != 0 {
		t.Fatalf("nothing should be typed into the terminal: %q", d.typed)
	}
}

func TestTerminalListDirectories(t *testing.T) {
	home := shortTempDir(t)
	target := filepath.Join(home, "Downloads")
	for _, n := range []string{"alpha", "beta"} {
		if err := os.MkdirAll(filepath.Join(target, n), 0o755); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.WriteFile(filepath.Join(target, "notes.txt"), []byte("x"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	s.Memory().SetFact("terminal.cwd", "folder", target, 0.95, "action", time.Minute)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(target)
	r, rep := d.runner(s, "list all directories", true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	typed := strings.Join(d.typed, " | ")
	if !strings.Contains(typed, "ls -d */") {
		t.Fatalf("the terminal did not get a directory listing: %q", typed)
	}
	for _, want := range []string{"alpha", "beta"} {
		if !strings.Contains(rep.detail, want) {
			t.Errorf("detail %q lacks %s", rep.detail, want)
		}
	}
	if strings.Contains(rep.detail, "notes.txt") {
		t.Errorf("detail %q should list only the directories", rep.detail)
	}
}

func TestTerminalCreateFolder(t *testing.T) {
	home := shortTempDir(t)
	target := filepath.Join(home, "etc")
	if err := os.MkdirAll(target, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "create dir wassup in "+target+" in terminal", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if st, err := os.Stat(filepath.Join(target, "wassup")); err != nil || !st.IsDir() {
		t.Fatalf("the folder was not made by the terminal: %v", err)
	}
	typed := strings.Join(d.typed, " | ")
	if !strings.Contains(typed, "mkdir -p -- "+shellQuote(filepath.Join(target, "wassup"))) {
		t.Fatalf("the terminal did not get mkdir: %q", typed)
	}
}

// ---- The file manager's side (bug 2) ---------------------------------------

func TestFileManagerGoToVerifiesFolder(t *testing.T) {
	home := shortTempDir(t)
	target := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(home)
	r, rep := d.runner(s, "go to "+target, false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if d.fm.folder != target {
		t.Fatalf("the file manager is at %q, want %s", d.fm.folder, target)
	}
	keys := strings.Join(d.keys, ",")
	if !strings.Contains(keys, "ctrl+l") {
		t.Fatalf("navigation did not use the location bar (Ctrl+L): %q", keys)
	}
	if !strings.Contains(strings.Join(d.typed, "|"), target) {
		t.Fatalf("the path was not typed into the location bar: %q", d.typed)
	}
	if f, ok := s.Memory().GetFact("fm.folder"); !ok || f.Value != target {
		t.Fatalf("fm.folder = %+v (ok=%v), want %s", f, ok, target)
	}
}

func TestFileManagerGoToFailsWhenNotShown(t *testing.T) {
	home := shortTempDir(t)
	target := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(home)
	d.fm.frozen = true // Ctrl+L + Enter leaves it where it was
	r, rep := d.runner(s, "go to "+target, false)
	_ = r.Run(context.Background())
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusBroken {
		t.Fatalf("outcome = %+v, want broken", r.Episode())
	}
	if !strings.Contains(rep.detail, "did not go to "+target) {
		t.Fatalf("detail = %q, want a clear reason the folder is not shown", rep.detail)
	}
}

func TestFileManagerCreateFolderAfterGoTo(t *testing.T) {
	home := shortTempDir(t)
	target := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(home)
	// Clause 1: go to the folder (verified, remembered).
	r1, rep1 := d.runner(s, "go to "+target, false)
	if err := r1.Run(context.Background()); err != nil || r1.Episode().Outcome != executionengine.StatusCompleted {
		t.Fatalf("go to failed: %v %+v (%s)", err, r1.Episode(), rep1.detail)
	}
	// Clause 2: create a folder there, as a new episode on the same space.
	r2, rep2 := d.runner(s, "create new dir wassup", false)
	if err := r2.Run(context.Background()); err != nil {
		t.Fatalf("create: %v", err)
	}
	if ep := r2.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r2.Episode(), rep2.detail)
	}
	if st, err := os.Stat(filepath.Join(target, "wassup")); err != nil || !st.IsDir() {
		t.Fatalf("wassup was not made in %s: %v", target, err)
	}
	if _, err := os.Stat(filepath.Join(home, "wassup")); err == nil {
		t.Fatalf("wassup was made in the home folder instead of %s", target)
	}
	if !strings.Contains(strings.Join(d.keys, ","), "ctrl+shift+n") {
		t.Fatalf("the folder was not made with Ctrl+Shift+N: %v", d.keys)
	}
	// A follow-up ("open the folder I created") knows what was made.
	if f, ok := s.Memory().GetFact("last.created"); !ok || f.Value != "wassup" {
		t.Fatalf("last.created = %+v (ok=%v)", f, ok)
	}
}

func TestFileManagerCreateRefusesUnverifiedFolder(t *testing.T) {
	home := shortTempDir(t)
	other := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(home)
	// What an earlier step claims, while the window shows another folder.
	s.Memory().SetFact("fm.folder", "folder", other, 0.95, "action", time.Minute)
	r, rep := d.runner(s, "create new dir wassup", false)
	_ = r.Run(context.Background())
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusBroken {
		t.Fatalf("outcome = %+v, want broken", r.Episode())
	}
	if !strings.Contains(rep.detail, "not showing") {
		t.Fatalf("detail = %q", rep.detail)
	}
	for _, dir := range []string{home, other} {
		if _, err := os.Stat(filepath.Join(dir, "wassup")); err == nil {
			t.Fatalf("wassup was created in %s despite the file manager not showing it", dir)
		}
	}
}

func TestFileManagerCreateWithPathNavigatesFirst(t *testing.T) {
	home := shortTempDir(t)
	target := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(home)
	r, rep := d.runner(s, "create dir wassup in "+target, false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if d.fm.folder != target {
		t.Fatalf("the file manager is at %q, want %s", d.fm.folder, target)
	}
	if st, err := os.Stat(filepath.Join(target, "wassup")); err != nil || !st.IsDir() {
		t.Fatalf("wassup was not made in %s: %v", target, err)
	}
	if _, err := os.Stat(filepath.Join(home, "wassup")); err == nil {
		t.Fatalf("wassup was made in home instead of %s", target)
	}
}

// ---- The REPL (bug 3) -------------------------------------------------------

func TestOpenPythonReplInTerminal(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "open python repl", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "python3") {
		t.Fatalf("python3 was not typed in the terminal: %q", d.typed)
	}
	if !strings.Contains(rep.detail, ">>>") {
		t.Fatalf("detail = %q, want the >>> prompt reported", rep.detail)
	}
	if f, ok := s.Memory().GetFact("last.opened"); !ok || f.ConceptID != "app.python" {
		t.Fatalf("last.opened = %+v (ok=%v)", f, ok)
	}
}

func TestOpenPythonReplOpensTerminal(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	r, rep := d.runner(s, "open a python shell", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if d.term == nil {
		t.Fatal("a terminal was not opened")
	}
	if !strings.Contains(strings.Join(d.commands, "|"), "terminal") {
		t.Fatalf("no terminal command was run: %q", d.commands)
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "python3") {
		t.Fatalf("python3 was not typed: %q", d.typed)
	}
}

func TestOpenPythonReplFailsWithoutPrompt(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.noPython = true
	d.openTerminal(home)
	r, rep := d.runner(s, "open python repl", false)
	_ = r.Run(context.Background())
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusBroken {
		t.Fatalf("outcome = %+v, want broken", r.Episode())
	}
	if !strings.Contains(rep.detail, "could not be started") {
		t.Fatalf("detail = %q", rep.detail)
	}
}

func TestTerminalTypeCommand(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "type ls in the terminal", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "ls") {
		t.Fatalf("ls was not typed in the terminal: %q", d.typed)
	}
	if !strings.Contains(strings.Join(d.keys, ","), "enter") {
		t.Fatalf("ls was typed but not run (no Enter): %q", d.keys)
	}
	if !strings.Contains(rep.detail, "typed \"ls\"") {
		t.Fatalf("detail = %q", rep.detail)
	}
}

// ---- The file manager's everyday changes ------------------------------------

// timelineHas reports whether the episode recorded an event of a kind about a
// concept.
func timelineHas(ep *Episode, typ, concept string) bool {
	if ep == nil {
		return false
	}
	for _, ev := range ep.Timeline {
		if ev.Type == typ && ev.Concept == concept {
			return true
		}
	}
	return false
}

// "rename the folder drafts to finals": the item is clicked, F2 opens the
// rename dialog — expected (fm.rename-dialog), never dismissed as an
// interruption — the new name is typed and confirmed, and the folder is
// renamed on disk and read in the window.
func TestFileManagerRenameFolder(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	if err := os.MkdirAll(filepath.Join(home, "drafts"), 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(home)
	r, rep := d.runner(s, "rename the folder drafts to finals", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if st, err := os.Stat(filepath.Join(home, "finals")); err != nil || !st.IsDir() {
		t.Fatalf("finals was not made: %v", err)
	}
	if _, err := os.Stat(filepath.Join(home, "drafts")); err == nil {
		t.Fatalf("drafts is still there")
	}
	keys := strings.Join(d.keys, ",")
	if !strings.Contains(keys, "f2") {
		t.Fatalf("F2 was not pressed: %q", keys)
	}
	if !strings.Contains(keys, "ctrl+a") {
		t.Fatalf("the old name was not selected before typing: %q", keys)
	}
	if !strings.Contains(strings.Join(d.typed, "|"), "finals") {
		t.Fatalf("the new name was not typed: %q", d.typed)
	}
	// The dialog the way opens is expected and met, never an interruption.
	if !timelineHas(r.Episode(), "expect", "fm.rename-dialog") {
		t.Fatalf("the rename dialog was not expected in the timeline: %+v", r.Episode().Timeline)
	}
	if !timelineHas(r.Episode(), "met", "fm.rename-dialog") {
		t.Fatalf("the rename dialog was not seen: %+v", r.Episode().Timeline)
	}
	if timelineHas(r.Episode(), "interrupt", "desktop.dialog") {
		t.Fatalf("the rename dialog was treated as an interruption: %+v", r.Episode().Timeline)
	}
	if !strings.Contains(rep.detail, "shown in the file manager window") {
		t.Fatalf("detail = %q", rep.detail)
	}
}

// A rename of an item the window does not show fails honestly: nothing is
// renamed anywhere.
func TestFileManagerRenameMissingItemFails(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(home)
	r, rep := d.runner(s, "rename the folder drafts to finals", false)
	_ = r.Run(context.Background())
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusBroken {
		t.Fatalf("outcome = %+v, want broken", r.Episode())
	}
	if !strings.Contains(rep.detail, "drafts") || !strings.Contains(rep.detail, "not in") {
		t.Fatalf("detail = %q", rep.detail)
	}
	if _, err := os.Stat(filepath.Join(home, "finals")); err == nil {
		t.Fatalf("finals was made although drafts was not there")
	}
}

// "delete the file junk.txt": the item is clicked, Delete removes it — the
// confirmation dialog is expected and confirmed, never dismissed — and the
// file is gone from disk and from the window.
func TestFileManagerDeleteFile(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	if err := os.WriteFile(filepath.Join(home, "junk.txt"), []byte("junk\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(home)
	r, rep := d.runner(s, "delete the file junk.txt", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if _, err := os.Lstat(filepath.Join(home, "junk.txt")); err == nil {
		t.Fatalf("junk.txt is still there")
	}
	if !strings.Contains(strings.Join(d.keys, ","), "delete") {
		t.Fatalf("Delete was not pressed: %q", d.keys)
	}
	if !timelineHas(r.Episode(), "expect", "fm.delete-confirmation") {
		t.Fatalf("the delete confirmation was not expected: %+v", r.Episode().Timeline)
	}
	if !timelineHas(r.Episode(), "met", "fm.delete-confirmation") {
		t.Fatalf("the delete confirmation was not seen: %+v", r.Episode().Timeline)
	}
	if timelineHas(r.Episode(), "interrupt", "desktop.dialog") {
		t.Fatalf("the delete confirmation was treated as an interruption: %+v", r.Episode().Timeline)
	}
	if !strings.Contains(rep.detail, "gone from disk") {
		t.Fatalf("detail = %q", rep.detail)
	}
}

// Deleting something that is not in the folder shown fails honestly.
func TestFileManagerDeleteMissingFails(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(home)
	r, rep := d.runner(s, "delete the file junk.txt", false)
	_ = r.Run(context.Background())
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusBroken {
		t.Fatalf("outcome = %+v, want broken", r.Episode())
	}
	if !strings.Contains(rep.detail, "not in") {
		t.Fatalf("detail = %q", rep.detail)
	}
}

// "create a new file called todo.txt" makes a FILE (not a folder) in the
// folder the file manager shows, and reads it in the window.
func TestFileManagerCreateFile(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(home)
	r, rep := d.runner(s, "create a new file called todo.txt", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	st, err := os.Stat(filepath.Join(home, "todo.txt"))
	if err != nil {
		t.Fatalf("todo.txt was not made: %v", err)
	}
	if st.IsDir() {
		t.Fatalf("todo.txt was made as a folder, not a file")
	}
	if !strings.Contains(rep.detail, "made the file todo.txt") {
		t.Fatalf("detail = %q", rep.detail)
	}
	if strings.Contains(strings.Join(d.keys, ","), "ctrl+shift+n") {
		t.Fatalf("the new-folder key was used for a file: %q", d.keys)
	}
}

// "open a file manager" starts the file manager at the home folder (a bare
// command inherits the server's working directory, which is no place a
// person works in).
func TestOpenFileManagerStartsAtHome(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	s := newTestSpace(t)
	if r0 := NewRunner(RunnerDeps{Space: s}); r0.fileManagerLaunch(home) == "" {
		t.Skip("no file manager command installed")
	}
	d := newFakeFSDesktop(t, home)
	r, rep := d.runner(s, "open a file manager", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if d.fm == nil {
		t.Fatal("no file manager window was opened")
	}
	if filepath.Clean(d.fm.folder) != filepath.Clean(home) {
		t.Fatalf("file manager opened at %q, want the home folder %q", d.fm.folder, home)
	}
	if !strings.Contains(strings.Join(d.commands, "|"), home) {
		t.Fatalf("the file manager command did not name the home folder: %q", d.commands)
	}
}

// "open a file manager" when one is already open at another folder brings it
// to the home folder (the folder a file manager opens at).
func TestOpenFileManagerShowsHomeWhenOpenElsewhere(t *testing.T) {
	home := shortTempDir(t)
	other := shortTempDir(t)
	t.Setenv("HOME", home)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(other)
	r, rep := d.runner(s, "open a file manager", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if filepath.Clean(d.fm.folder) != filepath.Clean(home) {
		t.Fatalf("file manager shows %q, want the home folder %q", d.fm.folder, home)
	}
}

// A folder inside home is not home: the location bar showing
// "/root/Downloads" is not "/root", so "open a file manager" moves it home
// (the path is compared as a whole, never as a prefix or a substring).
func TestOpenFileManagerSubfolderIsNotHome(t *testing.T) {
	home := shortTempDir(t)
	downloads := filepath.Join(home, "Downloads")
	if err := os.MkdirAll(downloads, 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv("HOME", home)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(downloads)
	r, rep := d.runner(s, "open a file manager", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if filepath.Clean(d.fm.folder) != filepath.Clean(home) {
		t.Fatalf("file manager shows %q, want the home folder %q (a subfolder of home is not home)", d.fm.folder, home)
	}
}

// "open the Downloads folder in the file manager": the "~" in the path is
// expanded to the home folder (not left literal) and the window is walked
// there and verified.
func TestOpenFolderInFileManagerExpandsTilde(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	downloads := filepath.Join(home, "Downloads")
	if err := os.MkdirAll(downloads, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(home)
	r, rep := d.runner(s, "open the Downloads folder in the file manager", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if filepath.Clean(d.fm.folder) != filepath.Clean(downloads) {
		t.Fatalf("file manager shows %q, want %q", d.fm.folder, downloads)
	}
	if strings.Contains(rep.detail, "~") {
		t.Fatalf("the literal ~ is in the detail: %q", rep.detail)
	}
}

// The name parsers read what the requests say.
func TestEntryNameParsing(t *testing.T) {
	s := newTestSpace(t)
	rn := func(text string) (string, string) {
		r := NewRunner(RunnerDeps{Space: s, Request: text})
		return r.renameNames(&Resolution{Params: map[string]any{}})
	}
	if a, b := rn("rename the folder drafts to finals"); a != "drafts" || b != "finals" {
		t.Fatalf("rename parse = %q → %q", a, b)
	}
	if a, b := rn("rename the file /root/oldname.txt to /root/newname.txt"); a != "/root/oldname.txt" || b != "/root/newname.txt" {
		t.Fatalf("rename parse (paths) = %q → %q", a, b)
	}
	if a, b := rn("rename notes.txt as todo.txt"); a != "notes.txt" || b != "todo.txt" {
		t.Fatalf("rename parse (as) = %q → %q", a, b)
	}
	// The names a resolution carries in its parameters (after resolve.go has
	// read them): name/to for a rename, name for a delete.
	if a, b := NewRunner(RunnerDeps{Space: s, Request: "rename the folder drafts to finals"}).renameNames(&Resolution{Params: map[string]any{"name": "drafts", "to": "finals"}}); a != "drafts" || b != "finals" {
		t.Fatalf("rename params = %q → %q", a, b)
	}
	if a, b := NewRunner(RunnerDeps{Space: s, Request: "rename /root/a.txt to /root/b.txt"}).renameNames(&Resolution{Params: map[string]any{"path": "/root/a.txt", "to": "/root/b.txt"}}); a != "/root/a.txt" || b != "/root/b.txt" {
		t.Fatalf("rename params (paths) = %q → %q", a, b)
	}
	dn := func(text string) string {
		r := NewRunner(RunnerDeps{Space: s, Request: text})
		return r.deleteName(&Resolution{Params: map[string]any{}})
	}
	for text, want := range map[string]string{
		"delete the file junk.txt":                            "junk.txt",
		"delete the folder drafts":                            "drafts",
		"remove /root/junk.txt":                               "/root/junk.txt",
		"delete the file junk.txt in Downloads":               "junk.txt",
		"delete the folder /root/drafts and everything in it": "/root/drafts",
	} {
		if got := dn(text); got != want {
			t.Errorf("deleteName(%q) = %q, want %q", text, got, want)
		}
	}
	// File vs folder.
	cf := func(text string) bool {
		r := NewRunner(RunnerDeps{Space: s, Request: text})
		return r.requestCreatesFile(ResolveLocalCtx(s.Graph(), text, ResolveContext{}))
	}
	if !cf("create a new file called todo.txt") {
		t.Errorf("create a new file called todo.txt should be a file")
	}
	if cf("create a new folder called reports") {
		t.Errorf("create a new folder called reports should be a folder")
	}
	if !cf("create an empty file named notes.txt") {
		t.Errorf("create an empty file named notes.txt should be a file")
	}
}

// A caption read off the screen matches the name it reads as, tolerating a
// misread letter.
func TestNameReadMatch(t *testing.T) {
	yes := []struct{ read, want string }{
		{"drafts", "drafts"},
		{"f:inals", "finals"},
		{"dmfts", "drafts"},
		{"download!", "Downloads"},
		{"I junk.txtI", "junk.txt"},
		{"quartedy-mport.txt", "quarterly-report.txt"},
	}
	for _, c := range yes {
		if !nameReadMatch(c.read, c.want) {
			t.Errorf("nameReadMatch(%q, %q) = false, want true", c.read, c.want)
		}
	}
	no := []struct{ read, want string }{
		{"Downloads", "finals"},
		{"e", "reports"},
		{"finals", "reports"},
		{"mm", "finals"},
	}
	for _, c := range no {
		if nameReadMatch(c.read, c.want) {
			t.Errorf("nameReadMatch(%q, %q) = true, want false", c.read, c.want)
		}
	}
}

// A create request that names its own thing takes no subject from the
// previous request ("create a new file called todo.txt" after "open a file
// manager" made a file called "todo.txt file manager").
func TestNamesOwnItemStopsFollowupCompletion(t *testing.T) {
	for _, s := range []string{
		"create a new file called todo.txt",
		"create a folder called reports",
		"make a folder named drafts",
	} {
		if !namesOwnItem(s) {
			t.Errorf("namesOwnItem(%q) = false, want true", s)
		}
	}
	for _, s := range []string{
		"open a file manager",
		"maximize the window",
		"create a folder in downloads",
	} {
		if namesOwnItem(s) {
			t.Errorf("namesOwnItem(%q) = true, want false", s)
		}
	}
}
