//go:build live

package conceptspace

// Complex real-world scenario corpus, run end to end against a live backend
// on a real X11 desktop (a disposable container is best). Every step is a
// natural-language request, as a person would type it; after each step a
// screenshot is saved and the desktop state is checked (files on disk via the
// container, windows via the window manager, answers in the task detail):
//
//	TH_LIVE_URL=http://172.17.0.2:8080 TH_LIVE_CONTAINER=th-live-main \
//	  go test -tags live -run TestLiveScenarios -v ./internal/execution-engine/concept-space/v1/
//
// Environment:
//
//	TH_LIVE_URL        backend to drive (default http://localhost:8080)
//	TH_LIVE_CONTAINER  container running the backend desktop (for file checks
//	                   via `docker exec`; when empty, file checks are skipped)
//	TH_LIVE_SCENARIOS  comma separated scenario ids (default: all)
//	TH_LIVE_TIMEOUT    seconds per step (default 150)
//	TH_LIVE_OUT        results directory (default testdata/results/live/scenarios-<time>)
//	TH_LIVE_FAIL       "1": fail the test on a failed scenario (default 0: report only)
//	TH_LIVE_SEQ        "1": non-isolated sequential mode — the desktop is never
//	                   cleaned between scenarios and one session runs them back
//	                   to back, so windows and remembered facts accumulate the
//	                   way they do for a real user (the scenarios-sequence.json
//	                   group is run then)

import (
	"bytes"
	"encoding/json"
	"fmt"
	"image/png"
	"net/http"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"sort"
	"strconv"
	"strings"
	"testing"
	"time"
)

type scenarioCheck struct {
	After    int    `json:"after"`
	Kind     string `json:"kind"` // dir|file|absent|file_contains|file_not_contains|detail_contains|detail_regex|window|window_count|active_window|window_state|window_geom|window_half|window_corner|desktop|dir_glob
	Path     string `json:"path,omitempty"`
	Dir      string `json:"dir,omitempty"`  // dir_glob: the folder (alias of path)
	Glob     string `json:"glob,omitempty"` // dir_glob: a file matching it is in Path
	Text     string `json:"text,omitempty"`
	Pattern  string `json:"pattern,omitempty"`
	Class    string `json:"class,omitempty"`
	Contains string `json:"contains,omitempty"`
	Side     string `json:"side,omitempty"` // window_side / window_side_by_side: left|right
	Count    int    `json:"count"`
	State    string `json:"state,omitempty"`
	NotText  string `json:"not_text,omitempty"`
	Desktop  int    `json:"desktop"`
	// window_geom / window_half / window_corner: the frame the window
	// manager lists (wmctrl -lG / xprop), compared with these.
	X            *int   `json:"x,omitempty"`
	Y            *int   `json:"y,omitempty"`
	Width        *int   `json:"width,omitempty"`
	Height       *int   `json:"height,omitempty"`
	MinWidth     *int   `json:"min_width,omitempty"`
	Corner       string `json:"corner,omitempty"` // top-left|top-right|bottom-left|bottom-right
	Tol          int    `json:"tol,omitempty"`
	NotMaximized bool   `json:"not_maximized,omitempty"`
}

type scenario struct {
	ID     string          `json:"id"`
	Title  string          `json:"title"`
	Setup  []string        `json:"setup,omitempty"`
	Steps  []string        `json:"steps"`
	Checks []scenarioCheck `json:"checks,omitempty"`
	// BrokenSteps lists the 1-based steps that are expected to end broken
	// (a request for something that is not there: the honest answer is a
	// failure that says what was missing, not a click on something else).
	BrokenSteps []int `json:"broken_steps,omitempty"`
	// fromSeq marks a scenario read from scenarios-sequence.json: the group
	// meant to run back to back without cleaning the desktop.
	fromSeq bool
}

type scenarioStepResult struct {
	Step    string  `json:"step"`
	Status  string  `json:"status"`
	Detail  string  `json:"detail"`
	Seconds float64 `json:"seconds"`
	Shot    string  `json:"shot,omitempty"`
}

