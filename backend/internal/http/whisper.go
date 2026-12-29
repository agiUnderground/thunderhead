package http

import (
	"encoding/json"
	"io"
	"net/http"
	"strings"
	"time"

	"thunderhead/internal/whisper"
)

// getWhisperManager returns the process-wide whisper manager; tests override it.
var getWhisperManager = whisper.Default

// SetWhisperManager replaces the whisper manager used by the voice endpoints
// (used by tests).
func SetWhisperManager(m *whisper.Manager) {
	getWhisperManager = func() *whisper.Manager { return m }
}

// maxTranscribeAudioBytes caps one audio chunk posted to /api/transcribe.
// 16 kHz mono 16-bit PCM is 32 KB/s, so 32 MiB is far more than a single
// utterance (even the largest window the UI ever sends).
const maxTranscribeAudioBytes = 32 << 20

// WhisperStatusHandler handles GET /api/whisper/status: the English-only
// whisper.cpp model catalog, which models are downloaded, which one is
// selected and whether the engine binary is present.
func WhisperStatusHandler(w http.ResponseWriter, r *http.Request) {
	if _, _, ok := requireAuth(w, r); !ok {
		return
	}
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	writeJSON(w, http.StatusOK, getWhisperManager().Status())
}

// WhisperModelsHandler handles /api/whisper/models/{id} (DELETE) and
// /api/whisper/models/{id}/download (POST), /cancel (POST).
func WhisperModelsHandler(w http.ResponseWriter, r *http.Request) {
	if _, _, ok := requireAuth(w, r); !ok {
		return
	}
	rest := strings.Trim(strings.TrimPrefix(r.URL.Path, "/api/whisper/models/"), "/")
	parts := strings.Split(rest, "/")
	if len(parts) == 0 || parts[0] == "" {
		writeJSONError(w, http.StatusNotFound, "Whisper model id required")
		return
	}
	id := parts[0]
	mgr := getWhisperManager()

	if len(parts) == 2 {
		switch parts[1] {
		case "download":
			if r.Method != http.MethodPost {
				writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
				return
			}
			if _, exists := whisper.FindModel(id); !exists {
				writeJSONError(w, http.StatusNotFound, whisper.ErrUnknownModel(id).Error())
				return
			}
			if err := mgr.StartDownload(id); err != nil {
				writeJSONError(w, http.StatusBadRequest, err.Error())
				return
			}
			writeJSON(w, http.StatusAccepted, mgr.Status())
			return
		case "cancel":
			if r.Method != http.MethodPost {
				writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
				return
			}
			mgr.CancelDownload(id)
			writeJSON(w, http.StatusOK, mgr.Status())
			return
		default:
			writeJSONError(w, http.StatusNotFound, "Not found")
			return
		}
	}
	if len(parts) != 1 {
		writeJSONError(w, http.StatusNotFound, "Not found")
		return
	}

	switch r.Method {
	case http.MethodDelete:
		if _, exists := whisper.FindModel(id); !exists {
			writeJSONError(w, http.StatusNotFound, whisper.ErrUnknownModel(id).Error())
			return
		}
		if err := mgr.Delete(id); err != nil {
			writeJSONError(w, http.StatusConflict, err.Error())
			return
		}
		writeJSON(w, http.StatusOK, mgr.Status())
	default:
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
	}
}

// WhisperSelectionHandler handles PUT /api/whisper/selection: choose the model
// used for voice input. The model must still be downloaded (the UI shows a
// Download button when it is not).
func WhisperSelectionHandler(w http.ResponseWriter, r *http.Request) {
	if _, _, ok := requireAuth(w, r); !ok {
		return
	}
	if r.Method != http.MethodPut {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	var req struct {
		Model string `json:"model"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeJSONError(w, http.StatusBadRequest, "Invalid JSON payload")
		return
	}
	mgr := getWhisperManager()
	if err := mgr.Select(strings.TrimSpace(req.Model)); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, mgr.Status())
}

// TranscribeHandler handles POST /api/transcribe: one short WAV recording
// (16-bit mono PCM; the UI sends 16 kHz) transcribed locally by whisper.cpp.
func TranscribeHandler(w http.ResponseWriter, r *http.Request) {
	if _, _, ok := requireAuth(w, r); !ok {
		return
	}
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	r.Body = http.MaxBytesReader(w, r.Body, maxTranscribeAudioBytes)
	if err := r.ParseMultipartForm(4 << 20); err != nil {
		writeJSONError(w, http.StatusBadRequest, "Expected multipart form upload: "+err.Error())
		return
	}
	defer r.MultipartForm.RemoveAll()

	file, _, err := r.FormFile("file")
	if err != nil {
		writeJSONError(w, http.StatusBadRequest, "Missing 'file' field: "+err.Error())
		return
	}
	defer file.Close()
	audio, err := io.ReadAll(file)
	if err != nil {
		writeJSONError(w, http.StatusBadRequest, "Failed to read audio: "+err.Error())
		return
	}
	if len(audio) == 0 {
		writeJSONError(w, http.StatusBadRequest, "Empty audio")
		return
	}

	start := time.Now()
	text, err := getWhisperManager().Transcribe(r.Context(), audio)
	if err != nil {
		writeJSONError(w, http.StatusServiceUnavailable, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]interface{}{
		"text":       text,
		"durationMs": time.Since(start).Milliseconds(),
	})
}
