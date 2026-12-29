package whisper

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"
)

func TestCatalogEnglishOnly(t *testing.T) {
	if _, ok := FindModel(DefaultModelID); !ok {
		t.Fatalf("default model %q is missing from the catalog", DefaultModelID)
	}
	seen := map[string]bool{}
	for _, m := range Catalog {
		if !strings.HasSuffix(m.ID, ".en") || !strings.HasSuffix(m.Filename, ".en.bin") {
			t.Fatalf("model %+v is not an English-only (.en) whisper model", m)
		}
		if m.SizeBytes <= 0 || m.URL == "" || m.Name == "" {
			t.Fatalf("model %+v is incomplete", m)
		}
		if seen[m.ID] {
			t.Fatalf("duplicate model id %q", m.ID)
		}
		seen[m.ID] = true
	}
}

func TestSelectPersistsAndValidates(t *testing.T) {
	dir := t.TempDir()
	m := NewManager(dir, "definitely-not-a-whisper-binary")

	if got := m.SelectedModel(); got != DefaultModelID {
		t.Fatalf("fresh selection = %q, want %q", got, DefaultModelID)
	}
	if err := m.Select("tiny.en"); err != nil {
		t.Fatalf("Select: %v", err)
	}
	if got := m.SelectedModel(); got != "tiny.en" {
		t.Fatalf("selection = %q, want tiny.en", got)
	}
	if err := m.Select("gigantic.en"); err == nil {
		t.Fatal("Select accepted an unknown model")
	}

	// A new manager over the same directory reads the persisted selection.
	m2 := NewManager(dir, "definitely-not-a-whisper-binary")
	if got := m2.SelectedModel(); got != "tiny.en" {
		t.Fatalf("persisted selection = %q, want tiny.en", got)
	}
	if st := m2.Status(); st.Selected != "tiny.en" || st.EngineReady {
		t.Fatalf("status = %+v", st)
	}
}

func waitFor(t *testing.T, timeout time.Duration, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		if cond() {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatal("condition not met in time")
}

func modelStatus(t *testing.T, m *Manager, id string) ModelStatus {
	t.Helper()
	for _, ms := range m.Status().Models {
		if ms.ID == id {
			return ms
		}
	}
	t.Fatalf("model %q not in status", id)
	return ModelStatus{}
}

func TestDownloadThenDelete(t *testing.T) {
	payload := bytes.Repeat([]byte("w"), 64*1024)
	var hits int
	ts := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		hits++
		w.Header().Set("Content-Length", strconv.Itoa(len(payload)))
		_, _ = w.Write(payload)
	}))
	defer ts.Close()

	dir := t.TempDir()
	m := NewManager(dir, "no-bin")
	m.modelURL = func(Model) string { return ts.URL }

	if err := m.StartDownload("tiny.en"); err != nil {
		t.Fatalf("StartDownload: %v", err)
	}
	// A second request while downloading is a no-op, not a second download.
	if err := m.StartDownload("tiny.en"); err != nil {
		t.Fatalf("second StartDownload: %v", err)
	}

	waitFor(t, 5*time.Second, func() bool { return modelStatus(t, m, "tiny.en").Downloaded })
	ms := modelStatus(t, m, "tiny.en")
	if ms.DownloadedBytes != int64(len(payload)) || ms.Downloading || ms.Error != "" {
		t.Fatalf("model status after download = %+v", ms)
	}
	if hits != 1 {
		t.Fatalf("server hits = %d, want 1", hits)
	}
	got, err := os.ReadFile(filepath.Join(dir, "ggml-tiny.en.bin"))
	if err != nil {
		t.Fatalf("downloaded file: %v", err)
	}
	if !bytes.Equal(got, payload) {
		t.Fatal("downloaded bytes differ from the served payload")
	}
	if _, err := os.Stat(filepath.Join(dir, "ggml-tiny.en.bin.part")); !os.IsNotExist(err) {
		t.Fatalf("partial file left behind: %v", err)
	}

	if err := m.Delete("tiny.en"); err != nil {
		t.Fatalf("Delete: %v", err)
	}
	if ms := modelStatus(t, m, "tiny.en"); ms.Downloaded {
		t.Fatalf("model still marked downloaded after delete: %+v", ms)
	}
	if _, err := os.Stat(filepath.Join(dir, "ggml-tiny.en.bin")); !os.IsNotExist(err) {
		t.Fatalf("model file still exists: %v", err)
	}
}

func TestDownloadFailureIsReported(t *testing.T) {
	ts := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Error(w, "nope", http.StatusNotFound)
	}))
	defer ts.Close()

	m := NewManager(t.TempDir(), "no-bin")
	m.modelURL = func(Model) string { return ts.URL }
	if err := m.StartDownload("base.en"); err != nil {
		t.Fatalf("StartDownload: %v", err)
	}
	waitFor(t, 5*time.Second, func() bool { return modelStatus(t, m, "base.en").Error != "" })
	if ms := modelStatus(t, m, "base.en"); ms.Downloaded || ms.Downloading {
		t.Fatalf("status after failed download = %+v", ms)
	}
	if _, err := os.Stat(filepath.Join(m.ModelsDir(), "ggml-base.en.bin.part")); !os.IsNotExist(err) {
		t.Fatalf("partial file left after failure: %v", err)
	}
}

