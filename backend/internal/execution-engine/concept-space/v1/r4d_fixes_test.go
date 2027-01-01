package conceptspace

import (
	"context"
	"image"
	"image/color"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- 1. Background change with the desktop covered ---------------------------

// Changing the background's color while a window covers the desktop minimizes
// the covering window first, then sets the color and verifies it on the
// desktop's own pixels (never on a setting readback with the desktop hidden),
// and shows the window again when done.
func TestR4dBackgroundCoveredMinimizesWindowsAndVerifies(t *testing.T) {
	t.Setenv("XDG_CURRENT_DESKTOP", "")
	t.Setenv("DESKTOP_SESSION", "")
	t.Setenv("XDG_SESSION_DESKTOP", "")
	s := newTestSpace(t)
	oldBg := color.RGBA{0x20, 0x30, 0x40, 255}
	newBg := color.RGBA{0xe0, 0x20, 0x20, 255}
	covered := func(bg color.RGBA) image.Image {
		sc := newSynthScreen(1920, 1080).withPanel()
		fill(sc.img, Rect{0, 27, 1920, 1080}, bg)
		fill(sc.img, Rect{0, 27, 1920, 1040}, color.RGBA{0x30, 0x30, 0x30, 255})
		return sc.img
	}
	uncovered := func(bg color.RGBA) image.Image {
		sc := newSynthScreen(1920, 1080).withPanel()
		fill(sc.img, Rect{0, 27, 1920, 1080}, bg)
		return sc.img
	}
	act := &fakeActuator{}
	rep := &fakeReporter{}
	ran := func(sub string) bool {
		for _, c := range act.commands {
			if strings.Contains(c, sub) {
				return true
			}
		}
		return false
	}
	windows := func(ctx context.Context) (string, error) {
		if ran("windowminimize 7") {
			return `{"windows":[{"id":7,"title":"Terminal","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"minimized":true}]}`, nil
		}
		return `{"windows":[{"id":7,"title":"Terminal","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":true}]}`, nil
	}
	capture := func(ctx context.Context) (image.Image, error) {
		changed := ran("xconf-query") || ran("xfconf-query") || ran("xsetroot")
		if !changed {
			return covered(oldBg), nil
		}
		if ran("windowminimize 7") {
			return uncovered(newBg), nil
		}
		return covered(newBg), nil
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "bg-covered", Request: "change background to red", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: capture, Windows: windows,
		PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 18 * time.Second})
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("change background to red (covered): %v", err)
	}
	if rep.status != executionengine.StatusCompleted {
		t.Fatalf("status = %q (%q), want completed", rep.status, rep.detail)
	}
	if !ran("windowminimize 7") {
		t.Fatalf("commands = %v, want the covering window minimized first", act.commands)
	}
	// The minimize ran before the background command.
	minAt, bgAt := -1, -1
	for i, c := range act.commands {
		if minAt < 0 && strings.Contains(c, "windowminimize 7") {
			minAt = i
		}
		if bgAt < 0 && (strings.Contains(c, "xfconf-query") || strings.Contains(c, "xsetroot")) {
			bgAt = i
		}
	}
	if minAt < 0 || bgAt < 0 || minAt > bgAt {
		t.Fatalf("commands = %v, want the minimize (%d) before the background command (%d)", act.commands, minAt, bgAt)
	}
	if !ran("wmctrl -i -a 0x7") {
		t.Fatalf("commands = %v, want the minimized window shown again when done", act.commands)
	}
	met := false
	for _, e := range r.Episode().Expectations {
		if e.Relation == "color-changed" && e.Status == "met" {
			met = true
		}
	}
	if !met {
		t.Fatalf("expectations = %+v, want color-changed met on the pixels", r.Episode().Expectations)
	}
}

// ---- 2/3/6. Desktop folder: human flow, delete by desktop name, mkdir -p -----

