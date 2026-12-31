package conceptspace

import (
	"context"
	"encoding/json"
	"image"
	"image/color"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// ---- Resolver: literal text, typing targets, saving, desktop paths ---------

func TestEditorTextResolution(t *testing.T) {
	g := SeedGraph()
	// Literal text after a colon is kept exactly, newlines included; its
	// words never name concepts ("three" is not the digit-3 button, "up" is
	// not the released state, "sh" is not a shell).
	cases := []struct {
		text    string
		literal string
		newline bool
	}{
		{"type: buy milk and eggs", "buy milk and eggs", false},
		{"type: line one\nline two", "line one\nline two", false},
		{"type: what's up", "what's up", false},
		{"write this text: buy milk\ncall mom\nfinish report", "buy milk\ncall mom\nfinish report", false},
		{"write this text: #!/bin/sh\necho hello from the script", "#!/bin/sh\necho hello from the script", false},
		{"add a new line: three", "three", true},
		{"go to the end and add a new line: three", "three", true},
	}
	for _, c := range cases {
		res := ResolveLocal(g, c.text)
		if res == nil {
			t.Errorf("%q -> nil", c.text)
			continue
		}
		if res.ActionID != "act.type" {
			t.Errorf("%q -> action %s, want act.type", c.text, res.ActionID)
		}
		if got, _ := res.Params["text"].(string); got != c.literal {
			t.Errorf("%q -> text %q, want %q", c.text, got, c.literal)
		}
		if got, _ := res.Params["newline"].(bool); got != c.newline {
			t.Errorf("%q -> newline %v, want %v", c.text, got, c.newline)
		}
		if res.ConceptID != "display" && res.ConceptID != "desktop.text-editor" {
			t.Errorf("%q -> concept %s, want the display (the focused window) or the text editor", c.text, res.ConceptID)
		}
	}
	// "go to the end" and "add a new line" target the text editor.
	if res := ResolveLocal(g, "go to the end"); res == nil || res.ActionID != "act.key" || res.Params["key"] != "ctrl+end" || res.ConceptID != "desktop.text-editor" {
		t.Errorf("go to the end -> %+v", res)
	}
	// "type: …" after "open the text editor": the subject is the editor and
	// the text stays literal.
	for _, c := range [][2]string{
		{"open the text editor", "type: buy milk and eggs"},
		{"open the text editor", "write this text: buy milk\ncall mom"},
		{"open the text editor", "type: line one\nline two"},
		{"open the text editor", "add a new line: four"},
	} {
		eff, ok := CompleteFollowup(g, c[1], c[0])
		if !ok {
			t.Errorf("followup %q after %q was not completed", c[1], c[0])
			continue
		}
		res := ResolveLocal(g, eff)
		if res == nil || res.ConceptID != "desktop.text-editor" || res.ActionID != "act.type" {
			t.Errorf("followup %q -> %q -> %+v, want text editor act.type", c[1], eff, res)
		}
	}
	eff, _ := CompleteFollowup(g, "type: buy milk and eggs", "open the text editor")
	if got, _ := ResolveLocal(g, eff).Params["text"].(string); got != "buy milk and eggs" {
		t.Errorf("completed %q -> text %q, want the literal untouched", eff, got)
	}
}

func TestEditorSaveResolution(t *testing.T) {
	g := SeedGraph()
	cases := []struct {
		text   string
		action string
		actOn  string
		path   string
	}{
		{"save the file as /root/todo.md", "act.save", "desktop.text-editor", "/root/todo.md"},
		{"save the file as /root/hello.sh", "act.save", "desktop.text-editor", "/root/hello.sh"},
		{"save the file", "act.save", "desktop.text-editor", ""},
		{"save as /root/copy.txt", "act.save-as", "desktop.text-editor", "/root/copy.txt"},
	}
	for _, c := range cases {
		res := ResolveLocal(g, c.text)
		if res == nil {
			t.Errorf("%q -> nil", c.text)
			continue
		}
		if res.ActionID != c.action || res.ActOn != c.actOn {
			t.Errorf("%q -> %s actOn=%s, want %s actOn=%s", c.text, res.ActionID, res.ActOn, c.action, c.actOn)
		}
		if p, _ := res.Params["path"].(string); p != c.path {
			t.Errorf("%q -> path %q, want %q", c.text, p, c.path)
		}
	}
}

func TestDesktopFileResolution(t *testing.T) {
	g := SeedGraph()
	// "create a file … on the desktop": a file, in ~/Desktop.
	res := ResolveLocal(g, "create a file called notes.txt on the desktop")
	if res == nil || res.ActionID != "act.create" {
		t.Fatalf("create file -> %+v", res)
	}
	if name, _ := res.Params["name"].(string); name != "notes.txt" {
		t.Errorf("create file name = %q, want notes.txt", name)
	}
	if p, _ := res.Params["path"].(string); p != "~/Desktop" {
		t.Errorf("create file path = %q, want ~/Desktop", p)
	}
	r := &Runner{deps: RunnerDeps{Request: "create a file called notes.txt on the desktop"}}
	if !r.requestCreatesFile(res) {
		t.Error("create a file on the desktop was read as a folder")
	}
	r = &Runner{deps: RunnerDeps{Request: "create a folder called Projects on the desktop"}}
	if r.requestCreatesFile(res) {
		t.Error("create a folder on the desktop was read as a file")
	}
	// "delete the file notes.txt from the desktop": the file in ~/Desktop.
	res = ResolveLocal(g, "delete the file notes.txt from the desktop")
	if res == nil || res.ActionID != "act.delete" {
		t.Fatalf("delete file -> %+v", res)
	}
	if p, _ := res.Params["path"].(string); p != "~/Desktop" {
		t.Errorf("delete path = %q, want ~/Desktop", p)
	}
	if name, _ := res.Params["name"].(string); name != "notes.txt" {
		t.Errorf("delete name = %q, want notes.txt", name)
	}
	if res.ConceptID == "app.notes" {
		t.Errorf("delete notes.txt -> %s: the file name was read as the Notes app", res.ConceptID)
	}
}

func TestScriptRunResolution(t *testing.T) {
	g := SeedGraph()
	res := ResolveLocal(g, "run /root/hello.sh")
	if res == nil || res.ActionID != "act.run" || res.ConceptID != "desktop.terminal" {
		t.Fatalf("run script -> %+v", res)
	}
	if s, _ := res.Params["script"].(string); s != "/root/hello.sh" {
		t.Errorf("script = %q", s)
	}
}

// ---- A fake editor desktop --------------------------------------------------

type fakeEDialog struct {
	id    uint32
	title string
	entry string
}

type fakeEditorDesktop struct {
	t       *testing.T
	draw    *textDrawer
	home    string
	rect    Rect
	title   string
	lines   []string
	focus   bool
	caret   string // "start" | "end"
	dialogs []*fakeEDialog
	nextID  uint32

	typed       []string // texts typed (not into dialogs)
	keys        []string // key strokes ("ctrl+s", "enter", …)
	line        int      // caret: line index
	col         int      // caret: column in that line
	selectedAll bool     // Ctrl+A selected the whole document: typing replaces it
	cmds        []string // Run commands
	synced      []string // RunSync commands
	// saveStyle controls how Ctrl+S behaves on an untitled document: "dialog" opens the Save As dialog.
	dialogFromCtrlS bool
	// failRunSync makes a RunSync of the editor's own command fail.
	onSync func(cmd string) error
}

func newFakeEditorDesktop(t *testing.T, home string) *fakeEditorDesktop {
	return &fakeEditorDesktop{t: t, draw: newTextDrawer(t), home: home,
		rect: Rect{0, 27, 1920, 1080}, title: "Untitled 1 - Mousepad", lines: []string{""}, focus: true, nextID: 60}
}

func (d *fakeEditorDesktop) actuator() *fakeEditorActuator { return &fakeEditorActuator{d: d} }

func (d *fakeEditorDesktop) buffer() string { return strings.Join(d.lines, "\n") }

func (d *fakeEditorDesktop) openWith(path string) {
	d.title = filepath.Base(path) + " - Mousepad"
	if data, err := os.ReadFile(path); err == nil {
		d.lines = strings.Split(string(data), "\n")
	} else {
		d.lines = []string{"", ""}
	}
	if !strings.HasPrefix(d.title, filepath.Base(path)) {
		d.title = path + " - Mousepad"
	}
	d.title = path + " - Mousepad"
	d.line, d.col = 0, 0
	d.caret = "start"
}

func (d *fakeEditorDesktop) openDialog(title string) *fakeEDialog {
	d.nextID++
	dl := &fakeEDialog{id: d.nextID, title: title}
	d.dialogs = append(d.dialogs, dl)
	return dl
}

// render draws the desktop: the editor window, its document text and any
// dialog over it.
func (d *fakeEditorDesktop) screen() image.Image {
	img := image.NewRGBA(image.Rect(0, 0, 1920, 1080))
	white := color.RGBA{0xff, 0xff, 0xff, 0xff}
	black := color.RGBA{0, 0, 0, 0xff}
	gray := color.RGBA{0xef, 0xef, 0xef, 0xff}
	for y := 0; y < 1080; y++ {
		for x := 0; x < 1920; x++ {
			img.SetRGBA(x, y, white)
		}
	}
	wr := d.rect
	for y := wr.Y0; y < wr.Y1; y++ {
		for x := wr.X0; x < wr.X1; x++ {
			img.SetRGBA(x, y, gray)
		}
	}
	// white body below the title bar and menubar
	bodyTop := wr.Y0 + 44
	for y := bodyTop; y < wr.Y1-10; y++ {
		for x := wr.X0 + 4; x < wr.X1-28; x++ {
			img.SetRGBA(x, y, white)
		}
	}
	d.draw.draw(img, wr.X0+20, wr.Y0+16, d.title, black)
	for i, line := range d.lines {
		if strings.TrimSpace(line) == "" {
			continue
		}
		d.draw.draw(img, wr.X0+10, bodyTop+18+i*18, line, black)
	}
	for _, dl := range d.dialogs {
		dr := Rect{500, 250, 1500, 700}
		for y := dr.Y0; y < dr.Y1; y++ {
			for x := dr.X0; x < dr.X1; x++ {
				img.SetRGBA(x, y, color.RGBA{0xfa, 0xfa, 0xfa, 0xff})
			}
		}
		d.draw.draw(img, dr.X0+16, dr.Y0+24, dl.title, black)
		d.draw.draw(img, dr.X0+16, dr.Y0+60, dl.entry, black)
	}
	return img
}

func (d *fakeEditorDesktop) windowsJSON() string {
	type win struct {
		ID           uint32   `json:"id"`
		Title        string   `json:"title"`
		Class        string   `json:"class"`
		Instance     string   `json:"instance"`
		Type         string   `json:"type"`
		X            int      `json:"x"`
		Y            int      `json:"y"`
		Width        int      `json:"width"`
		Height       int      `json:"height"`
		Active       bool     `json:"active"`
		Desktop      int      `json:"desktop"`
		StackRank    int      `json:"stackRank"`
		TransientFor uint32   `json:"transientFor,omitempty"`
		State        []string `json:"state"`
	}
	ws := []win{{ID: 50, Title: d.title, Class: "Org.xfce.mousepad", Instance: "org.xfce.mousepad", Type: "normal",
		X: d.rect.X0, Y: d.rect.Y0, Width: d.rect.W(), Height: d.rect.H(), Active: d.focus && len(d.dialogs) == 0, Desktop: 0, StackRank: 2}}
	for _, dl := range d.dialogs {
		ws = append(ws, win{ID: dl.id, Title: dl.title, Class: "Org.xfce.mousepad", Instance: "org.xfce.mousepad", Type: "dialog",
			X: 500, Y: 250, Width: 1000, Height: 450, Active: true, Desktop: 0, StackRank: 3, TransientFor: 50})
	}
	b, _ := json.Marshal(map[string]any{"desktop": 0, "desktops": 4, "windows": ws})
	return string(b)
}

func (d *fakeEditorDesktop) runner(s *Space, request string) (*Runner, *fakeReporter) {
	rep := &fakeReporter{}
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "t-1", Request: request, Reporter: rep,
		Actuator:   d.actuator(),
		Capture:    func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Windows:    func(ctx context.Context) (string, error) { return d.windowsJSON(), nil },
		Cursor:     func() (image.Point, bool) { return image.Point{1850, 1000}, true },
		NoSentinel: true,
		PollBase:   time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 6 * time.Second,
	})
	return r, rep
}

