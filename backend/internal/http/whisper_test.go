package http

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"path/filepath"
	"strings"
	"testing"

	"thunderhead/internal/db"
	"thunderhead/internal/whisper"
)

func whisperTestAuth(t *testing.T) string {
	t.Helper()
	if err := db.InitDB(filepath.Join(t.TempDir(), "test.db")); err != nil {
		t.Fatalf("InitDB: %v", err)
	}
	user, err := db.RegisterUser("alice", "secret123")
	if err != nil {
		t.Fatalf("RegisterUser: %v", err)
	}
	sess, err := db.CreateAuthSession(user.ID, db.SessionTTL)
	if err != nil {
		t.Fatalf("CreateAuthSession: %v", err)
	}
	prev := getWhisperManager
	t.Cleanup(func() { getWhisperManager = prev })
	return sess.Token
}

func TestWhisperStatusRequiresAuth(t *testing.T) {
	rec := httptest.NewRecorder()
	WhisperStatusHandler(rec, httptest.NewRequest(http.MethodGet, "/api/whisper/status", nil))
	if rec.Code != http.StatusUnauthorized {
		t.Fatalf("status = %d, want 401", rec.Code)
	}
}

func TestWhisperStatusAndSelection(t *testing.T) {
	token := whisperTestAuth(t)
	SetWhisperManager(whisper.NewManager(t.TempDir(), "no-such-whisper-server"))

	get := func() *httptest.ResponseRecorder {
		req := httptest.NewRequest(http.MethodGet, "/api/whisper/status", nil)
		req.Header.Set("Authorization", "Bearer "+token)
		rec := httptest.NewRecorder()
		WhisperStatusHandler(rec, req)
		return rec
	}
	rec := get()
	if rec.Code != http.StatusOK {
		t.Fatalf("status = %d: %s", rec.Code, rec.Body.String())
	}
	var st whisper.Status
	if err := json.Unmarshal(rec.Body.Bytes(), &st); err != nil {
		t.Fatalf("decode: %v", err)
	}
	if st.Selected != whisper.DefaultModelID || st.EngineReady {
		t.Fatalf("status = %+v", st)
	}
	if len(st.Models) != len(whisper.Catalog) {
		t.Fatalf("models = %d, want %d", len(st.Models), len(whisper.Catalog))
	}

	// Pick another (not downloaded) model: selection is persisted anyway; the
	// UI shows it needs a download.
	req := httptest.NewRequest(http.MethodPut, "/api/whisper/selection", strings.NewReader(`{"model":"tiny.en"}`))
	req.Header.Set("Authorization", "Bearer "+token)
	rec = httptest.NewRecorder()
	WhisperSelectionHandler(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("selection status = %d: %s", rec.Code, rec.Body.String())
	}
	if err := json.Unmarshal(rec.Body.Bytes(), &st); err != nil {
		t.Fatalf("decode: %v", err)
	}
	if st.Selected != "tiny.en" {
		t.Fatalf("selected = %q, want tiny.en", st.Selected)
	}

	// Unknown models are rejected.
	req = httptest.NewRequest(http.MethodPut, "/api/whisper/selection", strings.NewReader(`{"model":"nope.en"}`))
	req.Header.Set("Authorization", "Bearer "+token)
	rec = httptest.NewRecorder()
	WhisperSelectionHandler(rec, req)
	if rec.Code != http.StatusBadRequest {
		t.Fatalf("unknown model status = %d, want 400", rec.Code)
	}
}

func TestWhisperModelRoutesValidate(t *testing.T) {
	token := whisperTestAuth(t)
	SetWhisperManager(whisper.NewManager(t.TempDir(), "no-such-whisper-server"))

	req := httptest.NewRequest(http.MethodPost, "/api/whisper/models/nope.en/download", nil)
	req.Header.Set("Authorization", "Bearer "+token)
	rec := httptest.NewRecorder()
	WhisperModelsHandler(rec, req)
	if rec.Code != http.StatusNotFound {
		t.Fatalf("unknown download status = %d, want 404", rec.Code)
	}

	// Deleting a model that was never downloaded is a clean no-op.
	req = httptest.NewRequest(http.MethodDelete, "/api/whisper/models/tiny.en", nil)
	req.Header.Set("Authorization", "Bearer "+token)
	rec = httptest.NewRecorder()
	WhisperModelsHandler(rec, req)
	if rec.Code != http.StatusOK {
		t.Fatalf("delete status = %d: %s", rec.Code, rec.Body.String())
	}

	req = httptest.NewRequest(http.MethodGet, "/api/whisper/models/tiny.en", nil)
	req.Header.Set("Authorization", "Bearer "+token)
	rec = httptest.NewRecorder()
	WhisperModelsHandler(rec, req)
	if rec.Code != http.StatusMethodNotAllowed {
		t.Fatalf("GET model status = %d, want 405", rec.Code)
	}
}

func TestTranscribeRequiresAudio(t *testing.T) {
	token := whisperTestAuth(t)
	SetWhisperManager(whisper.NewManager(t.TempDir(), "no-such-whisper-server"))

	req := httptest.NewRequest(http.MethodPost, "/api/transcribe", strings.NewReader(""))
	req.Header.Set("Authorization", "Bearer "+token)
	req.Header.Set("Content-Type", "multipart/form-data; boundary=xyz")
	rec := httptest.NewRecorder()
	TranscribeHandler(rec, req)
	if rec.Code != http.StatusBadRequest {
		t.Fatalf("status = %d, want 400: %s", rec.Code, rec.Body.String())
	}
}