type scenarioCheckResult struct {
	Kind string `json:"kind"`
	OK   bool   `json:"ok"`
	Msg  string `json:"msg"`
}

type scenarioResult struct {
	ID     string                `json:"id"`
	Title  string                `json:"title"`
	Steps  []scenarioStepResult  `json:"steps"`
	Checks []scenarioCheckResult `json:"checks,omitempty"`
	Passed bool                  `json:"passed"`
}

type x11WindowInfo struct {
	Title     string   `json:"title"`
	Type      string   `json:"type"`
	Class     string   `json:"class"`
	Instance  string   `json:"instance"`
	X         int      `json:"x"`
	Y         int      `json:"y"`
	Width     int      `json:"width"`
	Height    int      `json:"height"`
	Active    bool     `json:"active"`
	Minimized bool     `json:"minimized"`
	State     []string `json:"state"`
	Desktop   int      `json:"desktop"`
}

type scenarioRect struct {
	X      int `json:"x"`
	Y      int `json:"y"`
	Width  int `json:"width"`
	Height int `json:"height"`
}

type x11List struct {
	Desktop  int             `json:"desktop"`
	WorkArea *scenarioRect   `json:"workArea"`
	Windows  []x11WindowInfo `json:"windows"`
}

func scenarioAbsInt(v int) int {
	if v < 0 {
		return -v
	}
	return v
}

// scenarioWorkArea is the part of the screen windows are kept in: the window
// manager's own work area (_NET_WORKAREA) when published, else the screen.
func scenarioWorkArea(lst x11List) scenarioRect {
	if lst.WorkArea != nil && lst.WorkArea.Width > 0 && lst.WorkArea.Height > 0 {
		return *lst.WorkArea
	}
	return scenarioRect{Width: 1920, Height: 1080}
}

// scenarioVisibleWindow picks the visible window of a class (the active one
// when there are several): what a geometry check judges.
func scenarioVisibleWindow(ws []x11WindowInfo, class string, notMaximized bool) *x11WindowInfo {
	var hit *x11WindowInfo
	for i := range ws {
		w := &ws[i]
		if skipWindowForCount(*w) || !strings.Contains(strings.ToLower(w.Class+" "+w.Instance), strings.ToLower(class)) {
			continue
		}
		if notMaximized {
			max := false
			for _, st := range w.State {
				if strings.Contains(strings.ToUpper(st), "MAXIMIZED") {
					max = true
				}
			}
			if max {
				continue
			}
		}
		if hit == nil || (w.Active && !hit.Active) {
			hit = w
		}
	}
	return hit
}

// scenarioVisibleWindows is every visible window of the class: a scene with
// two windows of one class side by side ("move calculators side by side") has
// one on each half, and a check about one half must not look at the other.
func scenarioVisibleWindows(ws []x11WindowInfo, class string) []x11WindowInfo {
	var out []x11WindowInfo
	for i := range ws {
		w := ws[i]
		if skipWindowForCount(w) || !strings.Contains(strings.ToLower(w.Class+" "+w.Instance), strings.ToLower(class)) {
			continue
		}
		out = append(out, w)
	}
	return out
}

func scenarioWindowMaximized(w x11WindowInfo) bool {
	for _, st := range w.State {
		if strings.Contains(strings.ToUpper(st), "MAXIMIZED") {
			return true
		}
	}
	return false
}

