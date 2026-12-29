package whisper

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"thunderhead/internal/config"
)

// settingsFile is the name of the small JSON file (next to the models) that
// remembers which model the user selected.
const settingsFile = "settings.json"

// ModelStatus is one catalog model plus its local state, as reported to the UI.
type ModelStatus struct {
	ID              string  `json:"id"`
	Name            string  `json:"name"`
	SizeBytes       int64   `json:"sizeBytes"`
	Downloaded      bool    `json:"downloaded"`
	DownloadedBytes int64   `json:"downloadedBytes"`
	Downloading     bool    `json:"downloading"`
	Progress        float64 `json:"progress"` // 0..1 while downloading
	Error           string  `json:"error,omitempty"`
}

// Status is the whole whisper state shown in Settings → Voice.
type Status struct {
	Models      []ModelStatus `json:"models"`
	Selected    string        `json:"selected"`
	EngineReady bool          `json:"engineReady"`
	EnginePath  string        `json:"enginePath,omitempty"`
}

type downloadState struct {
	active bool
	done   int64
	total  int64
	err    string
	cancel context.CancelFunc
}

// Manager owns the whisper models on disk, the selected model, downloads and
// the lazily started whisper-server process.
type Manager struct {
	modelsDir string
	binPath   string

	mu        sync.Mutex // protects selected/selectedLoaded, downloads, server
	selected  string
	selectedOK bool
	downloads map[string]*downloadState
	server    *serverProc

	procMu sync.Mutex // serializes server start/stop and transcription

	httpClient    *http.Client // used for model downloads
	modelURL      func(Model) string
	startupTimeout time.Duration
}

// NewManager builds a manager rooted at modelsDir (created on demand). binPath
// is the whisper-server executable; an empty value falls back to $PATH.
func NewManager(modelsDir, binPath string) *Manager {
	if binPath == "" {
		binPath = os.Getenv("WHISPER_SERVER_BIN")
	}
	if binPath == "" {
		binPath = "whisper-server"
	}
	return &Manager{
		modelsDir:      modelsDir,
		binPath:        binPath,
		downloads:      make(map[string]*downloadState),
		httpClient:     &http.Client{},
		modelURL:       func(m Model) string { return m.URL },
		startupTimeout: 120 * time.Second,
	}
}

var (
	defaultOnce sync.Once
	defaultMgr  *Manager
)

// Default returns the process-wide manager rooted at <data-dir>/models/whisper.
func Default() *Manager {
	defaultOnce.Do(func() {
		defaultMgr = NewManager(filepath.Join(config.GetDataDir(), "models", "whisper"), "")
	})
	return defaultMgr
}

// SetDefault replaces the process-wide manager (used by tests).
func SetDefault(m *Manager) {
	defaultOnce.Do(func() {})
	defaultMgr = m
}

// ModelsDir returns the directory holding the model files.
func (m *Manager) ModelsDir() string { return m.modelsDir }

func (m *Manager) modelPath(model Model) string {
	return filepath.Join(m.modelsDir, model.fileName())
}

// SelectedModel returns the currently selected model id.
func (m *Manager) SelectedModel() string {
	m.mu.Lock()
	defer m.mu.Unlock()
	return m.selectedLocked()
}

// selectedLocked lazily reads the selection from settings.json (default:
// small.en). Caller holds m.mu.
func (m *Manager) selectedLocked() string {
	if !m.selectedOK {
		m.selectedOK = true
		m.selected = DefaultModelID
		data, err := os.ReadFile(filepath.Join(m.modelsDir, settingsFile))
		if err == nil {
			var s struct {
				Selected string `json:"selected"`
			}
			if json.Unmarshal(data, &s) == nil {
				if _, ok := FindModel(s.Selected); ok {
					m.selected = s.Selected
				}
			}
		}
	}
	return m.selected
}

