package main

import (
	"flag"
	"log"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"sync"

	"thunderhead/internal/buildinfo"
	"thunderhead/internal/config"
	"thunderhead/internal/db"
	httpHandlers "thunderhead/internal/http"
	"thunderhead/internal/llm"
	"thunderhead/internal/mouse"
	"thunderhead/internal/screenshot"
	"thunderhead/internal/storage"
	"thunderhead/internal/video"
	"thunderhead/internal/websocket"
	"thunderhead/internal/whisper"
)

func main() {
	flag.Parse()
	log.Printf("Thunderhead backend %s", buildinfo.String())

	// Load optional config file and merge CLI flags
	if err := config.LoadConfig(); err != nil {
		log.Fatalf("Failed to load configuration: %v", err)
	}

	// Initialize persistent storage directories (logs & artifacts)
	if err := storage.InitStorage(); err != nil {
		log.Printf("Warning: Failed to initialize persistent storage: %v", err)
	}

	// Initialize SQLite database for users, workspaces, and inventory.
	// The database was called useless-agent.db before the rename: move it
	// (with its WAL files) to the new name once so existing data is kept.
	dbPath := filepath.Join(config.GetDataDir(), "thunderhead.db")
	migrateLegacyDB(filepath.Join(config.GetDataDir(), "useless-agent.db"), dbPath)
	if err := db.InitDB(dbPath); err != nil {
		log.Fatalf("Failed to initialize SQLite database at %s: %v", dbPath, err)
	}
	log.Printf("SQLite database initialized at %s", dbPath)

	// Disposable containers are purged by docker-controller on its own startup;
	// drop the inventory rows that pointed at them.
	if n, err := db.DeleteAllDisposableServers(); err != nil {
		log.Printf("Warning: could not remove disposable inventory rows: %v", err)
	} else if n > 0 {
		log.Printf("Removed %d disposable inventory row(s) from a previous session", n)
	}

	if err := screenshot.SuppressXGBLogs(); err != nil {
		log.Fatalf("Failed to suppress xgb logs: %v", err)
	}

	// Initialize LLM system
	if err := llm.InitializeLLM(); err != nil {
		log.Fatalf("Failed to initialize LLM: %v", err)
	}

	// Set up stdout interception for log streaming
	if err := setupLogStreaming(); err != nil {
		log.Printf("Warning: Failed to setup log streaming: %v", err)
	}

	// Set up HTTP routes
	mux := http.NewServeMux()
	mux.HandleFunc("/ws", websocket.WSHandler)
	mux.HandleFunc("/ws/video", video.Handler)
	mux.HandleFunc("/screenshot", httpHandlers.ScreenshotHandler)
	mux.HandleFunc("/mouse-input", mouse.MouseInputHandler)
	mux.HandleFunc("/mouse-press", mouse.MousePressHandler)
	mux.HandleFunc("/mouse-release", mouse.MouseReleaseHandler)
	mux.HandleFunc("/mouse-move", mouse.MouseMoveHandler)
	mux.HandleFunc("/mouse-click", mouse.MouseClickHandler)
	mux.HandleFunc("/mouse-scroll", mouse.MouseScrollHandler)
	mux.HandleFunc("/llm-input", httpHandlers.LLMInputHandler)
	mux.HandleFunc("/models", httpHandlers.ModelsHandler)
	mux.HandleFunc("/execution-engines", httpHandlers.ExecutionEnginesHandler)
	mux.HandleFunc("/artifacts", httpHandlers.ArtifactsHandler)
	mux.HandleFunc("/artifacts/", httpHandlers.ArtifactDownloadHandler)
	mux.HandleFunc("/video2", httpHandlers.Video2Handler)
	mux.HandleFunc("/task-cancel", httpHandlers.TaskCancelHandler)
	mux.HandleFunc("/user-assist", httpHandlers.UserAssistHandler)
	mux.HandleFunc("/execution-state", httpHandlers.ExecutionStateHandler)
	mux.HandleFunc("/concept-space/state", httpHandlers.ConceptSpaceStateHandler)
	mux.HandleFunc("/concept-space/frame", httpHandlers.ConceptSpaceFrameHandler)
	mux.HandleFunc("/concept-space/goroutines", httpHandlers.ConceptSpaceGoroutinesHandler)
	mux.HandleFunc("/concept-space/graph", httpHandlers.ConceptSpaceGraphHandler)
	mux.HandleFunc("/concept-space/revisions", httpHandlers.ConceptSpaceRevisionsHandler)
	mux.HandleFunc("/concept-space/observe", httpHandlers.ConceptSpaceObserveHandler)
	mux.HandleFunc("/concept-space/teach", httpHandlers.ConceptSpaceTeachHandler)
	mux.HandleFunc("/concept-space/teach/import", httpHandlers.ConceptSpaceTeachImportHandler)
	mux.HandleFunc("/concept-space/debug", httpHandlers.ConceptSpaceDebugHandler)
	mux.HandleFunc("/concept-space/debug/tunables", httpHandlers.ConceptSpaceDebugTunablesHandler)
	mux.HandleFunc("/concept-space/debug/step", httpHandlers.ConceptSpaceDebugStepHandler)
	mux.HandleFunc("/concept-space/debug/pixels", httpHandlers.ConceptSpaceDebugPixelsHandler)
	mux.HandleFunc("/concept-space/debug/verdict", httpHandlers.ConceptSpaceDebugVerdictHandler)
	mux.HandleFunc("/concept-space/feedback", httpHandlers.ConceptSpaceFeedbackHandler)
	mux.HandleFunc("/concept-space/entropy", httpHandlers.ConceptSpaceEntropySurveyHandler)
	mux.HandleFunc("/concept-space/entropy/region", httpHandlers.ConceptSpaceEntropyRegionHandler)
	mux.HandleFunc("/concept-space/entropy/glyphs", httpHandlers.ConceptSpaceEntropyGlyphsHandler)
	mux.HandleFunc("/concept-space/entropy/reference", httpHandlers.ConceptSpaceEntropyReferenceHandler)
	mux.HandleFunc("/concept-space/evidence", httpHandlers.ConceptSpaceEvidenceHandler)
	mux.HandleFunc("/concept-space/layers", httpHandlers.ConceptSpaceLayersHandler)
	mux.HandleFunc("/concept-space/x11", httpHandlers.ConceptSpaceX11Handler)
	mux.HandleFunc("/concept-space/debug/not-agi", httpHandlers.ConceptSpaceDebugNotAGIHandler)
	mux.HandleFunc("/ping", httpHandlers.PingHandler)
	mux.HandleFunc("/api/version", httpHandlers.VersionHandler)

	// Persistence & Auth API routes
	mux.HandleFunc("/api/auth/register", httpHandlers.AuthRegisterHandler)
	mux.HandleFunc("/api/auth/login", httpHandlers.AuthLoginHandler)
	mux.HandleFunc("/api/auth/me", httpHandlers.AuthMeHandler)
	mux.HandleFunc("/api/auth/logout", httpHandlers.AuthLogoutHandler)
	mux.HandleFunc("/api/user/preferences", httpHandlers.UserPreferencesHandler)
	mux.HandleFunc("/api/workspaces", httpHandlers.WorkspacesHandler)
	mux.HandleFunc("/api/workspaces/", httpHandlers.WorkspaceByIDHandler)
	mux.HandleFunc("/api/inventory", httpHandlers.InventoryHandler)
	mux.HandleFunc("/api/inventory/disposable", httpHandlers.DisposableCreateHandler)
	mux.HandleFunc("/api/inventory/", httpHandlers.InventoryByIDHandler)
	mux.HandleFunc("/api/capabilities", httpHandlers.CapabilitiesHandler)
	mux.HandleFunc("/api/recordings", httpHandlers.RecordingsHandler)
	mux.HandleFunc("/api/whisper/status", httpHandlers.WhisperStatusHandler)
	mux.HandleFunc("/api/whisper/models/", httpHandlers.WhisperModelsHandler)
	mux.HandleFunc("/api/whisper/selection", httpHandlers.WhisperSelectionHandler)
	mux.HandleFunc("/api/transcribe", httpHandlers.TranscribeHandler)

	// Load the selected Whisper model in the background so the first voice
	// transcription does not wait for the model to load.
	go whisper.Default().Warmup()

	bindAddr := net.JoinHostPort(*config.BindIP, strconv.Itoa(*config.BindPORT))
	log.Println("Server running on http://" + bindAddr)

	if err := http.ListenAndServe(bindAddr, httpHandlers.CORSMiddleware(mux)); err != nil {
		log.Fatal("Server error:", err)
	}
}

