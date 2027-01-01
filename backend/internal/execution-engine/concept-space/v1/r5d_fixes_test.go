package conceptspace

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- 1. install docker: the docs' multi-step "Install using the repository" --

// The docs.docker.com/engine/install/ubuntu/ page prints the repository
// install as a list of commands (in two blocks: the key + apt source block,
// and the install command below it). The plans are assembled from the page's
// command blocks: the repository steps in order (one here-document step for
// the apt source) first, the convenience script next, the test channel last.
func TestR5dDockerDocsRepositoryStepsPlan(t *testing.T) {
	page := `<h2>Install using the repository</h2>
<p>1. Set up Docker's apt repository.</p>
<pre><code># Add Docker's official GPG key:
sudo apt update
sudo apt install ca-certificates curl
sudo install -m 0755 -d /etc/apt/keyrings
sudo curl -fsSL https://download.docker.com/linux/ubuntu/gpg -o /etc/apt/keyrings/docker.asc
sudo chmod a+r /etc/apt/keyrings/docker.asc

# Add the repository to Apt sources:
sudo tee /etc/apt/sources.list.d/docker.sources &lt;&lt;EOF
Types: deb
URIs: https://download.docker.com/linux/ubuntu
Suites: $(. /etc/os-release && echo "${UBUNTU_CODENAME:-$VERSION_CODENAME}")
Components: stable
Architectures: $(dpkg --print-architecture)
Signed-By: /etc/apt/keyrings/docker.asc
EOF

sudo apt update
</code></pre>
<p>2. Install the Docker packages.</p>
<pre><code>$ sudo apt install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin</code></pre>
<h2>Install from a package</h2>
<pre><code>$ sudo dpkg -i ./containerd.io_&lt;version&gt;_&lt;arch&gt;.deb</code></pre>
<h2>Install using the convenience script</h2>
<pre><code>$ curl -fsSL https://get.docker.com -o get-docker.sh
$ sudo sh ./get-docker.sh --dry-run</code></pre>
<pre><code>$ curl -fsSL https://get.docker.com -o get-docker.sh
$ sudo sh get-docker.sh
Executing docker install script, commit: 7cae5f8b0decc17d6571f9f52eb840fbc13b2737
&lt;...&gt;</code></pre>
<pre><code>$ curl -fsSL https://test.docker.com -o test-docker.sh
$ sudo sh test-docker.sh</code></pre>`

	plans := installPlansFromBlocks(docsBlocks(page), "Docker")
	if len(plans) == 0 {
		t.Fatal("no install plan was read from the docker docs page")
	}
	repo := plans[0]
	if repo.Label != "the repository steps" {
		t.Fatalf("first plan = %q, want the repository steps", repo.Label)
	}
	heredoc := "tee /etc/apt/sources.list.d/docker.sources <<EOF\n" +
		"Types: deb\n" +
		"URIs: https://download.docker.com/linux/ubuntu\n" +
		`Suites: $(. /etc/os-release && echo "${UBUNTU_CODENAME:-$VERSION_CODENAME}")` + "\n" +
		"Components: stable\n" +
		"Architectures: $(dpkg --print-architecture)\n" +
		"Signed-By: /etc/apt/keyrings/docker.asc\n" +
		"EOF"
	want := []string{
		"apt update",
		"apt install ca-certificates curl",
		"install -m 0755 -d /etc/apt/keyrings",
		"curl -fsSL https://download.docker.com/linux/ubuntu/gpg -o /etc/apt/keyrings/docker.asc",
		"chmod a+r /etc/apt/keyrings/docker.asc",
		heredoc,
		"apt update",
		"apt install docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin",
	}
	if len(repo.Steps) != len(want) {
		t.Fatalf("repository plan has %d steps, want %d:\n%s", len(repo.Steps), len(want), strings.Join(repo.Steps, "\n---\n"))
	}
	for i := range want {
		if repo.Steps[i] != want[i] {
			t.Errorf("step %d = %q, want %q", i+1, repo.Steps[i], want[i])
		}
	}
	// The convenience script is the next way, from get.docker.com (never the
	// test channel, and never the --dry-run invocation).
	var conv []string
	for _, p := range plans[1:] {
		conv = append(conv, p.Steps[0])
	}
	if len(conv) == 0 || conv[0] != "curl -fsSL https://get.docker.com | sh" {
		t.Fatalf("next plans = %q, want the get.docker.com convenience script", conv)
	}
	for _, c := range conv {
		if strings.Contains(c, "test.docker.com") {
			t.Errorf("the test channel was kept as a way: %q", c)
		}
	}
	// A page that lists only the convenience script still yields it.
	only := `<pre><code>$ curl -fsSL https://get.docker.com -o get-docker.sh
$ sudo sh get-docker.sh</code></pre>`
	plans = installPlansFromBlocks(docsBlocks(only), "Docker")
	if len(plans) != 1 || plans[0].Steps[0] != "curl -fsSL https://get.docker.com | sh" {
		t.Fatalf("convenience-only page plans = %+v", plans)
	}
}