func unixClient(sock string) *http.Client {
	return &http.Client{Transport: &http.Transport{
		DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
			var d net.Dialer
			return d.DialContext(ctx, "unix", sock)
		},
	}}
}

func TestTranscribeParsesJSONResponse(t *testing.T) {
	sock := filepath.Join(t.TempDir(), "fake.sock")
	ln, err := net.Listen("unix", sock)
	if err != nil {
		t.Fatalf("listen unix: %v", err)
	}
	defer ln.Close()

	srv := &http.Server{Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/inference" || r.Method != http.MethodPost {
			http.NotFound(w, r)
			return
		}
		if err := r.ParseMultipartForm(1 << 20); err != nil {
			t.Errorf("parse multipart: %v", err)
		}
		if r.FormValue("response_format") != "json" {
			t.Errorf("response_format = %q", r.FormValue("response_format"))
		}
		if r.FormValue("language") != "en" {
			t.Errorf("language = %q", r.FormValue("language"))
		}
		f, _, err := r.FormFile("file")
		if err != nil {
			t.Errorf("missing file: %v", err)
		} else {
			b, _ := io.ReadAll(f)
			if string(b) != "RIFFfake" {
				t.Errorf("audio = %q", b)
			}
		}
		_ = json.NewEncoder(w).Encode(map[string]string{"text": "  And so, my fellow Americans.\n"})
	})}
	go srv.Serve(ln)
	defer srv.Close()

	sp := &serverProc{sockPath: sock, client: unixClient(sock), alive: true, done: make(chan struct{})}
	text, err := sp.transcribe(context.Background(), []byte("RIFFfake"))
	if err != nil {
		t.Fatalf("transcribe: %v", err)
	}
	if text != "And so, my fellow Americans." {
		t.Fatalf("text = %q", text)
	}
}

func TestCleanTranscript(t *testing.T) {
	cases := map[string]string{
		"  hello\n":                  "hello",
		" [BLANK_AUDIO]":             "",
		"hello [BLANK_AUDIO] world\n": "hello world",
	}
	for in, want := range cases {
		if got := cleanTranscript(in); got != want {
			t.Errorf("cleanTranscript(%q) = %q, want %q", in, got, want)
		}
	}
}

// TestWhisperServerIntegration runs the real whisper-server binary against a
// real model and WAV when the environment points at them (skipped otherwise):
//
//	WHISPER_SERVER_BIN=... WHISPER_TEST_MODEL=... WHISPER_TEST_WAV=... go test ./internal/whisper
func TestWhisperServerIntegration(t *testing.T) {
	bin := os.Getenv("WHISPER_SERVER_BIN")
	modelPath := os.Getenv("WHISPER_TEST_MODEL")
	wavPath := os.Getenv("WHISPER_TEST_WAV")
	if bin == "" || modelPath == "" || wavPath == "" {
		t.Skip("set WHISPER_SERVER_BIN, WHISPER_TEST_MODEL and WHISPER_TEST_WAV to run")
	}
	wav, err := os.ReadFile(wavPath)
	if err != nil {
		t.Fatalf("read wav: %v", err)
	}

	dir := t.TempDir()
	if err := os.Symlink(modelPath, filepath.Join(dir, "ggml-small.en.bin")); err != nil {
		t.Fatalf("symlink model: %v", err)
	}
	m := NewManager(dir, bin)
	m.startupTimeout = 60 * time.Second

	ctx, cancel := context.WithTimeout(context.Background(), 90*time.Second)
	defer cancel()
	text, err := m.Transcribe(ctx, wav)
	if err != nil {
		t.Fatalf("Transcribe: %v", err)
	}
	if !strings.Contains(strings.ToLower(text), "fellow americans") {
		t.Fatalf("unexpected transcript: %q", text)
	}
	t.Logf("transcript: %q", text)
}

func TestDeleteRefusesTheSelectedModel(t *testing.T) {
	dir := t.TempDir()
	m := NewManager(dir, "no-bin")
	if err := os.WriteFile(filepath.Join(dir, "ggml-tiny.en.bin"), []byte("fake model"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := m.Select("tiny.en"); err != nil {
		t.Fatalf("Select: %v", err)
	}
	if err := m.Delete("tiny.en"); err == nil {
		t.Fatal("Delete removed the model that is currently selected")
	}
	if err := m.Select("base.en"); err != nil {
		t.Fatalf("Select other: %v", err)
	}
	if err := m.Delete("tiny.en"); err != nil {
		t.Fatalf("Delete after switching selection: %v", err)
	}
}