func TestLiveScenarios(t *testing.T) {
	// The corpus: scenarios.json plus any scenarios-*.json (one file per
	// area, so areas can add scenarios without editing one shared file).
	files, _ := filepath.Glob("testdata/prompts/scenarios*.json")
	if len(files) == 0 {
		t.Fatal("no scenario corpus found in testdata/prompts/")
	}
	var corpus struct {
		Scenarios []scenario `json:"scenarios"`
	}
	seqMode := os.Getenv("TH_LIVE_SEQ") == "1"
	for _, f := range files {
		isSeq := strings.Contains(filepath.Base(f), "sequence")
		if isSeq && !seqMode {
			continue // the back-to-back group runs only in sequential mode
		}
		raw, err := os.ReadFile(f)
		if err != nil {
			t.Fatalf("scenario corpus %s: %v", f, err)
		}
		var c struct {
			Scenarios []scenario `json:"scenarios"`
		}
		if err := json.Unmarshal(raw, &c); err != nil {
			t.Fatalf("scenario corpus %s: %v", f, err)
		}
		for i := range c.Scenarios {
			c.Scenarios[i].fromSeq = isSeq
		}
		corpus.Scenarios = append(corpus.Scenarios, c.Scenarios...)
	}
	base := strings.TrimRight(os.Getenv("TH_LIVE_URL"), "/")
	if base == "" {
		base = "http://localhost:8080"
	}
	container := os.Getenv("TH_LIVE_CONTAINER")
	timeout := time.Duration(envInt("TH_LIVE_TIMEOUT", 150)) * time.Second
	out := os.Getenv("TH_LIVE_OUT")
	if out == "" {
		out = filepath.Join("testdata", "results", "live", "scenarios-"+time.Now().Format("20060102-150405"))
	}
	if err := os.MkdirAll(out, 0o755); err != nil {
		t.Fatal(err)
	}
	want := map[string]bool{}
	if list := os.Getenv("TH_LIVE_SCENARIOS"); list != "" {
		for _, id := range strings.Split(list, ",") {
			want[strings.TrimSpace(id)] = true
		}
	}
	client := &http.Client{Timeout: 30 * time.Second}

	dexec := func(cmd string) (string, error) {
		if container == "" {
			return "", fmt.Errorf("no TH_LIVE_CONTAINER")
		}
		c := exec.Command("docker", "exec", container, "sh", "-c", cmd)
		b, err := c.CombinedOutput()
		return string(b), err
	}
	getJSON := func(path string, v any) error {
		resp, err := client.Get(base + path)
		if err != nil {
			return err
		}
		defer resp.Body.Close()
		return json.NewDecoder(resp.Body).Decode(v)
	}
	windowsFn := func() x11List {
		var x x11List
		_ = getJSON("/concept-space/x11", &x)
		vis := x.Windows[:0]
		for _, w := range x.Windows {
			if !w.Minimized {
				vis = append(vis, w)
			}
		}
		x.Windows = vis
		return x
	}
	saveShot := func(name string) string {
		resp, err := client.Get(base + "/screenshot")
		if err != nil {
			return ""
		}
		defer resp.Body.Close()
		img, err := png.Decode(resp.Body)
		if err != nil {
			return ""
		}
		f, err := os.Create(filepath.Join(out, name))
		if err != nil {
			return ""
		}
		_ = png.Encode(f, img)
		f.Close()
		return name
	}
	runStep := func(session, text string) scenarioStepResult {
		res := scenarioStepResult{Step: text}
		t0 := time.Now()
		b, _ := json.Marshal(map[string]any{"text": text, "sessionId": session, "executionEngine": "Concept space"})
		resp, err := client.Post(base+"/llm-input", "application/json", bytes.NewReader(b))
		if err != nil {
			res.Status, res.Detail, res.Seconds = "error", err.Error(), 0
			return res
		}
		var m any
		_ = json.NewDecoder(resp.Body).Decode(&m)
		resp.Body.Close()
		taskID, _ := firstTaskID(flatten(m))
		deadline := time.Now().Add(timeout)
		for taskID != "" && time.Now().Before(deadline) {
			time.Sleep(500 * time.Millisecond)
			var st struct {
				Tasks []struct {
					ID     string `json:"id"`
					Status string `json:"status"`
					Detail string `json:"detail"`
				} `json:"tasks"`
			}
			if getJSON("/execution-state", &st) != nil {
				break
			}
			for _, tk := range st.Tasks {
				if tk.ID == taskID {
					res.Status, res.Detail = tk.Status, tk.Detail
				}
			}
			if res.Status == "completed" || res.Status == "broken" || res.Status == "canceled" {
				break
			}
		}
		if taskID != "" && res.Status != "completed" && res.Status != "broken" && res.Status != "canceled" {
			res.Status = "timeout"
			_, _ = client.Post(base+"/task-cancel?taskId="+url.QueryEscape(taskID), "application/json", nil)
		}
		res.Seconds = time.Since(t0).Seconds()
		time.Sleep(700 * time.Millisecond)
		return res
	}

	var results []scenarioResult
	for _, sc := range corpus.Scenarios {
		if len(want) > 0 && !want[sc.ID] {
			continue
		}
		// A fresh desktop per scenario: windows left by the previous scenario
		// would change what "the window" or "how many windows" means. In the
		// sequential mode (TH_LIVE_SEQ=1) nothing is cleaned and one session
		// runs everything, the way a real user's desktop accumulates state.
		if !seqMode && container != "" && os.Getenv("TH_LIVE_RESET") != "0" {
			_, _ = dexec("pkill -x mousepad; pkill -x Thunar; pkill -x thunar; pkill -x xfce4-terminal; pkill -x galculator; pkill -x xfce4-settings-manager; sleep 1")
		}
		if !seqMode {
			for _, cmd := range sc.Setup {
				_, _ = dexec(cmd)
			}
		}
		session := "scen-" + sc.ID
		if seqMode {
			session = "live-seq"
		}
		sr := scenarioResult{ID: sc.ID, Title: sc.Title}
		okSteps := true
		for i, step := range sc.Steps {
			r := runStep(session, step)
			r.Shot = saveShot(fmt.Sprintf("%s_%d.png", sc.ID, i+1))
			if r.Status != "completed" {
				expected := false
				for _, n := range sc.BrokenSteps {
					if n == i+1 && r.Status == "broken" {
						expected = true
					}
				}
				if !expected {
					okSteps = false
				}
			}
			sr.Steps = append(sr.Steps, r)
			t.Logf("[%s] step %d %q -> %s (%.1fs) %s", sc.ID, i+1, step, r.Status, r.Seconds, r.Detail)
		}
		okChecks := true
		for _, chk := range sc.Checks {
			after := chk.After
			if after == 0 || after > len(sr.Steps) {
				after = len(sr.Steps)
			}
			detail := sr.Steps[after-1].Detail
			ok, msg := evalScenarioCheck(chk, detail, windowsFn, dexec)
			if !ok {
				okChecks = false
			}
			sr.Checks = append(sr.Checks, scenarioCheckResult{Kind: chk.Kind, OK: ok, Msg: msg})
			t.Logf("[%s] check %s: %s — %s", sc.ID, chk.Kind, map[bool]string{true: "OK", false: "FAIL"}[ok], msg)
		}
		sr.Passed = okSteps && okChecks
		results = append(results, sr)
	}

	// Report.
	pass := 0
	var sb strings.Builder
	fmt.Fprintf(&sb, "# Scenario run — %s\n\n", time.Now().Format("2006-01-02 15:04"))
	for _, r := range results {
		if r.Passed {
			pass++
		}
	}
	fmt.Fprintf(&sb, "%d scenarios: %d passed, %d failed\n\n", len(results), pass, len(results)-pass)
	for _, r := range results {
		state := "PASS"
		if !r.Passed {
			state = "FAIL"
		}
		fmt.Fprintf(&sb, "## %s — %s (%s)\n\n", r.ID, r.Title, state)
		for i, s := range r.Steps {
			fmt.Fprintf(&sb, "%d. `%s` — **%s** (%.1fs): %s\n", i+1, s.Step, s.Status, s.Seconds, s.Detail)
			if s.Shot != "" {
				fmt.Fprintf(&sb, "   ![](%s)\n", s.Shot)
			}
		}
		for _, c := range r.Checks {
			mark := "OK"
			if !c.OK {
				mark = "FAIL"
			}
			fmt.Fprintf(&sb, "- check %s %s: %s\n", c.Kind, mark, c.Msg)
		}
		sb.WriteString("\n")
	}
	b, _ := json.MarshalIndent(results, "", "  ")
	_ = os.WriteFile(filepath.Join(out, "results.json"), b, 0o644)
	_ = os.WriteFile(filepath.Join(out, "report.md"), []byte(sb.String()), 0o644)
	t.Logf("%d/%d scenarios passed; report: %s", pass, len(results), filepath.Join(out, "report.md"))
	if os.Getenv("TH_LIVE_FAIL") == "1" {
		for _, r := range results {
			if !r.Passed {
				t.Errorf("scenario %s failed: %s", r.ID, r.Title)
			}
		}
	}
}