// migrateLegacyDB renames the pre-rename database (and its -wal/-shm files)
// to the new name when the new file does not exist yet. If both exist, the new
// one wins and the old file is left untouched.
func migrateLegacyDB(legacyPath, dbPath string) {
	if _, err := os.Stat(dbPath); err == nil {
		return
	}
	if _, err := os.Stat(legacyPath); err != nil {
		return
	}
	for _, suffix := range []string{"", "-wal", "-shm"} {
		from, to := legacyPath+suffix, dbPath+suffix
		if _, err := os.Stat(from); err != nil {
			continue
		}
		if err := os.Rename(from, to); err != nil {
			log.Printf("Warning: could not rename %s to %s: %v", from, to, err)
			return
		}
	}
	log.Printf("Migrated database %s -> %s", legacyPath, dbPath)
}

// setupLogStreaming creates a custom logger that duplicates output to both stdout and WebSocket clients
func setupLogStreaming() error {
	// Create a custom writer that sends to both stdout and WebSocket
	logWriter := &LogWriter{
		original: os.Stdout,
	}

	// Replace the standard logger with our custom one
	log.SetOutput(logWriter)
	log.SetFlags(log.LstdFlags)

	return nil
}

// LogWriter is a custom writer that duplicates writes to both original stdout and WebSocket clients
type LogWriter struct {
	original *os.File
	mu       sync.Mutex
}

func (lw *LogWriter) Write(p []byte) (n int, err error) {
	lw.mu.Lock()
	defer lw.mu.Unlock()

	// Write to original stdout
	n, err = lw.original.Write(p)
	if err != nil {
		return n, err
	}

	// Filter out empty or problematic log lines before sending to WebSocket clients
	logData := string(p)

	// Skip empty lines
	if len(strings.TrimSpace(logData)) == 0 {
		return n, nil
	}

	// Skip lines that are just separators (like "====" or "ASK ===")
	trimmed := strings.TrimSpace(logData)
	if strings.HasPrefix(trimmed, "===") && len(trimmed) <= 10 {
		return n, nil
	}

	// Skip lines containing "ASK ===" pattern
	if strings.Contains(logData, "ASK ===") {
		return n, nil
	}

	// Send to WebSocket clients and persistent session log file (non-blocking)
	go func() {
		websocket.SendLogMessage(logData)
		storage.WriteSessionLog(logData)
	}()

	return n, nil
}
