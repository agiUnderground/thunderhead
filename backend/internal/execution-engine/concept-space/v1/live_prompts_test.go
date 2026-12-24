//go:build live

package conceptspace

// Live prompt corpus test — the prompts people actually typed, replayed
// against the running backend with a screenshot after every one, for visual
// validation. Not part of the unit tests (build tag "live"):
//
//	TH_LIVE_SAMPLE=5 go test -tags live -run TestLivePrompts -v ./internal/execution-engine/concept-space/v1/
//
// The corpus (testdata/prompts/sequences.json) is extracted from the session
// logs: every chat session's prompts in order, so a follow-up ("close it",
// "maximize") always runs right after the task it belongs to. Identical
// sequences are deduplicated; the prompt list is deduplicated per task.
//
// Environment:
//
//	TH_LIVE_URL        backend to drive (default http://localhost:8080)
//	TH_LIVE_ONLY       just the sequences containing a prompt with this text
//	TH_LIVE_SAMPLE     N sequences to run, drawn at random (0 = all)
//	TH_LIVE_SEED       random seed for the sample (default: time)
//	TH_LIVE_SKIP_SLOW  skip prompts that wait/sleep for minutes (default 1)
//	TH_LIVE_TIMEOUT    seconds per prompt (default 90)
//	TH_LIVE_CLEANUP    "close all windows" before each sequence (default 1)
//	TH_LIVE_OUT        results directory (default testdata/results/live/<time>)
//	TH_LIVE_FAIL_ON_BROKEN  fail the test when a prompt ends "broken" (default 0: report only)

import (
	"bytes"
	"encoding/json"
	"fmt"
	"image/png"
	"math/rand"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"testing"
	"time"
)

type liveCorpus struct {
	Sequences []struct {
		Session string   `json:"session"`
		Prompts []string `json:"prompts"`
	} `json:"sequences"`
	Prompts []struct {
		Text     string `json:"text"`
		Count    int    `json:"count"`
		Followup bool   `json:"followup"`
		Slow     bool   `json:"slow"`
	} `json:"prompts"`
}

type liveResult struct {
	Seq      int     `json:"seq"`
	Session  string  `json:"session"`
	Step     int     `json:"step"`
	Prompt   string  `json:"prompt"`
	Followup bool    `json:"followup"`
	Status   string  `json:"status"`
	Detail   string  `json:"detail"`
	Seconds  float64 `json:"seconds"`
	Shot     string  `json:"shot"`
}

func envInt(name string, def int) int {
	if v := os.Getenv(name); v != "" {
		n := 0
		if _, err := fmt.Sscanf(v, "%d", &n); err == nil {
			return n
		}
	}
	return def
}