type fakeEditorActuator struct{ d *fakeEditorDesktop }

func (a *fakeEditorActuator) Click(ctx context.Context, x, y int) error {
	a.d.focus = true
	return nil
}
func (a *fakeEditorActuator) DoubleClick(ctx context.Context, x, y int) error      { return nil }
func (a *fakeEditorActuator) RightClick(ctx context.Context, x, y int) error       { return nil }
func (a *fakeEditorActuator) MoveTo(ctx context.Context, x, y int) error           { return nil }
func (a *fakeEditorActuator) Scroll(ctx context.Context, x, y, amount int) error   { return nil }
func (a *fakeEditorActuator) DragTo(ctx context.Context, x, y, toX, toY int) error { return nil }

func (a *fakeEditorActuator) insertAtCaret(text string) {
	d := a.d
	if d.line < 0 || d.line >= len(d.lines) {
		d.line, d.col = len(d.lines)-1, len(d.lines[len(d.lines)-1])
	}
	if d.line < 0 {
		d.lines = []string{""}
		d.line = 0
	}
	ln := d.lines[d.line]
	if d.col > len(ln) {
		d.col = len(ln)
	}
	parts := strings.Split(text, "\n")
	head := ln[:d.col]
	tail := ln[d.col:]
	d.lines[d.line] = head + parts[0]
	for _, p := range parts[1:] {
		d.lines = append(d.lines, "")
		copy(d.lines[d.line+2:], d.lines[d.line+1:])
		d.lines[d.line+1] = p
		d.line++
	}
	tailLine := d.line
	d.lines[tailLine] += tail
	d.col = len(head) + len(parts[len(parts)-1])
	if !strings.HasPrefix(d.title, "*") {
		d.title = "*" + d.title
	}
}

