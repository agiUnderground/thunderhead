//go:build live

package conceptspace

// The whole kernel task, end to end, against a running backend on a fresh
// desktop (a disposable container is best):
//
//	TH_LIVE_URL=http://172.18.0.5:8080 go test -tags live -run TestLiveKernelFlow -v ./internal/execution-engine/concept-space/v1/
//
// "open a browser, go to kernel.org, download latest stable kernel, unpack
// the downloaded archive, go to the unpacked folder and list files there"
// must finish completed, and every step must be done the way a person would
// (the human-observer filter): the browser window opens and is maximised;
// the site is opened in a new tab through the browser's address bar (not by
// a command); the kernel is downloaded by clicking the link on the page; the
// downloaded source is checked (its signature and checksum) before it is
// unpacked — in a visible terminal; the unpacked folder is shown in the file
// manager and its files are listed.
//
// Environment:
//
//	TH_LIVE_URL      backend to drive (default http://localhost:8080)
//	TH_LIVE_TIMEOUT  seconds the whole task may take (default 2400)
//	TH_LIVE_OUT      where the report goes (default testdata/results/live/kernel-<time>)

import (
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

const kernelFlowPrompt = "open a browser, go to kernel.org, download latest stable kernel, unpack the downloaded archive, go to the unpacked folder and list files there"

func httpJSON(cl *http.Client, method, url string, body any) (any, error) {
	var rdr io.Reader
	if body != nil {
		b, _ := json.Marshal(body)
		rdr = bytes.NewReader(b)
	}
	req, err := http.NewRequest(method, url, rdr)
	if err != nil {
		return nil, err
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	resp, err := cl.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	data, err := io.ReadAll(resp.Body)
	if err != nil {
		return nil, err
	}
	if resp.StatusCode < 200 || resp.StatusCode >= 300 {
		return nil, fmt.Errorf("%s %s: %s", method, url, strings.TrimSpace(string(data)))
	}
	var v any
	if err := json.Unmarshal(data, &v); err != nil {
		return nil, fmt.Errorf("%s %s: %w", method, url, err)
	}
	return v, nil
}

type kernelEpisode struct {
	TaskID  string `json:"taskId"`
	Request string `json:"request"`
	Outcome string `json:"outcome"`
	Summary string `json:"summary"`
	Timeline []struct {
		Type    string `json:"type"`
		Concept string `json:"concept"`
		Note    string `json:"note"`
	} `json:"timeline"`
	Plans []struct {
		Primitive string `json:"primitive"`
		Scope     string `json:"scope"`
		Target    string `json:"target"`
		Note      string `json:"note"`
	} `json:"plans"`
}

func TestLiveKernelFlow(t *testing.T) {
	base := os.Getenv("TH_LIVE_URL")
	if base == "" {
		base = "http://localhost:8080"
	}
	base = strings.TrimRight(base, "/")
	timeout := time.Duration(envInt("TH_LIVE_TIMEOUT", 2400)) * time.Second
	cl := &http.Client{Timeout: 30 * time.Second}

	m, err := httpJSON(cl, http.MethodPost, base+"/llm-input", map[string]any{
		"text": kernelFlowPrompt, "sessionId": "kernel-flow", "executionEngine": "Concept space",
	})
	if err != nil {
		t.Fatalf("send the task: %v", err)
	}
	taskID, _ := firstTaskID(flatten(m))
	if taskID == "" {
		t.Fatalf("no task was queued: %v", m)
	}
	t.Logf("task %s queued", taskID)

	status, detail := "", ""
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		v, err := httpJSON(cl, http.MethodGet, base+"/execution-state", nil)
		if err != nil {
			t.Fatalf("execution-state: %v", err)
		}
		if st, ok := v.(map[string]any); ok {
			for _, tk := range asSlice(st["tasks"]) {
				tm, _ := tk.(map[string]any)
				id, _ := tm["id"].(string)
				if id == taskID {
					status, _ = tm["status"].(string)
					detail, _ = tm["detail"].(string)
				}
			}
		}
		if status == "completed" || status == "broken" || status == "canceled" {
			break
		}
		time.Sleep(2 * time.Second)
	}
	if status == "" {
		t.Fatalf("task %s did not finish within %s", taskID, timeout)
	}
	t.Logf("task %s -> %s: %s", taskID, status, detail)
	if status != "completed" {
		t.Fatalf("the kernel task ended %s: %s", status, detail)
	}

	// The steps in the episodes' timelines: each one done the way a person
	// would.
	v, err := httpJSON(cl, http.MethodGet, base+"/concept-space/state", nil)
	if err != nil {
		t.Fatalf("concept-space/state: %v", err)
	}
	eps := kernelEpisodesOf(v, taskID)
	if len(eps) == 0 {
		t.Fatalf("no episodes recorded for task %s", taskID)
	}
	var notes []string
	for _, ep := range eps {
		for _, ev := range ep.Timeline {
			notes = append(notes, ev.Type+" "+ev.Concept+" "+ev.Note)
		}
	}
	saw := func(sub ...string) bool {
		for _, n := range notes {
			ok := true
			for _, s := range sub {
				if !strings.Contains(n, s) {
					ok = false
					break
				}
			}
			if ok {
				return true
			}
		}
		return false
	}

	// 1. The opened browser window is maximised (the human-observer stage).
	if !saw("human-observer stage", "maximized") {
		t.Errorf("the browser window was not maximised after it opened:\n%s", clipNotes(notes))
	}
	// 2. The site is opened in the browser's own address bar (a new tab, the
	//    URL typed there), not by running a command that opens the URL.
	siteUsedAddressBar := false
	siteUsedCommand := false
	for _, ep := range eps {
		if !strings.Contains(strings.ToLower(ep.Request), "kernel.org") {
			continue
		}
		if strings.Contains(ep.Summary, "open by run a command") {
			siteUsedCommand = true
		}
		for _, ev := range ep.Timeline {
			note := strings.ToLower(ev.Note)
			if ev.Type == "act" && (strings.Contains(note, "act.open: firefox") || strings.Contains(note, "open by run a command")) {
				siteUsedCommand = true
			}
			if strings.Contains(note, "browser address bar") || strings.Contains(note, "browser.url-bar") {
				siteUsedAddressBar = true
			}
		}
	}
	if !siteUsedAddressBar || siteUsedCommand {
		t.Errorf("go to kernel.org was not done through the browser's address bar (address bar %v, command %v):\n%s", siteUsedAddressBar, siteUsedCommand, clipNotes(notes))
	}
	// 3. The kernel was downloaded by clicking the link on the page.
	if !saw("the file landed in Downloads") {
		t.Errorf("no download landed in Downloads:\n%s", clipNotes(notes))
	}
	// 4. The downloaded source was checked: signature and checksum.
	if !saw("signature", "good") && !saw("verified") {
		t.Errorf("the downloaded kernel was not verified (signature/checksum):\n%s", clipNotes(notes))
	}
	if !saw("checksum") {
		t.Errorf("the checksum of the downloaded kernel was not checked:\n%s", clipNotes(notes))
	}
	// 5. The archive was unpacked in a visible terminal, and the folder was
	//    shown and its files listed.
	if !saw("unpack the downloaded archive in the terminal") {
		t.Errorf("the archive was not unpacked in the visible terminal:\n%s", clipNotes(notes))
	}
	if !saw("file manager") || !saw("files there") {
		t.Errorf("the unpacked folder was not shown in the file manager and listed (detail %q):\n%s", detail, clipNotes(notes))
	}

	// The report on disk.
	out := os.Getenv("TH_LIVE_OUT")
	if out == "" {
		out = filepath.Join("testdata", "results", "live", "kernel-"+time.Now().Format("20060102-150405"))
	}
	if err := os.MkdirAll(out, 0o755); err == nil {
		b, _ := json.MarshalIndent(map[string]any{"task": taskID, "status": status, "detail": detail, "notes": notes, "prompt": kernelFlowPrompt}, "", "  ")
		_ = os.WriteFile(filepath.Join(out, "kernel-flow.json"), b, 0o644)
		t.Logf("report: %s", out)
	}
}

func asSlice(v any) []any {
	s, _ := v.([]any)
	return s
}

// kernelEpisodesOf reads the episodes of a task from the concept-space state.
func kernelEpisodesOf(v any, taskID string) []kernelEpisode {
	root, _ := v.(map[string]any)
	var out []kernelEpisode
	for _, raw := range asSlice(root["episodes"]) {
		em, _ := raw.(map[string]any)
		det, _ := em["detail"].(map[string]any)
		if det == nil {
			continue
		}
		if id, _ := det["taskId"].(string); id != taskID {
			continue
		}
		b, _ := json.Marshal(det)
		var ep kernelEpisode
		if json.Unmarshal(b, &ep) == nil && ep.Request != "" {
			out = append(out, ep)
		}
	}
	return out
}

func clipNotes(notes []string) string {
	if len(notes) > 80 {
		notes = notes[len(notes)-80:]
	}
	return strings.Join(notes, "\n")
}
