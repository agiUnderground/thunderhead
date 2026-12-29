package whisper

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"mime/multipart"
	"net"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"
)

// serverProc is one running whisper-server process bound to a unix socket.
type serverProc struct {
	modelID  string
	sockPath string
	cmd      *exec.Cmd
	client   *http.Client

	alive    bool
	exitErr  error
	done     chan struct{}
	stopOnce sync.Once
}

// ensureServer returns a running whisper-server for the model, starting it if
// needed. Caller holds procMu.
func (m *Manager) ensureServer(model Model) (*serverProc, error) {
	m.mu.Lock()
	sp := m.server
	m.mu.Unlock()
	if sp != nil && sp.modelID == model.ID && sp.isAlive() {
		return sp, nil
	}
	m.stopServer()

	bin := m.resolveBin()
	if bin == "" {
		return nil, errors.New("whisper engine (whisper-server) is not installed on this backend")
	}

	sock := filepath.Join(m.modelsDir, "whisper-server.sock")
	_ = os.Remove(sock)

	// 4 threads is whisper.cpp's default and the fastest choice in practice:
	// its thread pool spins while waiting, so on a busy machine more threads
	// make it slower (measured on this host: 10 s of audio with small.en took
	// 7.3 s with 4 threads, 9.6 s with 2 and 19.5 s with 8).
	const threads = 4
	args := []string{
		"-m", m.modelPath(model),
		"-l", "en", // English only
		"-ng",      // CPU only, never touch a GPU
		"-t", strconv.Itoa(threads),
		"--host", sock,
	}
	cmd := exec.Command(bin, args...)
	cmd.Env = os.Environ()
	setProcAttrs(cmd)

	logPath := filepath.Join(m.modelsDir, "whisper-server.log")
	var logFile *os.File
	var out io.Writer = io.Discard
	if f, err := os.OpenFile(logPath, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0o644); err == nil {
		logFile = f
		out = f
	}
	cmd.Stdout = out
	cmd.Stderr = out

	if err := cmd.Start(); err != nil {
		if logFile != nil {
			logFile.Close()
		}
		return nil, fmt.Errorf("failed to start whisper-server: %w", err)
	}

	sp = &serverProc{
		modelID:  model.ID,
		sockPath: sock,
		cmd:      cmd,
		done:     make(chan struct{}),
		alive:    true,
		client: &http.Client{
			Transport: &http.Transport{
				DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
					d := net.Dialer{Timeout: 5 * time.Second}
					return d.DialContext(ctx, "unix", sock)
				},
				MaxIdleConns:    2,
				IdleConnTimeout: 60 * time.Second,
			},
		},
	}
	go func() {
		sp.exitErr = cmd.Wait()
		sp.alive = false
		close(sp.done)
		if logFile != nil {
			logFile.Close()
		}
	}()

	if err := m.waitReady(sp); err != nil {
		sp.stop()
		return nil, err
	}

	m.mu.Lock()
	m.server = sp
	m.mu.Unlock()
	return sp, nil
}

// waitReady polls the server's /health endpoint until the model is loaded.
func (m *Manager) waitReady(sp *serverProc) error {
	timeout := m.startupTimeout
	if timeout <= 0 {
		timeout = 120 * time.Second
	}
	deadline := time.Now().Add(timeout)
	for {
		if !sp.isAlive() {
			return fmt.Errorf("whisper-server exited during startup: %v", sp.err())
		}
		ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
		req, _ := http.NewRequestWithContext(ctx, http.MethodGet, "http://whisper/health", nil)
		resp, err := sp.client.Do(req)
		if err == nil {
			io.Copy(io.Discard, resp.Body)
			resp.Body.Close()
			cancel()
			if resp.StatusCode == http.StatusOK {
				return nil
			}
		} else {
			cancel()
		}
		if time.Now().After(deadline) {
			return fmt.Errorf("timed out waiting for whisper-server to load the model (%s)", sp.modelID)
		}
		select {
		case <-sp.done:
			return fmt.Errorf("whisper-server exited during startup: %v", sp.err())
		case <-time.After(75 * time.Millisecond):
		}
	}
}

func (sp *serverProc) isAlive() bool {
	if sp == nil || !sp.alive {
		return false
	}
	select {
	case <-sp.done:
		return false
	default:
		return true
	}
}