func TestLivePrompts(t *testing.T) {
	raw, err := os.ReadFile("testdata/prompts/sequences.json")
	if err != nil {
		t.Fatalf("corpus: %v", err)
	}
	var corpus liveCorpus
	if err := json.Unmarshal(raw, &corpus); err != nil {
		t.Fatal(err)
	}
	base := os.Getenv("TH_LIVE_URL")
	if base == "" {
		base = "http://localhost:8080"
	}
	client := &http.Client{Timeout: 10 * time.Second}
	poll := &http.Client{Timeout: 30 * time.Second}
	isFollowup := map[string]bool{}
	isSlow := map[string]bool{}
	for _, p := range corpus.Prompts {
		isFollowup[p.Text] = p.Followup
		isSlow[p.Text] = p.Slow
	}

	seqs := corpus.Sequences
	// TH_LIVE_ONLY=<text>: just the sequences containing a prompt with that text.
	if only := os.Getenv("TH_LIVE_ONLY"); only != "" {
		var picked []struct {
			Session string   `json:"session"`
			Prompts []string `json:"prompts"`
		}
		for _, s := range seqs {
			for _, p := range s.Prompts {
				if strings.Contains(strings.ToLower(p), strings.ToLower(only)) {
					picked = append(picked, s)
					break
				}
			}
		}
		seqs = picked
	}
	if n := envInt("TH_LIVE_SAMPLE", 0); n > 0 && n < len(seqs) {
		seed := time.Now().UnixNano()
		if s := envInt("TH_LIVE_SEED", 0); s != 0 {
			seed = int64(s)
		}
		r := rand.New(rand.NewSource(seed))
		r.Shuffle(len(seqs), func(i, j int) { seqs[i], seqs[j] = seqs[j], seqs[i] })
		seqs = seqs[:n]
		t.Logf("sample %d of %d sequences (seed %d)", n, len(corpus.Sequences), seed)
	}
	out := os.Getenv("TH_LIVE_OUT")
	if out == "" {
		out = filepath.Join("testdata", "results", "live", time.Now().Format("20060102-150405"))
	}
	if err := os.MkdirAll(out, 0o755); err != nil {
		t.Fatal(err)
	}
	timeout := time.Duration(envInt("TH_LIVE_TIMEOUT", 90)) * time.Second
	skipSlow := envInt("TH_LIVE_SKIP_SLOW", 1) != 0
	cleanup := envInt("TH_LIVE_CLEANUP", 1) != 0

	var results []liveResult
	post := func(path string, body any) (map[string]any, error) {
		b, _ := json.Marshal(body)
		resp, err := client.Post(base+path, "application/json", bytes.NewReader(b))
		if err != nil {
			return nil, err
		}
		defer resp.Body.Close()
		var v any
		if err := json.NewDecoder(resp.Body).Decode(&v); err != nil {
			return nil, fmt.Errorf("%s: %w", path, err)
		}
		return flatten(v), nil
	}
	run := func(session, prompt string, seq, step int, followup bool) liveResult {
		res := liveResult{Seq: seq, Session: session, Step: step, Prompt: prompt, Followup: followup}
		t0 := time.Now()
		m, err := post("/llm-input", map[string]any{"text": prompt, "sessionId": session, "executionEngine": "Concept space"})
		if err != nil {
			res.Status, res.Detail, res.Seconds = "error", err.Error(), 0
			return res
		}
		taskID, _ := firstTaskID(m)
		deadline := time.Now().Add(timeout)
		for taskID != "" && time.Now().Before(deadline) {
			time.Sleep(500 * time.Millisecond)
			resp, err := poll.Get(base + "/execution-state")
			if err != nil {
				break
			}
			var st struct {
				Tasks []struct {
					ID     string `json:"id"`
					Status string `json:"status"`
					Detail string `json:"detail"`
				} `json:"tasks"`
			}
			if json.NewDecoder(resp.Body).Decode(&st) != nil {
				resp.Body.Close()
				break
			}
			resp.Body.Close()
			for _, tk := range st.Tasks {
				if tk.ID == taskID {
					res.Status, res.Detail = tk.Status, tk.Detail
				}
			}
			if res.Status == "completed" || res.Status == "broken" || res.Status == "canceled" {
				break
			}
		}
		if taskID != "" && res.Status == "" {
			res.Status = "timeout"
			_, _ = post("/task-cancel?taskId="+url.QueryEscape(taskID), map[string]any{})
		}
		res.Seconds = time.Since(t0).Seconds()
		time.Sleep(700 * time.Millisecond) // the screen settles before the picture
		if resp, err := client.Get(base + "/screenshot"); err == nil {
			img, err := png.Decode(resp.Body)
			resp.Body.Close()
			if err == nil {
				name := fmt.Sprintf("seq%02d_step%02d.png", seq, step)
				if f, err := os.Create(filepath.Join(out, name)); err == nil {
					_ = png.Encode(f, img)
					f.Close()
					res.Shot = name
				}
			}
		}
		return res
	}
	for i, s := range seqs {
		if cleanup {
			r := run(fmt.Sprintf("live-cleanup-%d", i), "close all windows", i, 0, false)
			t.Logf("cleanup: %s (%.1fs) %s", r.Status, r.Seconds, r.Detail)
		}
		session := fmt.Sprintf("live-seq%02d", i)
		for j, p := range s.Prompts {
			if skipSlow && isSlow[p] {
				t.Logf("seq %d step %d skipped (slow): %q", i, j+1, p)
				continue
			}
			r := run(session, p, i, j+1, isFollowup[p])
			results = append(results, r)
			t.Logf("seq %d [%s] step %d %q -> %s (%.1fs) %s", i, s.Session, j+1, p, r.Status, r.Seconds, r.Detail)
		}
	}
	writeLiveReport(t, out, results)
	if envInt("TH_LIVE_FAIL_ON_BROKEN", 0) != 0 {
		for _, r := range results {
			if r.Status == "broken" || r.Status == "timeout" || r.Status == "error" {
				t.Errorf("%q -> %s: %s", r.Prompt, r.Status, r.Detail)
			}
		}
	}
}

// flatten keeps the first object of a JSON array response (the task
// endpoints answer with a one-element array).
func flatten(v any) map[string]any {
	switch x := v.(type) {
	case map[string]any:
		return x
	case []any:
		for _, e := range x {
			if m, ok := e.(map[string]any); ok {
				return m
			}
		}
	}
	return map[string]any{}
}

func firstTaskID(m map[string]any) (string, bool) {
	id, _ := m["taskId"].(string)
	return id, id != ""
}

// writeLiveReport writes results.json and a visual report (every screenshot
// with its prompt, status and the engine's detail), plus a summary grouped
// by unique prompt.
func writeLiveReport(t *testing.T, out string, results []liveResult) {
	b, _ := json.MarshalIndent(results, "", "  ")
	_ = os.WriteFile(filepath.Join(out, "results.json"), b, 0o644)
	var sb strings.Builder
	byStatus := map[string]int{}
	for _, r := range results {
		byStatus[r.Status]++
	}
	fmt.Fprintf(&sb, "# Live prompt run — %s\n\n%d prompts: ", time.Now().Format("2006-01-02 15:04"), len(results))
	keys := make([]string, 0, len(byStatus))
	for k := range byStatus {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for i, k := range keys {
		if i > 0 {
			sb.WriteString(", ")
		}
		fmt.Fprintf(&sb, "%s %d", k, byStatus[k])
	}
	sb.WriteString("\n\n")
	for _, r := range results {
		tag := ""
		if r.Followup {
			tag = " *(follow-up)*"
		}
		fmt.Fprintf(&sb, "## seq %d · step %d%s — %s\n\n`%s`\n\n%s in %.1fs — %s\n\n", r.Seq, r.Step, tag, r.Status, r.Prompt, r.Status, r.Seconds, r.Detail)
		if r.Shot != "" {
			fmt.Fprintf(&sb, "![%s](%s)\n\n", r.Shot, r.Shot)
		}
	}
	_ = os.WriteFile(filepath.Join(out, "report.md"), []byte(sb.String()), 0o644)
	t.Logf("report: %s", filepath.Join(out, "report.md"))
}