// evalScenarioCheck judges one check against the live desktop and the task detail.
func evalScenarioCheck(chk scenarioCheck, detail string, windows func() x11List, dexec func(string) (string, error)) (bool, string) {
	switch chk.Kind {
	case "dir", "file", "absent":
		flag := map[string]string{"dir": "-d", "file": "-e", "absent": "! -e"}[chk.Kind]
		out, err := dexec(fmt.Sprintf("test %s %q", flag, chk.Path))
		if err != nil && strings.Contains(out+err.Error(), "no TH_LIVE_CONTAINER") {
			return true, chk.Kind + " " + chk.Path + " (skipped: no container)"
		}
		return err == nil, fmt.Sprintf("%s %s", chk.Kind, chk.Path)
	case "dir_glob":
		// A file matching the pattern is in the folder (a download that landed in ~/Downloads).
		dir := chk.Path
		if dir == "" {
			dir = chk.Dir
		}
		out, err := dexec(fmt.Sprintf("ls -d %q/%s 2>/dev/null", dir, chk.Glob))
		if err != nil && strings.Contains(out+err.Error(), "no TH_LIVE_CONTAINER") {
			return true, "skipped: no container"
		}
		got := strings.TrimSpace(out)
		if len(got) > 120 {
			got = got[:120]
		}
		return err == nil && got != "", fmt.Sprintf("dir_glob %s/%s (got %q)", dir, chk.Glob, got)
	case "file_contains":
		out, _ := dexec(fmt.Sprintf("cat %q 2>/dev/null", chk.Path))
		ok := strings.Contains(strings.ToLower(out), strings.ToLower(chk.Text))
		if strings.Contains(out, "no TH_LIVE_CONTAINER") {
			return true, "skipped: no container"
		}
		got := out
		if len(got) > 120 {
			got = got[:120]
		}
		return ok, fmt.Sprintf("file %s contains %q (got %q)", chk.Path, chk.Text, got)
	case "file_not_contains":
		out, _ := dexec(fmt.Sprintf("cat %q 2>/dev/null", chk.Path))
		if strings.Contains(out, "no TH_LIVE_CONTAINER") {
			return true, "skipped: no container"
		}
		ok := !strings.Contains(strings.ToLower(out), strings.ToLower(chk.Text))
		got := out
		if len(got) > 120 {
			got = got[:120]
		}
		return ok, fmt.Sprintf("file %s does not contain %q (got %q)", chk.Path, chk.Text, got)
	case "detail_contains":
		ok := strings.Contains(strings.ToLower(detail), strings.ToLower(chk.Text))
		if ok && chk.NotText != "" && strings.Contains(strings.ToLower(detail), strings.ToLower(chk.NotText)) {
			ok = false
		}
		return ok, fmt.Sprintf("detail contains %q (got %q)", chk.Text, truncate(detail, 200))
	case "detail_regex":
		re, err := regexp.Compile("(?i)" + chk.Pattern)
		if err != nil {
			return false, "bad pattern: " + err.Error()
		}
		return re.MatchString(detail), fmt.Sprintf("detail matches %q (got %q)", chk.Pattern, truncate(detail, 200))
	case "window":
		ws := windows().Windows
		hit := false
		var titles []string
		for _, w := range ws {
			all := strings.ToLower(w.Title + " " + w.Class + " " + w.Instance)
			if strings.Contains(all, strings.ToLower(chk.Contains)) {
				hit = true
			}
			if w.Title != "" {
				titles = append(titles, w.Title)
			}
		}
		return hit, fmt.Sprintf("window contains %q (titles: %v)", chk.Contains, titles)
	case "window_count":
		ws := windows().Windows
		n := 0
		for _, w := range ws {
			if skipWindowForCount(w) {
				continue
			}
			if strings.Contains(strings.ToLower(w.Class+" "+w.Instance), strings.ToLower(chk.Class)) {
				n++
			}
		}
		return n == chk.Count, fmt.Sprintf("window_count %s == %d (got %d)", chk.Class, chk.Count, n)
	case "active_window":
		ws := windows().Windows
		for _, w := range ws {
			if w.Active && strings.Contains(strings.ToLower(w.Class+" "+w.Instance), strings.ToLower(chk.Class)) {
				return true, fmt.Sprintf("active window is %s (%s)", chk.Class, w.Title)
			}
		}
		var active []string
		for _, w := range ws {
			if w.Active {
				active = append(active, w.Class+":"+w.Title)
			}
		}
		return false, fmt.Sprintf("active window is not %s (active: %v)", chk.Class, active)
	case "window_state":
		ws := windows().Windows
		for _, w := range ws {
			if strings.Contains(strings.ToLower(w.Class+" "+w.Instance), strings.ToLower(chk.Class)) {
				for _, s := range w.State {
					if strings.Contains(strings.ToUpper(s), strings.ToUpper(chk.State)) {
						return true, fmt.Sprintf("%s state has %s", chk.Class, chk.State)
					}
				}
			}
		}
		return false, fmt.Sprintf("no %s window with state %s", chk.Class, chk.State)
	case "desktop":
		return windows().Desktop == chk.Desktop, fmt.Sprintf("desktop == %d (got %d)", chk.Desktop, windows().Desktop)
	case "window_geom":
		// A window's frame as the window manager lists it (wmctrl -lG /
		// xprop), compared with the place/size asked for.
		hit := scenarioVisibleWindow(windows().Windows, chk.Class, chk.NotMaximized)
		if hit == nil {
			extra := ""
			if chk.NotMaximized {
				extra = " (not maximized)"
			}
			return false, fmt.Sprintf("no %s window%s on screen", chk.Class, extra)
		}
		tol := chk.Tol
		if tol == 0 {
			tol = 40
		}
		ok := true
		var diffs []string
		cmp := func(name string, got int, want *int) {
			if want == nil {
				return
			}
			if scenarioAbsInt(got-*want) > tol {
				ok = false
			}
			diffs = append(diffs, fmt.Sprintf("%s=%d want %d", name, got, *want))
		}
		cmp("x", hit.X, chk.X)
		cmp("y", hit.Y, chk.Y)
		cmp("width", hit.Width, chk.Width)
		cmp("height", hit.Height, chk.Height)
		if chk.MinWidth != nil {
			if hit.Width < *chk.MinWidth {
				ok = false
			}
			diffs = append(diffs, fmt.Sprintf("width=%d want >= %d", hit.Width, *chk.MinWidth))
		}
		state := "OK"
		if !ok {
			state = "MISMATCH"
		}
		return ok, fmt.Sprintf("%s %s at (%d,%d) %dx%d: %s", chk.Class, state, hit.X, hit.Y, hit.Width, hit.Height, strings.Join(diffs, ", "))
	case "window_half":
		// The user's half-screen rule: "takes exactly half of the screen" =
		// the half on the side the window already is (the work area's left
		// or right half) — not maximized and not merely resting on that side.
		lst := windows()
		cands := scenarioVisibleWindows(lst.Windows, chk.Class)
		if len(cands) == 0 {
			return false, fmt.Sprintf("no %s window on screen", chk.Class)
		}
		wa := scenarioWorkArea(lst)
		mid := wa.X + wa.Width/2
		tol := chk.Tol
		if tol == 0 {
			tol = 40
		}
		side := strings.ToLower(chk.Side)
		onSide := func(w x11WindowInfo) bool {
			switch side {
			case "left":
				return scenarioAbsInt(w.X-wa.X) <= tol && scenarioAbsInt(w.X+w.Width-mid) <= tol
			case "right":
				return scenarioAbsInt(w.X-mid) <= tol && scenarioAbsInt(w.X+w.Width-(wa.X+wa.Width)) <= tol
			}
			return false
		}
		hit := cands[0]
		for _, w := range cands {
			if onSide(w) && !scenarioWindowMaximized(w) {
				hit = w
				break
			}
		}
		if scenarioWindowMaximized(hit) {
			return false, fmt.Sprintf("%s at (%d,%d) %dx%d is maximized", chk.Class, hit.X, hit.Y, hit.Width, hit.Height)
		}
		ok := onSide(hit)
		return ok, fmt.Sprintf("%s on the %s half (work area %dx%d at %d,%d): (%d,%d) %dx%d", chk.Class, side, wa.Width, wa.Height, wa.X, wa.Y, hit.X, hit.Y, hit.Width, hit.Height)
	case "window_corner":
		lst := windows()
		hit := scenarioVisibleWindow(lst.Windows, chk.Class, chk.NotMaximized)
		if hit == nil {
			return false, fmt.Sprintf("no %s window on screen", chk.Class)
		}
		wa := scenarioWorkArea(lst)
		tol := chk.Tol
		if tol == 0 {
			tol = 40
		}
		corner := strings.ToLower(chk.Corner)
		okx, oky := true, true
		if strings.Contains(corner, "left") {
			okx = scenarioAbsInt(hit.X-wa.X) <= tol
		}
		if strings.Contains(corner, "right") {
			okx = scenarioAbsInt(hit.X+hit.Width-(wa.X+wa.Width)) <= tol
		}
		if strings.Contains(corner, "top") {
			oky = scenarioAbsInt(hit.Y-wa.Y) <= tol
		}
		if strings.Contains(corner, "bottom") {
			oky = scenarioAbsInt(hit.Y+hit.Height-(wa.Y+wa.Height)) <= tol
		}
		return okx && oky, fmt.Sprintf("%s in the %s corner (work area %dx%d at %d,%d): (%d,%d) %dx%d", chk.Class, corner, wa.Width, wa.Height, wa.X, wa.Y, hit.X, hit.Y, hit.Width, hit.Height)
	case "window_gone":
		// No window the window manager lists (on any workspace, minimized
		// included) matches: wmctrl -lx is the window manager's own list.
		out, err := dexec("DISPLAY=${DISPLAY:-:2} wmctrl -lx 2>/dev/null")
		if err != nil && strings.Contains(out+err.Error(), "no TH_LIVE_CONTAINER") {
			return true, "skipped: no container"
		}
		var left []string
		for _, line := range strings.Split(out, "\n") {
			fs := strings.Fields(line)
			if len(fs) < 4 {
				continue
			}
			all := strings.ToLower(strings.Join(fs[2:], " "))
			if strings.Contains(all, strings.ToLower(chk.Contains)) {
				left = append(left, strings.Join(fs[2:], " "))
			}
		}
		return len(left) == 0, fmt.Sprintf("no window matches %q (still listed: %v)", chk.Contains, left)
	case "window_side", "window_side_by_side":
		return evalWindowSideCheck(chk, windows().Windows)
	case "window_desktop":
		// A window moved to another workspace is unmapped and drops out of
		// the window list: wmctrl -lx lists every window with its desktop.
		out, err := dexec("DISPLAY=${DISPLAY:-:2} wmctrl -lx 2>/dev/null")
		var hit []string
		for _, line := range strings.Split(out, "\n") {
			fs := strings.Fields(line)
			if len(fs) < 5 {
				continue
			}
			d, perr := strconv.Atoi(fs[1])
			if perr != nil {
				continue
			}
			all := strings.ToLower(fs[3] + " " + strings.Join(fs[4:], " "))
			if strings.Contains(all, strings.ToLower(chk.Contains)) {
				hit = append(hit, fmt.Sprintf("%s@%d", strings.Join(fs[4:], " "), d))
				if d == chk.Desktop {
					return true, fmt.Sprintf("window %q on desktop %d (wmctrl: %v)", chk.Contains, chk.Desktop, hit)
				}
			}
		}
		if err != nil && strings.Contains(out+err.Error(), "no TH_LIVE_CONTAINER") {
			return true, "skipped: no container"
		}
		return false, fmt.Sprintf("window %q on desktop %d not found (wmctrl: %v)", chk.Contains, chk.Desktop, hit)
	}
	return false, "unknown check kind " + chk.Kind
}