// resolveBin returns the whisper-server path if it exists.
func (m *Manager) resolveBin() string {
	if strings.ContainsRune(m.binPath, os.PathSeparator) {
		if st, err := os.Stat(m.binPath); err == nil && !st.IsDir() {
			return m.binPath
		}
		return ""
	}
	if p, err := exec.LookPath(m.binPath); err == nil {
		return p
	}
	return ""
}

// Status reports the catalog, the local state of every model and whether the
// whisper engine binary is available.
func (m *Manager) Status() Status {
	m.mu.Lock()
	defer m.mu.Unlock()

	st := Status{Selected: m.selectedLocked()}
	if bin := m.resolveBin(); bin != "" {
		st.EngineReady = true
		st.EnginePath = bin
	}
	for _, model := range Catalog {
		ms := ModelStatus{ID: model.ID, Name: model.Name, SizeBytes: model.SizeBytes}
		path := m.modelPath(model)
		if info, err := os.Stat(path); err == nil && !info.IsDir() && info.Size() > 0 {
			ms.Downloaded = true
			ms.DownloadedBytes = info.Size()
		}
		if d, ok := m.downloads[model.ID]; ok {
			ms.Downloading = d.active
			ms.DownloadedBytes = d.done
			ms.Error = d.err
			total := d.total
			if total <= 0 {
				total = model.SizeBytes
			}
			if total > 0 {
				ms.Progress = float64(d.done) / float64(total)
				if ms.Progress > 1 {
					ms.Progress = 1
				}
			}
		}
		st.Models = append(st.Models, ms)
	}
	return st
}

// Select persists the selected model and stops the running whisper-server so
// the next transcription loads the new model.
func (m *Manager) Select(id string) error {
	if _, ok := FindModel(id); !ok {
		return ErrUnknownModel(id)
	}
	m.procMu.Lock()
	defer m.procMu.Unlock()

	m.mu.Lock()
	m.selected = id
	m.selectedOK = true
	m.mu.Unlock()

	if err := m.saveSettings(id); err != nil {
		return err
	}
	m.stopServer()
	// Start loading the newly selected model right away, in the background.
	go m.Warmup()
	return nil
}

func (m *Manager) saveSettings(selected string) error {
	if err := os.MkdirAll(m.modelsDir, 0o755); err != nil {
		return err
	}
	data, err := json.MarshalIndent(struct {
		Selected string `json:"selected"`
	}{Selected: selected}, "", "  ")
	if err != nil {
		return err
	}
	tmp := filepath.Join(m.modelsDir, settingsFile+".tmp")
	if err := os.WriteFile(tmp, append(data, '\n'), 0o644); err != nil {
		return err
	}
	return os.Rename(tmp, filepath.Join(m.modelsDir, settingsFile))
}

// StartDownload starts downloading a model in the background. It is a no-op
// if the model is already downloaded or already downloading.
func (m *Manager) StartDownload(id string) error {
	model, ok := FindModel(id)
	if !ok {
		return ErrUnknownModel(id)
	}
	if err := os.MkdirAll(m.modelsDir, 0o755); err != nil {
		return err
	}

	m.mu.Lock()
	if info, err := os.Stat(m.modelPath(model)); err == nil && !info.IsDir() && info.Size() > 0 {
		m.mu.Unlock()
		return nil
	}
	if d, ok := m.downloads[id]; ok && d.active {
		m.mu.Unlock()
		return nil
	}
	ctx, cancel := context.WithCancel(context.Background())
	d := &downloadState{active: true, total: model.SizeBytes, cancel: cancel}
	m.downloads[id] = d
	m.mu.Unlock()

	go m.download(ctx, model, d)
	return nil
}

// CancelDownload stops an in-flight download, if any, and removes the partial
// file.
func (m *Manager) CancelDownload(id string) {
	m.mu.Lock()
	if d, ok := m.downloads[id]; ok && d.active {
		d.cancel()
		delete(m.downloads, id)
	}
	m.mu.Unlock()
}