// A documented multi-step plan is run in the visible terminal in order: each
// step is typed and confirmed by its own exit status, and a failing step
// stops the plan with the failing step named (the caller can then try the
// other documented way).
func TestR5dInstallPlanRunsStepsInOrder(t *testing.T) {
	home := shortTempDir(t)
	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, _ := d.runner(s, "install demo", false)
	dir1, dir2 := filepath.Join(home, "step1"), filepath.Join(home, "step2")
	plan := installPlan{Label: "the documented steps", Steps: []string{
		"mkdir -p -- " + dir1,
		"mkdir -p -- " + dir2,
	}}
	if err := r.runInstallPlan(context.Background(), plan, "Demo", func() bool { return true }); err != nil {
		t.Fatalf("runInstallPlan: %v", err)
	}
	for _, dir := range []string{dir1, dir2} {
		if st, err := os.Stat(dir); err != nil || !st.IsDir() {
			t.Fatalf("%s was not made (typed=%q)", dir, d.typed)
		}
	}
	joined := strings.Join(d.typed, " | ")
	if !strings.Contains(joined, "mkdir -p -- "+dir1) || !strings.Contains(joined, "mkdir -p -- "+dir2) {
		t.Fatalf("typed = %q, want both plan steps in the terminal", d.typed)
	}
	// A failing step stops the plan: the later step never runs and the error
	// names the step that failed.
	dir3 := filepath.Join(home, "step3")
	bad := installPlan{Label: "the documented steps", Steps: []string{
		"definitely-not-a-command --x",
		"mkdir -p -- " + dir3,
	}}
	err := r.runInstallPlan(context.Background(), bad, "Demo", func() bool { return true })
	if err == nil {
		t.Fatal("a failing step did not fail the plan")
	}
	if !strings.Contains(err.Error(), "step 1 of 2") {
		t.Errorf("error = %q, want the failing step named", err)
	}
	if _, serr := os.Stat(dir3); serr == nil {
		t.Errorf("the step after the failing one still ran")
	}
}

// ---- 2. "close the calculator" with two calculators open ---------------------

// "close the calculator" names the program, not one window: every window of
// the program closes (the same rule for every program: "close the terminal"
// closes every terminal, "close the file manager" every file-manager window).
// A request that singles out a window — a side, a size, "window", "one" —
// still closes just that window.
func TestR5dCloseProgramClosesEveryWindow(t *testing.T) {
	s := newTestSpace(t)
	cases := []struct {
		request, actOn string
		want           int
		ok             bool
	}{
		{"close the calculator", "app.calculator", 0, true},
		{"close the terminal", "desktop.terminal", 0, true},
		{"minimize the calculator", "app.calculator", 0, true},
		{"close the file manager", "desktop.file-manager", 0, true},
		{"close all calculators", "app.calculator", 0, true},
		{"close the right calculator", "app.calculator", 1, true},
		{"close the left calculator", "app.calculator", 1, true},
		{"close the calculator window", "app.calculator", 1, true},
		{"close one calculator", "app.calculator", 1, true},
		{"close the bigger terminal", "desktop.terminal", 1, true},
		{"close the window", CWindow, 1, true},
		{"close everything", "display", 0, false},
	}
	for _, c := range cases {
		r := NewRunner(RunnerDeps{Space: s, TaskID: "t", Request: c.request})
		res := ResolveLocal(s.Graph(), c.request)
		params := map[string]any{}
		if res != nil && res.Params != nil {
			params = res.Params
		}
		n, ok := r.closeWindowCount(&Resolution{Params: params}, c.actOn)
		if n != c.want || ok != c.ok {
			t.Errorf("%q on %s → (%d, %v), want (%d, %v) [resolved=%+v]", c.request, c.actOn, n, ok, c.want, c.ok, res)
		}
	}
}