func (a *fakeEditorActuator) TypeText(ctx context.Context, text string) error {
	d := a.d
	if n := len(d.dialogs); n > 0 {
		d.dialogs[n-1].entry += text
		return nil
	}
	d.typed = append(d.typed, text)
	if d.selectedAll {
		d.lines = []string{""}
		d.line, d.col = 0, 0
		d.selectedAll = false
	}
	a.insertAtCaret(text)
	return nil
}

func (a *fakeEditorActuator) TapKey(ctx context.Context, key string, mods []string) error {
	d := a.d
	k := strings.Join(append(append([]string{}, mods...), key), "+")
	d.keys = append(d.keys, k)
	switch {
	case k == "ctrl+home":
		d.caret = "start"
		d.line, d.col = 0, 0
		d.selectedAll = false
	case k == "ctrl+end":
		d.caret = "end"
		d.line = len(d.lines) - 1
		d.col = len(d.lines[d.line])
		d.selectedAll = false
	case k == "ctrl+a":
		if n := len(d.dialogs); n > 0 {
			d.dialogs[n-1].entry = ""
		} else {
			d.selectedAll = true
		}
	case k == "ctrl+shift+s", (k == "ctrl+s" && len(d.dialogs) == 0 && (d.dialogFromCtrlS || !strings.Contains(d.title, "/"))):
		if len(d.dialogs) == 0 {
			d.openDialog("Save As")
		}
	case k == "ctrl+s":
		if len(d.dialogs) == 0 {
			if p := editorTitlePath(d.title); p != "" {
				_ = os.WriteFile(p, []byte(d.buffer()), 0o644)
				d.title = strings.TrimPrefix(d.title, "*")
				d.title = p + " - Mousepad"
			} else {
				d.openDialog("Save As")
			}
		}
	case k == "enter":
		if n := len(d.dialogs); n > 0 {
			dl := d.dialogs[n-1]
			path := strings.TrimSpace(dl.entry)
			if path != "" {
				_ = os.WriteFile(path, []byte(d.buffer()), 0o644)
				d.title = path + " - Mousepad"
				d.dialogs = d.dialogs[:n-1]
			}
		} else {
			d.selectedAll = false
			a.insertAtCaret("\n")
		}
	}
	return nil
}