// skipWindowForCount skips the windows that are not a window of a program
// for counting: a tooltip (the calculator's "Seven 7" hover label carries its
// class) or a popup/menu surface.
func skipWindowForCount(w x11WindowInfo) bool {
	t := strings.ToLower(w.Type)
	if strings.Contains(t, "tooltip") || strings.Contains(t, "popup") || strings.Contains(t, "menu") {
		return true
	}
	return w.Width < 120 || w.Height < 80
}

// evalWindowSideCheck judges where the windows of one class lie: "window_side"
// requires a window of the class on that half of the screen (its center; not
// maximized, no wider than half the screen plus a margin), and
// "window_side_by_side" requires two of them — one on the left half, one on
// the right — neither maximized, with the left window's right edge close to
// the right window's left edge (one side of each window close to the matching
// side of the other).
func evalWindowSideCheck(chk scenarioCheck, ws []x11WindowInfo) (bool, string) {
	screenW := 1920
	for _, w := range ws {
		if x1 := w.X + w.Width; x1 > screenW {
			screenW = x1
		}
	}
	mid := screenW / 2
	var hit []x11WindowInfo
	for _, w := range ws {
		if w.Minimized || skipWindowForCount(w) {
			continue
		}
		if strings.Contains(strings.ToLower(w.Class+" "+w.Instance), strings.ToLower(chk.Class)) {
			hit = append(hit, w)
		}
	}
	maximized := func(w *x11WindowInfo) bool {
		for _, s := range w.State {
			if strings.Contains(strings.ToUpper(s), "MAXIMIZED") {
				return true
			}
		}
		return false
	}
	side := strings.ToLower(chk.Side)
	if chk.Kind == "window_side" {
		for _, w := range hit {
			if maximized(&w) {
				continue
			}
			cx := w.X + w.Width/2
			inSide := (side == "left" && cx < mid) || (side == "right" && cx >= mid)
			if inSide && w.Width <= screenW*55/100 {
				return true, fmt.Sprintf("%s window on the %s side at (%d,%d) %dx%d", chk.Class, side, w.X, w.Y, w.Width, w.Height)
			}
		}
		return false, fmt.Sprintf("no %s window on the %s side (windows: %+v)", chk.Class, side, hit)
	}
	// window_side_by_side
	var left, right *x11WindowInfo
	for i := range hit {
		w := &hit[i]
		if maximized(w) {
			return false, fmt.Sprintf("%s window at (%d,%d) %dx%d is maximized (side by side must not maximize)", chk.Class, w.X, w.Y, w.Width, w.Height)
		}
		cx := w.X + w.Width/2
		if cx < mid && (left == nil || w.X < left.X) {
			left = w
		} else if cx >= mid && (right == nil || w.X > right.X) {
			right = w
		}
	}
	if left == nil || right == nil {
		return false, fmt.Sprintf("%s windows not side by side: left=%v right=%v (%+v)", chk.Class, left, right, hit)
	}
	gap := right.X - (left.X + left.Width)
	if gap < -20 || gap > 60 {
		return false, fmt.Sprintf("%s windows not adjacent: left ends at %d, right starts at %d (gap %d)", chk.Class, left.X+left.Width, right.X, gap)
	}
	return true, fmt.Sprintf("%s side by side: left (%d,%d) %dx%d, right (%d,%d) %dx%d (gap %d)", chk.Class,
		left.X, left.Y, left.Width, left.Height, right.X, right.Y, right.Width, right.Height, gap)
}

func truncate(s string, n int) string {
	if len(s) > n {
		return s[:n]
	}
	return s
}

var _ = sort.Strings