func TestR4dCreateFolderOnDesktopUsesVisibleFileManager(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	desk := filepath.Join(home, "Desktop")
	if err := os.MkdirAll(desk, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	r, rep := d.runner(s, "create new dir on desktop named foo", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if st, err := os.Stat(filepath.Join(desk, "foo")); err != nil || !st.IsDir() {
		t.Fatalf("foo was not made in %s: %v", desk, err)
	}
	if d.fm == nil {
		t.Fatalf("the folder was made invisibly on disk: no file manager window was opened")
	}
	if !strings.Contains(strings.Join(d.keys, ","), "ctrl+shift+n") {
		t.Fatalf("keys = %v, want Ctrl+Shift+N (the visible new-folder flow)", d.keys)
	}
}

func TestR4dCreateFolderMaximallyEffectiveStaysHidden(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	desk := filepath.Join(home, "Desktop")
	if err := os.MkdirAll(desk, 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	r, rep := d.runner(s, "create new dir on desktop named bar maximally effectively", false)
	r.deps.BehindTheScenes = behindTheScenes(r.deps.Request)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if st, err := os.Stat(filepath.Join(desk, "bar")); err != nil || !st.IsDir() {
		t.Fatalf("bar was not made in %s: %v", desk, err)
	}
	if d.fm != nil {
		t.Fatalf("maximally effectively must keep the hidden path: a file manager window was opened")
	}
}

func TestR4dDeleteFooDirFindsDesktopFolder(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	desk := filepath.Join(home, "Desktop")
	if err := os.MkdirAll(filepath.Join(desk, "foo"), 0o755); err != nil {
		t.Fatal(err)
	}
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	r, rep := d.runner(s, "delete foo dir", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if _, err := os.Stat(filepath.Join(desk, "foo")); err == nil {
		t.Fatalf("the desktop folder foo is still there")
	}
	if d.fm == nil {
		t.Fatalf("the delete was done invisibly on disk: no file manager window was opened")
	}
}

func TestR4dDeleteNameStripsKindWord(t *testing.T) {
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "delete foo dir"})
	if got := r.deleteName(nil); got != "foo" {
		t.Errorf("deleteName(delete foo dir) = %q, want foo", got)
	}
	r2 := NewRunner(RunnerDeps{Space: s, Request: "remove the folder bar"})
	if got := r2.deleteName(nil); got != "bar" {
		t.Errorf("deleteName(remove the folder bar) = %q, want bar", got)
	}
	if got := stripTrailingKindWord("dir"); got != "dir" {
		t.Errorf("stripTrailingKindWord(dir) = %q, want dir", got)
	}
}

func TestR4dCreateIntermediateDirs(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	target := filepath.Join(shortTempDir(t), "a", "b")
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openFileManager(home)
	r, rep := d.runner(s, "create dir wasssup in "+target, false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	if st, err := os.Stat(filepath.Join(target, "wasssup")); err != nil || !st.IsDir() {
		t.Fatalf("wasssup was not made in %s (intermediate dirs missing): %v (%s)", target, err, rep.detail)
	}
	if !isSystemDir("/etc/foo") || isSystemDir(target) {
		t.Fatalf("isSystemDir wrong: /etc/foo=%v target=%v", isSystemDir("/etc/foo"), isSystemDir(target))
	}
}

// ---- 4. Navigation arrows ----------------------------------------------------

func TestR4dMenuArrowParsing(t *testing.T) {
	for _, text := range []string{
		"open applications menu->settings",
		"open applications menu -> settings",
		"open applications menu → settings",
		"open applications menu > settings",
		"open applications menu then settings",
	} {
		cl := Clauses(text)
		if len(cl) != 2 || cl[0] != "open applications menu" || cl[1] != "settings" {
			t.Errorf("Clauses(%q) = %q, want [open applications menu, settings]", text, cl)
		}
	}
	// A shell redirection is not navigation.
	if cl := Clauses("run echo hi > /root/x"); len(cl) != 1 {
		t.Errorf("Clauses(run echo hi > /root/x) = %q, want one clause", cl)
	}
	if got := splitNavigationArrows("echo hi > /root/x"); got != "echo hi > /root/x" {
		t.Errorf("splitNavigationArrows redirected command = %q", got)
	}
}

// ---- 5. Install flows: docker is a program, not a guessed package ------------

func TestR4dInstallDockerResolvesToProgram(t *testing.T) {
	g := SeedGraph()
	res := ResolveLocal(g, "install docker")
	if res == nil || res.ActionID != "act.install" {
		t.Fatalf("install docker → %+v", res)
	}
	if res.ActOn != "app.docker" {
		t.Fatalf("install docker → actOn %s, want app.docker (not the container kind %s)", res.ActOn, res.ActOn)
	}
	if c, _ := g.Get("app.docker"); c == nil || c.Name != "Docker" {
		t.Fatalf("app.docker = %+v", c)
	}
	// "docker container" is still the container.
	if r2 := ResolveLocal(g, "list docker containers"); r2 == nil || r2.ActOn != "docker.container" {
		t.Fatalf("list docker containers → %+v", r2)
	}
}

func TestR4dGenericInstallGuessIsNotRun(t *testing.T) {
	if !genericInstallGuess("{installer} install -y {name}") {
		t.Fatal("the generic name guess was not recognized")
	}
	if genericInstallGuess("{installer} install -y --no-install-recommends chromium") {
		t.Fatal("a specific package install was taken for the generic guess")
	}
	if genericInstallGuess("{installer} install -y neovim") {
		t.Fatal("neovim's known install was taken for the generic guess")
	}
	// Docker's known commands include the binary `docker` (not an install):
	// installWays must not offer the package guess for app.docker.
	s := newTestSpace(t)
	r := NewRunner(RunnerDeps{Space: s, Request: "install docker"})
	res := ResolveLocal(s.graph, "install docker")
	ways, _ := r.installWays(res.ActOn, res)
	for _, w := range ways {
		if genericInstallGuess(w) {
			t.Fatalf("installWays(app.docker) offered the generic guess %q", w)
		}
	}
}

func TestR4dDocumentedInstallCommandsReadFromDocs(t *testing.T) {
	page := `<html><body><h1>Install Docker Engine</h1><pre><code>$ curl -fsSL https://get.docker.com -o get-docker.sh
$ sudo sh get-docker.sh</code></pre></body></html>`
	cmds := installCommandsFromPage(page)
	if len(cmds) < 2 {
		t.Fatalf("installCommandsFromPage = %q, want the documented steps", cmds)
	}
	joined := strings.Join(cmds, " | ")
	if !strings.Contains(joined, "get.docker.com") {
		t.Fatalf("commands = %q, want the get.docker.com script", cmds)
	}
	// A docs link on the official site is found (Documentation / Get Started).
	raw := `<a href="/docs/">Docs</a> <a href="/get-started/">Get Started</a> <a href="/pricing">Pricing</a>`
	if !strings.Contains(raw, "/docs/") {
		t.Fatal("fixture")
	}
	if !reHTMLLink.MatchString(raw) {
		t.Fatal("link regex did not match the docs anchor")
	}
}

// ---- 7. Chrome / Chromium AI policies ----------------------------------------

func TestR4dChromiumPoliciesDisableOnDeviceAI(t *testing.T) {
	s := newTestSpace(t)
	for _, id := range []string{"app.chromium", "app.google-chrome"} {
		found := false
		for _, e := range s.graph.Out(id, RelDoneBy) {
			if e.MetaString("action") != "act.protect-privacy" {
				continue
			}
			found = true
			content := e.MetaString("content")
			for _, key := range []string{
				`"GenAiDefaultSettings":2`,
				`"GeminiSettings":1`,
				`"AIModeSettings":1`,
				`"DevToolsGenAiSettings":2`,
				`"OptimizationGuideModelDownloading":2`,
				`"HelpMeWriteSettings":2`,
			} {
				if !strings.Contains(content, key) {
					t.Errorf("%s policy misses %s", id, key)
				}
			}
			cmd := e.MetaString("cmd")
			if !strings.Contains(cmd, "/etc/opt/chrome/policies/managed") {
				t.Errorf("%s policy command %q does not write Chrome's managed policy dir", id, cmd)
			}
		}
		if !found {
			t.Errorf("%s has no protect-privacy way", id)
		}
	}
	// The policy file reads back from disk.
	dir := t.TempDir()
	f := filepath.Join(dir, "thunderhead-privacy.json")
	if err := os.WriteFile(f, []byte(chromiumPrivacyPolicies), 0o644); err != nil {
		t.Fatal(err)
	}
	if got, ok := policyWritten("install -m 644 " + f + " /etc/opt/chrome/policies/managed/thunderhead-privacy.json"); !ok || got != f {
		t.Errorf("policyWritten = %q (%v), want %q", got, ok, f)
	}
}

// ---- 8. Minimized window on another workspace ---------------------------------

func TestR4dShowMinimizedBringsBackWindowOnOtherWorkspace(t *testing.T) {
	s := newTestSpace(t)
	act := &fakeActuator{}
	rep := &fakeReporter{}
	restored := false
	windows := func(ctx context.Context) (string, error) {
		for _, c := range act.commands {
			if strings.Contains(c, "wmctrl -i -a 0x9") || strings.Contains(c, "windowactivate 9") {
				restored = true
			}
		}
		if restored {
			return `{"windows":[{"id":9,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","desktop":0,"x":100,"y":100,"width":800,"height":600,"active":true}],"desktop":0,"desktops":2}`, nil
		}
		return `{"windows":[{"id":9,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","desktop":0,"visible":false,"state":["_NET_WM_STATE_HIDDEN"],"x":100,"y":100,"width":800,"height":600}],"desktop":1,"desktops":2}`, nil
	}
	img := newSynthScreen(1920, 1080).withPanel().img
	r := NewRunner(RunnerDeps{Space: s, TaskID: "open-ff", Request: "open firefox", Reporter: rep, Actuator: act, NoSentinel: true,
		Capture: func(ctx context.Context) (image.Image, error) { return img, nil }, Windows: windows,
		PollBase: time.Millisecond, PollMax: 4 * time.Millisecond, RetryDelay: time.Millisecond, MaxTime: 6 * time.Second})
	// The minimized window on workspace 1 (desktop 0) while workspace 2
	// (desktop 1) is current: showMinimized brings it back by id.
	if shown, via := r.showMinimized(context.Background(), "app.firefox", "Firefox"); !shown {
		t.Fatalf("showMinimized = false (%s), want the window brought back from workspace 1", via)
	}
	if !restored {
		t.Fatalf("commands = %v, want wmctrl -i -a 0x9 / xdotool windowactivate 9", act.commands)
	}
}

// ---- 9. Programs used as verbs -------------------------------------------------

func TestR4dTerminalVerbPrograms(t *testing.T) {
	g := SeedGraph()
	for _, c := range []struct{ text, want string }{
		{"ping 9.9.9.9", "ping -c 4 9.9.9.9"},
		{"grep asdf", "grep asdf"},
		{"git status", "git status"},
		{"df -h", "df -h"},
		{"kill 1234", "kill 1234"},
	} {
		if got := verbCommandLine(c.text); got != c.want {
			t.Errorf("verbCommandLine(%q) = %q, want %q", c.text, got, c.want)
		}
	}
	if got := verbCommandLine("open firefox"); got != "" {
		t.Errorf("verbCommandLine(open firefox) = %q, want empty", got)
	}
	// The compound request splits into opening the terminal and the verb
	// clause (never "open ping 9.9.9.9").
	for _, req := range []string{"open terminal and ping 9.9.9.9", "open terminal and grep asdf"} {
		cl := Clauses(req)
		if len(cl) != 2 {
			t.Fatalf("Clauses(%q) = %q, want two clauses", req, cl)
		}
		if strings.HasPrefix(cl[1], "open ") {
			t.Fatalf("Clauses(%q) = %q: the verb clause got the open verb", req, cl)
		}
		if got := verbCommandLine(cl[1]); got == "" {
			t.Fatalf("verbCommandLine(%q) = empty", cl[1])
		}
	}
	// Trace the run on the fake desktop (a terminal is the context): the
	// command is typed in the terminal.
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "ping 9.9.9.9", true)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	joined := strings.Join(d.typed, " | ")
	if !strings.Contains(joined, "ping") || !strings.Contains(joined, "9.9.9.9") || !strings.Contains(joined, "-c 4") {
		t.Fatalf("typed = %q, want ping -c 4 9.9.9.9 in the terminal", d.typed)
	}
	_ = g
}

// ---- 10. Fuzzy concept words ---------------------------------------------------

func TestR4dFuzzyConceptWords(t *testing.T) {
	g := SeedGraph()
	if res := ResolveLocal(g, "select worksp 1"); res == nil || res.ActionID != "act.switch-workspace" {
		t.Errorf("select worksp 1 → %+v, want act.switch-workspace", res)
	}
	if res := ResolveLocal(g, "open term"); res == nil || res.ConceptID != "desktop.terminal" || res.ActionID != "act.open" {
		t.Errorf("open term → %+v, want desktop.terminal act.open", res)
	}
	if res := ResolveLocal(g, "change backgrnd to blue"); res == nil || res.Params["value"] != "color.blue" || res.ActionID != "act.set" {
		t.Errorf("change backgrnd to blue → %+v", res)
	}
	// Short words and file names are not touched.
	if got := fuzzyExpandRequest(g, "create dir foo on the desktop"); strings.Contains(got, "foot") || !strings.Contains(got, "foo") {
		t.Errorf("fuzzyExpandRequest changed a short name: %q", got)
	}
}

// ---- 11. Updating packages in a visible terminal -------------------------------

func TestR4dUpdatePackagesOpensVisibleTerminal(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	r, rep := d.runner(s, "update packages", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	joined := strings.Join(d.typed, " | ")
	if !strings.Contains(joined, "apt-get update") {
		t.Fatalf("typed = %q, want apt-get update typed in the visible terminal", d.typed)
	}
	if d.term == nil {
		t.Fatalf("no terminal window was opened for the package update")
	}
	// Asked to work behind the scenes: no visible terminal is required.
	if !behindTheScenes("update packages maximally effectively") {
		t.Fatal("behindTheScenes(maximally effectively) = false")
	}
	if behindTheScenes("update packages") {
		t.Fatal("behindTheScenes(update packages) = true")
	}
}

// A syntax-highlighted docs block (Chromium/Hugo "chroma": one span per line
// and per token) is read as its commands, not split per token.
func TestR4dHighlightedDocsBlockCommands(t *testing.T) {
	page := `<div class=highlight><pre class=chroma><code><span class=line><span class=cl><span class=gp>$</span> sudo apt-get update</span></span>
<span class=line><span class=cl><span class=gp>$</span> curl -fsSL https://get.docker.com -o get-docker.sh</span></span>
<span class=line><span class=cl><span class=gp>$</span> sudo sh get-docker.sh</span></span></code></pre></div>`
	cmds := installCommandsFromPage(page)
	joined := strings.Join(cmds, " | ")
	if !strings.Contains(joined, "get.docker.com") || !strings.Contains(joined, "sh get-docker.sh") {
		t.Fatalf("installCommandsFromPage(highlighted) = %q", cmds)
	}
	if got := chooseDocumentedInstall(cmds, "Docker"); got != "curl -fsSL https://get.docker.com | sh" {
		t.Fatalf("chooseDocumentedInstall = %q, want the documented convenience script", got)
	}
}