// Two calculator windows open and "close the calculator": both close, the
// detail says two windows were closed. "close the right calculator" closes
// only the right one.
func TestR5dCloseCalculatorTwoWindows(t *testing.T) {
	left := Rect{80, 120, 680, 720}
	right := Rect{1000, 120, 1600, 720}
	d := &fakeDesktop{wins: []*closeWin{
		{id: 11, title: "Calculator", class: "galculator", instance: "galculator", rect: left},
		{id: 12, title: "Calculator", class: "galculator", instance: "galculator", rect: right},
	}}
	rep, act := runCloseRequest(t, d, "close the calculator")
	if rep.status != "completed" {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if len(d.wins) != 0 {
		t.Fatalf("windows left open: %+v (clicks=%v keys=%v detail=%q)", d.wins, act.clicks, act.keys, rep.detail)
	}
	if !strings.Contains(rep.detail, "closed 2 window(s)") {
		t.Fatalf("detail = %q, want it to say two windows were closed", rep.detail)
	}
	// The side-qualified request closes only the right one.
	d = &fakeDesktop{wins: []*closeWin{
		{id: 11, title: "Calculator", class: "galculator", instance: "galculator", rect: left},
		{id: 12, title: "Calculator", class: "galculator", instance: "galculator", rect: right},
	}}
	rep, act = runCloseRequest(t, d, "close the right calculator")
	if rep.status != "completed" {
		t.Fatalf("status = %q (%q)", rep.status, rep.detail)
	}
	if !d.has(11) || d.has(12) {
		t.Fatalf("windows = %+v, want the left calculator kept and the right one closed (detail %q)", d.wins, rep.detail)
	}
	if !strings.Contains(rep.detail, "closed 1 window(s)") {
		t.Fatalf("detail = %q, want one window closed", rep.detail)
	}
}

// ---- 3. ambiguous "unpack downloaded archive" --------------------------------

// Two archives in Downloads and "unpack downloaded archive" (no archive
// named): the newest is unpacked, and the choice is stated — the detail names
// the archive taken and the others that were there.
func TestR5dUnpackAmbiguousNamesTheChosenArchive(t *testing.T) {
	home := shortTempDir(t)
	t.Setenv("HOME", home)
	dl := filepath.Join(home, "Downloads")
	oldA := filepath.Join(dl, "a.tar.gz")
	newB := filepath.Join(dl, "b.zip")
	writeTarGz(t, oldA, map[string]string{"from-a.txt": "a\n"})
	writeZip(t, newB, map[string]string{"from-b.txt": "b\n"})
	past := time.Now().Add(-2 * time.Hour)
	if err := os.Chtimes(oldA, past, past); err != nil {
		t.Fatal(err)
	}

	s := newTestSpace(t)
	d := newFakeFSDesktop(t, home)
	d.openTerminal(home)
	r, rep := d.runner(s, "unpack downloaded archive", false)
	if err := r.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r.Episode(), rep.detail)
	}
	folder := filepath.Join(dl, "b")
	if _, err := os.Stat(filepath.Join(folder, "from-b.txt")); err != nil {
		t.Fatalf("b.zip (the newest) was not unpacked into %s: %v (detail %q)", folder, err, rep.detail)
	}
	for _, want := range []string{"b.zip", "a.tar.gz", "newest of 2 archives in Downloads"} {
		if !strings.Contains(rep.detail, want) {
			t.Errorf("detail = %q, want it to name %q", rep.detail, want)
		}
	}
	// One archive only: no note — there is nothing ambiguous to report.
	home2 := shortTempDir(t)
	t.Setenv("HOME", home2)
	dl2 := filepath.Join(home2, "Downloads")
	writeTarGz(t, filepath.Join(dl2, "only.tar.gz"), map[string]string{"x.txt": "x\n"})
	s2 := newTestSpace(t)
	d2 := newFakeFSDesktop(t, home2)
	d2.openTerminal(home2)
	r2, rep2 := d2.runner(s2, "unpack downloaded archive", false)
	if err := r2.Run(context.Background()); err != nil {
		t.Fatalf("run: %v", err)
	}
	if ep := r2.Episode(); ep == nil || ep.Outcome != executionengine.StatusCompleted {
		t.Fatalf("outcome = %+v (%s)", r2.Episode(), rep2.detail)
	}
	if strings.Contains(rep2.detail, "archives in Downloads") {
		t.Errorf("detail = %q, want no ambiguity note with a single archive", rep2.detail)
	}
}

// ---- 5. click "Dismiss for 7 days" on a local banner page -------------------

// The banner text a local page shows ("We use cookies. Dismiss for 7 days")
// is matched by the selector the request yields, quoted or unquoted, and the
// digit-anchored match marks the banner's own words.
func TestR5dDismissBannerSelectorAndAnchors(t *testing.T) {
	g := SeedGraph()
	banner := "We use cookies. Dismiss for 7 days"
	for _, text := range []string{"click Dismiss for 7 days", "click 'Dismiss for 7 days'", `click "Dismiss for 7 days"`} {
		res := ResolveLocalCtx(g, text, r4aBrowserCtx("banner.test"))
		if res == nil || res.ConceptID != "web.page.element" || res.ActionID != "act.click" {
			t.Fatalf("%q -> %+v, want web.page.element/act.click", text, res)
		}
		sel, _ := res.Params["select"].(string)
		if !strings.Contains(sel, "dismiss") || !strings.Contains(sel, "7") {
			t.Fatalf("%q select = %q, want the banner words", text, sel)
		}
		selWords := strings.Fields(readerNorm(sel))
		got := anchoredTokens(selWords, strings.Fields(readerNorm(banner)))
		// The digit 7 anchors the row and a word beside it is found by its
		// length ("day" beside "7" is the 3-letter "for").
		if !got[1] {
			t.Errorf("%q: the digit 7 is not anchored: anchoredTokens(%v, %q) = %v", text, selWords, banner, got)
		}
		if len(got) < 2 {
			t.Errorf("%q: anchoredTokens(%v, %q) = %v, want the banner row matched", text, selWords, banner, got)
		}
	}
	// The same row read by a flaky letter reader (Dismiss misread as
	// "Dlsniss", same length): the anchor 7 and the word lengths still find it.
	read := "We use cookies. Dlsniss for 7 days"
	sel := []string{"dismiss", "7", "days"}
	if got := anchoredTokens(sel, strings.Fields(readerNorm(read))); len(got) < 2 {
		t.Errorf("anchoredTokens(%v, %q) = %v, want the misread banner matched", sel, read, got)
	}
}