func (m *Manager) download(ctx context.Context, model Model, d *downloadState) {
	finish := func(err error) {
		m.mu.Lock()
		d.active = false
		if err != nil {
			d.err = err.Error()
		} else {
			delete(m.downloads, model.ID)
		}
		m.mu.Unlock()
		if err != nil && !errors.Is(err, context.Canceled) {
			log.Printf("whisper: download of %s failed: %v", model.ID, err)
		}
	}

	req, err := http.NewRequestWithContext(ctx, http.MethodGet, m.modelURL(model), nil)
	if err != nil {
		finish(err)
		return
	}
	req.Header.Set("User-Agent", "thunderhead-whisper")
	resp, err := m.httpClient.Do(req)
	if err != nil {
		finish(err)
		return
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		finish(fmt.Errorf("model download failed: %s", resp.Status))
		return
	}
	if resp.ContentLength > 0 {
		m.mu.Lock()
		d.total = resp.ContentLength
		m.mu.Unlock()
	}

	partPath := m.modelPath(model) + ".part"
	f, err := os.Create(partPath)
	if err != nil {
		finish(err)
		return
	}

	pw := &progressWriter{ctx: ctx, w: f, onWrite: func(n int) {
		m.mu.Lock()
		d.done += int64(n)
		m.mu.Unlock()
	}}
	_, copyErr := io.CopyBuffer(pw, resp.Body, make([]byte, 256*1024))
	closeErr := f.Close()
	if copyErr == nil {
		copyErr = closeErr
	}
	if copyErr == nil && ctx.Err() != nil {
		copyErr = ctx.Err()
	}
	if copyErr != nil {
		os.Remove(partPath)
		finish(copyErr)
		return
	}
	if err := os.Rename(partPath, m.modelPath(model)); err != nil {
		os.Remove(partPath)
		finish(err)
		return
	}
	finish(nil)
}

type progressWriter struct {
	ctx     context.Context
	w       io.Writer
	onWrite func(int)
}

func (p *progressWriter) Write(b []byte) (int, error) {
	if err := p.ctx.Err(); err != nil {
		return 0, err
	}
	n, err := p.w.Write(b)
	if n > 0 {
		p.onWrite(n)
	}
	return n, err
}

// Delete removes a downloaded model (and cancels an in-flight download). The
// model currently selected for voice input cannot be deleted: select another
// model first. If whisper-server is using the model it is stopped first.
func (m *Manager) Delete(id string) error {
	model, ok := FindModel(id)
	if !ok {
		return ErrUnknownModel(id)
	}
	if m.SelectedModel() == id {
		return fmt.Errorf("model %q is currently selected for voice input — choose another model first", id)
	}
	m.CancelDownload(id)

	m.procMu.Lock()
	defer m.procMu.Unlock()

	m.mu.Lock()
	sp := m.server
	m.mu.Unlock()
	if sp != nil && sp.modelID == id {
		m.stopServer()
	}

	if err := os.Remove(m.modelPath(model)); err != nil && !os.IsNotExist(err) {
		return err
	}
	os.Remove(m.modelPath(model) + ".part")
	return nil
}

// Transcribe sends a PCM WAV (16-bit mono, ideally 16 kHz) to whisper-server
// and returns the transcribed text. English only, CPU only.
func (m *Manager) Transcribe(ctx context.Context, wav []byte) (string, error) {
	if len(wav) == 0 {
		return "", errors.New("empty audio")
	}
	m.procMu.Lock()
	defer m.procMu.Unlock()

	id := m.SelectedModel()
	model, ok := FindModel(id)
	if !ok {
		return "", ErrUnknownModel(id)
	}
	if info, err := os.Stat(m.modelPath(model)); err != nil || info.IsDir() || info.Size() == 0 {
		return "", fmt.Errorf("whisper model %q is not downloaded — open Settings → Voice and download it", id)
	}

	sp, err := m.ensureServer(model)
	if err != nil {
		return "", err
	}
	return sp.transcribe(ctx, wav)
}