func (a *fakeEditorActuator) Run(ctx context.Context, command string) error {
	a.d.cmds = append(a.d.cmds, command)
	// "mousepad '/path'": the editor opens the file (in a new tab of the same window).
	if fields := strings.Fields(command); len(fields) >= 2 && strings.Contains(fields[0], "mousepad") {
		path := shellUnquote(fields[len(fields)-1])
		if data, err := os.ReadFile(path); err == nil {
			a.d.lines = strings.Split(string(data), "\n")
			a.d.title = path + " - Mousepad"
			a.d.line, a.d.col = 0, 0
		}
	}
	return nil
}

func (a *fakeEditorActuator) RunSync(ctx context.Context, command string) error {
	a.d.synced = append(a.d.synced, command)
	if a.d.onSync != nil {
		return a.d.onSync(command)
	}
	if strings.Contains(command, "wmctrl") {
		a.d.focus = true
	}
	return nil
}

// ---- The editor's side ------------------------------------------------------

func TestEditorTypeMultiLine(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeEditorDesktop(t, home)
	r, _ := d.runner(s, "type: line one\nline two")
	// An editor window is open and focused: the text goes into it.
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if r.Episode().Outcome != "completed" {
		t.Fatalf("outcome = %s: %s", r.Episode().Outcome, r.Episode().Summary)
	}
	if got := d.buffer(); got != "line one\nline two" {
		t.Errorf("document = %q, want both lines typed", got)
	}
	if d.keys[0] != "ctrl+home" {
		t.Errorf("first key = %q, want ctrl+home (the caret at the start)", d.keys[0])
	}
	// Between the two lines Enter was pressed.
	if len(d.typed) != 2 || d.typed[0] != "line one" || d.typed[1] != "line two" {
		t.Errorf("typed = %q, want each line separately", d.typed)
	}
}