func (sp *serverProc) err() error {
	select {
	case <-sp.done:
		if sp.exitErr != nil {
			return sp.exitErr
		}
		return errors.New("process exited")
	default:
		return nil
	}
}

func (sp *serverProc) stop() {
	sp.stopOnce.Do(func() {
		if sp.cmd != nil && sp.cmd.Process != nil && sp.isAlive() {
			_ = sp.cmd.Process.Signal(os.Interrupt)
			select {
			case <-sp.done:
			case <-time.After(1500 * time.Millisecond):
				_ = sp.cmd.Process.Kill()
				<-sp.done
			}
		}
		_ = os.Remove(sp.sockPath)
	})
}

// stopServer stops the current whisper-server, if any. Caller holds procMu.
func (m *Manager) stopServer() {
	m.mu.Lock()
	sp := m.server
	m.server = nil
	m.mu.Unlock()
	if sp != nil {
		sp.stop()
	}
	_ = os.Remove(filepath.Join(m.modelsDir, "whisper-server.sock"))
}

// transcribe posts a WAV file to /inference and returns the text.
func (sp *serverProc) transcribe(ctx context.Context, wav []byte) (string, error) {
	var body bytes.Buffer
	mw := multipart.NewWriter(&body)
	fw, err := mw.CreateFormFile("file", "audio.wav")
	if err != nil {
		return "", err
	}
	if _, err := fw.Write(wav); err != nil {
		return "", err
	}
	_ = mw.WriteField("response_format", "json")
	_ = mw.WriteField("language", "en")
	_ = mw.WriteField("temperature", "0.0")
	_ = mw.WriteField("temperature_inc", "0.2")
	_ = mw.WriteField("suppress_nst", "true")
	if err := mw.Close(); err != nil {
		return "", err
	}

	req, err := http.NewRequestWithContext(ctx, http.MethodPost, "http://whisper/inference", &body)
	if err != nil {
		return "", err
	}
	req.Header.Set("Content-Type", mw.FormDataContentType())

	resp, err := sp.client.Do(req)
	if err != nil {
		if !sp.isAlive() {
			return "", fmt.Errorf("whisper-server is not running: %v", sp.err())
		}
		return "", fmt.Errorf("transcription request failed: %w", err)
	}
	defer resp.Body.Close()

	raw, err := io.ReadAll(io.LimitReader(resp.Body, 4<<20))
	if err != nil {
		return "", err
	}
	if resp.StatusCode != http.StatusOK {
		var e struct {
			Error string `json:"error"`
		}
		if json.Unmarshal(raw, &e) == nil && e.Error != "" {
			return "", fmt.Errorf("transcription failed: %s", e.Error)
		}
		return "", fmt.Errorf("transcription failed: HTTP %d: %s", resp.StatusCode, strings.TrimSpace(string(raw)))
	}

	var out struct {
		Text  string `json:"text"`
		Error string `json:"error"`
	}
	if err := json.Unmarshal(raw, &out); err != nil {
		return "", fmt.Errorf("invalid whisper response: %w", err)
	}
	if out.Error != "" {
		return "", fmt.Errorf("transcription failed: %s", out.Error)
	}
	return cleanTranscript(out.Text), nil
}

// cleanTranscript trims whitespace/newlines and drops whisper's non-speech
// annotations such as "[BLANK_AUDIO]" if the model still emits one.
func cleanTranscript(s string) string {
	s = strings.TrimSpace(s)
	if s == "" {
		return ""
	}
	replacer := strings.NewReplacer("[BLANK_AUDIO]", "", "(blank audio)", "", "[ Silence ]", "")
	s = replacer.Replace(s)
	s = strings.Join(strings.Fields(s), " ")
	return strings.TrimSpace(s)
}

// Warmup starts whisper-server for the selected model ahead of the first
// transcription request, so the first words do not wait for the model load.
func (m *Manager) Warmup() {
	m.procMu.Lock()
	defer m.procMu.Unlock()

	id := m.SelectedModel()
	model, ok := FindModel(id)
	if !ok {
		return
	}
	if info, err := os.Stat(m.modelPath(model)); err != nil || info.IsDir() || info.Size() == 0 {
		return
	}
	if m.resolveBin() == "" {
		return
	}
	if _, err := m.ensureServer(model); err != nil {
		log.Printf("whisper: warm-up failed: %v", err)
	}
}