func TestEditorTypeAfterOpenWithSubject(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeEditorDesktop(t, home)
	r, _ := d.runner(s, "type text editor: buy milk\ncall mom\nfinish report")
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if r.Episode().Outcome != "completed" {
		t.Fatalf("outcome = %s: %s", r.Episode().Outcome, r.Episode().Summary)
	}
	if got := d.buffer(); got != "buy milk\ncall mom\nfinish report" {
		t.Errorf("document = %q", got)
	}
}

func TestEditorOpenFileByPath(t *testing.T) {
	home := shortTempDir(t)
	file := filepath.Join(home, "shopping.txt")
	if err := os.WriteFile(file, []byte("shopping list\napples\nbananas\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeEditorDesktop(t, home)
	r, _ := d.runner(s, "open "+file+" in a text editor")
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if r.Episode().Outcome != "completed" {
		t.Fatalf("outcome = %s: %s", r.Episode().Outcome, r.Episode().Summary)
	}
	if len(d.cmds) == 0 || !strings.Contains(strings.Join(d.cmds, " "), file) {
		t.Errorf("editor command = %v, want it to name %s", d.cmds, file)
	}
	if !strings.Contains(d.title, "shopping.txt") {
		t.Errorf("window title = %q", d.title)
	}
	// A second request for the same file finds it already open: no second editor command.
	before := len(d.cmds)
	r2, _ := d.runner(s, "open "+file+" in a text editor")
	if err := r2.Run(context.Background()); err != nil {
		t.Fatalf("run 2: %v", err)
	}
	if r2.Episode().Outcome != "completed" {
		t.Fatalf("second open outcome = %s: %s", r2.Episode().Outcome, r2.Episode().Summary)
	}
	if len(d.cmds) != before {
		t.Errorf("the editor was started again for an already open file: %v", d.cmds[before:])
	}
}

func TestEditorSaveAsThroughDialog(t *testing.T) {
	home := shortTempDir(t)
	target := filepath.Join(home, "todo.md")
	s := newTestSpace(t)
	d := newFakeEditorDesktop(t, home)
	d.lines = []string{"buy milk", "call mom", "finish report"}
	d.title = "*Untitled 1 - Mousepad"
	r, _ := d.runner(s, "save the file as "+target)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if r.Episode().Outcome != "completed" {
		t.Fatalf("outcome = %s: %s", r.Episode().Outcome, r.Episode().Summary)
	}
	// Ctrl+Shift+S opened the Save As dialog, the Name field was cleared key
	// by key (Backspace — Ctrl+A does not always select the existing name in
	// the chooser), the path was typed, Enter saved.
	joined := strings.Join(d.keys, " ")
	for _, want := range []string{"ctrl+shift+s", "backspace", "enter"} {
		if !strings.Contains(joined, want) {
			t.Errorf("keys = %v, want %s", d.keys, want)
		}
	}
	data, err := os.ReadFile(target)
	if err != nil {
		t.Fatalf("file not saved: %v", err)
	}
	if got := string(data); got != "buy milk\ncall mom\nfinish report" {
		t.Errorf("saved file = %q", got)
	}
	if len(d.dialogs) != 0 {
		t.Errorf("save dialog still open: %+v", d.dialogs)
	}
}

func TestEditorSaveInPlace(t *testing.T) {
	home := shortTempDir(t)
	target := filepath.Join(home, "todo.txt")
	if err := os.WriteFile(target, []byte("one\ntwo\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeEditorDesktop(t, home)
	d.openWith(target)
	d.lines = []string{"one", "two", "three"}
	d.title = "*" + target + " - Mousepad"
	r, _ := d.runner(s, "save the file")
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if r.Episode().Outcome != "completed" {
		t.Fatalf("outcome = %s: %s", r.Episode().Outcome, r.Episode().Summary)
	}
	if !strings.Contains(strings.Join(d.keys, " "), "ctrl+s") {
		t.Errorf("keys = %v, want ctrl+s", d.keys)
	}
	if len(d.dialogs) != 0 {
		t.Errorf("Ctrl+S on a file with a path must not open a dialog: %+v", d.dialogs)
	}
	data, err := os.ReadFile(target)
	if err != nil {
		t.Fatal(err)
	}
	if got := string(data); got != "one\ntwo\nthree" {
		t.Errorf("file after save = %q", got)
	}
}

func TestEditorGoToEndAndAddLine(t *testing.T) {
	home := shortTempDir(t)
	target := filepath.Join(home, "todo.txt")
	if err := os.WriteFile(target, []byte("one\ntwo\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeEditorDesktop(t, home)
	d.openWith(target)
	r, _ := d.runner(s, "go to the end and add a new line: three")
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if r.Episode().Outcome != "completed" {
		t.Fatalf("outcome = %s: %s", r.Episode().Outcome, r.Episode().Summary)
	}
	joined := strings.Join(d.keys, " ")
	if !strings.Contains(joined, "ctrl+end") {
		t.Errorf("keys = %v, want ctrl+end", d.keys)
	}
	// The file ends with a newline (the caret is already on the empty last
	// line), so "add a new line" types the text without another Enter.
	if strings.Contains(joined, "enter") {
		t.Errorf("keys = %v: an empty line was added to a file already ending in a newline", d.keys)
	}
	if got := d.buffer(); got != "one\ntwo\nthree" {
		t.Errorf("document = %q, want the new line three at the end", got)
	}
}

func TestEditorAddLineWithoutTrailingNewline(t *testing.T) {
	home := shortTempDir(t)
	target := filepath.Join(home, "todo.txt")
	if err := os.WriteFile(target, []byte("one\ntwo"), 0o644); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeEditorDesktop(t, home)
	d.openWith(target)
	r, _ := d.runner(s, "add a new line: three")
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if r.Episode().Outcome != "completed" {
		t.Fatalf("outcome = %s: %s", r.Episode().Outcome, r.Episode().Summary)
	}
	if !strings.Contains(strings.Join(d.keys, " "), "enter") {
		t.Errorf("keys = %v, want Enter (the last line had no newline)", d.keys)
	}
	if got := d.buffer(); got != "one\ntwo\nthree" {
		t.Errorf("document = %q", got)
	}
}

func TestScriptStepRunsScript(t *testing.T) {
	home := shortTempDir(t)
	script := filepath.Join(home, "hello.sh")
	if err := os.WriteFile(script, []byte("#!/bin/sh\necho hello from the script\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	// A script that is not executable runs through the interpreter its #! line names.
	if got := scriptRunCommand(script); got != "/bin/sh "+shellQuote(script) {
		t.Errorf("scriptRunCommand = %q", got)
	}
	s := newTestSpace(t)
	d := newFakeEditorDesktop(t, home)
	// No terminal on screen: the command runs on the host (RunSync).
	ran := ""
	d.onSync = func(cmd string) error {
		if strings.Contains(cmd, "wmctrl") {
			d.focus = true
			return nil
		}
		ran = cmd
		return nil
	}
	// No window manager snapshot: the visible terminal path is skipped and
	// the script runs on the host.
	r := NewRunner(RunnerDeps{
		Space: s, TaskID: "t-1", Request: "run " + script, Reporter: &fakeReporter{},
		Actuator:   d.actuator(),
		Capture:    func(ctx context.Context) (image.Image, error) { return d.screen(), nil },
		Cursor:     func() (image.Point, bool) { return image.Point{1850, 1000}, true },
		NoSentinel: true,
		PollBase:   time.Millisecond, PollMax: 5 * time.Millisecond, RetryDelay: time.Millisecond,
		MaxTime: 6 * time.Second,
	})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if r.Episode().Outcome != "completed" {
		t.Fatalf("outcome = %s: %s", r.Episode().Outcome, r.Episode().Summary)
	}
	if !strings.Contains(ran, "hello.sh") || !strings.Contains(ran, "sh") {
		t.Errorf("script command = %q, want it run with sh", ran)
	}
}

func TestEditorTypeNotIntoUnfocusedEditor(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeEditorDesktop(t, home)
	d.focus = false
	// "type: …" names no editor and the editor has no focus: the generic
	// typing path handles it, not the editor step (nothing typed here).
	r := NewRunner(RunnerDeps{Space: s, Request: "type: hello"})
	res := ResolveLocal(s.graph, "type: hello")
	if res == nil || res.ConceptID != "display" {
		t.Fatalf("resolution = %+v", res)
	}
	if did, _ := r.editorStep(context.Background(), res); did {
		t.Error("editorStep took a subject-less type request with an unfocused editor")
	}
}

func TestEditorTitlePath(t *testing.T) {
	cases := map[string]string{
		"/root/todo.txt - Mousepad":     "/root/todo.txt",
		"*/root/todo.md - Mousepad":     "/root/todo.md",
		"Untitled 1 - Mousepad":         "",
		"Mousepad":                      "",
		"~/notes.txt - Mousepad":        filepath.Clean(os.Getenv("HOME")) + "/notes.txt",
		"/root/a.txt (modified) - Kate": "/root/a.txt",
	}
	for title, want := range cases {
		if got := editorTitlePath(title); got != want {
			t.Errorf("editorTitlePath(%q) = %q, want %q", title, got, want)
		}
	}
	if !editorTitleModified("*/root/todo.md - Mousepad") || editorTitleModified("/root/todo.md - Mousepad") {
		t.Error("editorTitleModified wrong")
	}
}

func TestEditorInkChangedIgnoresCursor(t *testing.T) {
	white := color.RGBA{255, 255, 255, 255}
	mk := func(marks func(img *image.RGBA)) *Observation {
		img := image.NewRGBA(image.Rect(0, 0, 400, 300))
		for y := 0; y < 300; y++ {
			for x := 0; x < 400; x++ {
				img.SetRGBA(x, y, white)
			}
		}
		marks(img)
		return NewObservation(1, img, nil)
	}
	band := Rect{0, 40, 400, 290}
	// A single caret-like mark at the cursor must not count as typing.
	a := mk(func(img *image.RGBA) {})
	b := mk(func(img *image.RGBA) {
		for y := 150; y < 175; y++ {
			for x := 150; x < 155; x++ {
				img.SetRGBA(x, y, color.RGBA{0, 0, 0, 255})
			}
		}
	})
	if got := editorInkChanged(a, b, band, image.Point{152, 162}, true); got != 0 {
		t.Errorf("cursor-only change counted %d samples, want 0", got)
	}
	// A line of text in the document does count.
	c := mk(func(img *image.RGBA) {
		for y := 80; y < 95; y++ {
			for x := 20; x < 200; x += 2 {
				img.SetRGBA(x, y, color.RGBA{0, 0, 0, 255})
			}
		}
	})
	if got := editorInkChanged(a, c, band, image.Point{1850, 1000}, true); got < 30 {
		t.Errorf("text change counted %d samples, want >= 30", got)
	}
}

func TestDesktopCreateFileOnDesktopStep(t *testing.T) {
	home := shortTempDir(t)
	desk := filepath.Join(home, "Desktop")
	if err := os.MkdirAll(desk, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	// No file manager, no terminal: the file is made on disk in ~/Desktop.
	d := newFakeFSDesktop(t, home)
	r, _ := d.runner(s, "create a file called notes.txt on the desktop", false)
	res := ResolveLocal(s.graph, "create a file called notes.txt on the desktop")
	res.Params["path"] = desk // the test's home, not /root
	if did, err := r.editorStep(context.Background(), res); did && err != nil {
		t.Fatalf("editorStep handled a create: %v", err)
	}
	if did, err := r.filesystemStep(context.Background(), res); !did {
		t.Fatal("filesystemStep did not take the create-file request")
	} else if err != nil {
		t.Fatalf("create file: %v", err)
	}
	st, err := os.Stat(filepath.Join(desk, "notes.txt"))
	if err != nil || st.IsDir() {
		t.Errorf("notes.txt was not made as a file: %v", err)
	}
	// Deleting it again names ~/Desktop/notes.txt.
	res = ResolveLocal(s.graph, "delete the file notes.txt from the desktop")
	res.Params["path"] = desk
	r2, _ := d.runner(s, "delete the file notes.txt from the desktop", false)
	if did, err := r2.filesystemStep(context.Background(), res); !did {
		t.Fatal("filesystemStep did not take the delete request")
	} else if err != nil {
		t.Fatalf("delete: %v", err)
	}
	if _, err := os.Stat(filepath.Join(desk, "notes.txt")); !os.IsNotExist(err) {
		t.Errorf("notes.txt still there after delete: %v", err)
	}
}

func TestWriteTextToFile(t *testing.T) {
	g := SeedGraph()
	res := ResolveLocal(g, "write the text hello world into /root/hello.txt")
	if res == nil {
		t.Fatal("write the text … into … -> nil")
	}
	if res.ActionID != "act.save" {
		t.Errorf("action = %s, want act.save", res.ActionID)
	}
	if got, _ := res.Params["text"].(string); got != "hello world" {
		t.Errorf("text = %q, want hello world", got)
	}
	if got, _ := res.Params["path"].(string); got != "/root/hello.txt" {
		t.Errorf("path = %q", got)
	}
	if wt, _ := res.Params["writeText"].(bool); !wt {
		t.Error("writeText param missing")
	}
	// Text after a colon is still typed, not written into a file.
	if r := ResolveLocal(g, "write this text: a\nb"); r == nil || r.ActionID != "act.type" {
		t.Errorf("write this text: -> %+v, want act.type", r)
	}
	if r := ResolveLocal(g, "save the file as /root/x.txt"); r == nil || r.ActionID != "act.save" || r.Params["writeText"] != nil {
		t.Errorf("save the file as -> %+v", r)
	}

	home := shortTempDir(t)
	target := filepath.Join(home, "hello.txt")
	s := newTestSpace(t)
	d := newFakeEditorDesktop(t, home)
	r, _ := d.runner(s, "write the text hello world into "+target)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if r.Episode().Outcome != "completed" {
		t.Fatalf("outcome = %s: %s", r.Episode().Outcome, r.Episode().Summary)
	}
	data, err := os.ReadFile(target)
	if err != nil {
		t.Fatalf("file not written: %v", err)
	}
	if got := strings.TrimSpace(string(data)); got != "hello world" {
		t.Errorf("file = %q, want hello world", got)
	}
}

func TestTypeWordsResolutionPreservesText(t *testing.T) {
	g := SeedGraph()
	// "world" is not folded to "word" and no concept is taken as the target.
	if res := ResolveLocal(g, "type hello world in the text editor"); res == nil || res.Params["text"] != "hello world" || res.ConceptID != "desktop.text-editor" {
		t.Errorf("type hello world in the text editor -> %+v", res)
	}
	// After "open the text editor" the bare request gets the editor and keeps the text.
	eff, ok := CompleteFollowup(g, "type hello world", "open the text editor")
	if !ok {
		t.Fatal("followup not completed")
	}
	res := ResolveLocal(g, eff)
	if res == nil || res.ConceptID != "desktop.text-editor" || res.Params["text"] != "hello world" {
		t.Errorf("followup %q -> %+v", eff, res)
	}
}

func TestEditorWriteTextReplacesDocument(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeEditorDesktop(t, home)
	d.lines = []string{"old notes", "more old notes"}
	d.title = "*Untitled 1 - Mousepad"
	r, _ := d.runner(s, "write this text: buy milk\ncall mom")
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if r.Episode().Outcome != "completed" {
		t.Fatalf("outcome = %s: %s", r.Episode().Outcome, r.Episode().Summary)
	}
	if !strings.Contains(strings.Join(d.keys, " "), "ctrl+a") {
		t.Errorf("keys = %v, want ctrl+a (write this text replaces the document)", d.keys)
	}
	if got := d.buffer(); got != "buy milk\ncall mom" {
		t.Errorf("document = %q, want only the text written", got)
	}
}
