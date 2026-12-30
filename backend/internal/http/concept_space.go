package http

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"image"
	"image/jpeg"
	"image/png"
	"net/http"
	"runtime"
	"strconv"
	"strings"
	"time"

	conceptspace "thunderhead/internal/execution-engine/concept-space/v1"

	xdraw "golang.org/x/image/draw"
)

// conceptSpace returns the process-wide concept space or writes an error.
func conceptSpace(w http.ResponseWriter) (*conceptspace.Space, bool) {
	s, err := conceptspace.Default()
	if err != nil {
		writeJSONError(w, http.StatusInternalServerError, fmt.Sprintf("concept space unavailable: %v", err))
		return nil, false
	}
	return s, true
}

// ConceptSpaceStateHandler handles GET /concept-space/state: the live
// snapshot, recent episodes and the catalog summary.
func ConceptSpaceStateHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	var ms runtime.MemStats
	runtime.ReadMemStats(&ms)
	writeJSON(w, http.StatusOK, map[string]interface{}{
		"snapshot":     s.Snapshot(nil),
		"episodes":     s.RecentEpisodes(30),
		"probers":      s.Registry().List(),
		"conceptCount": s.Graph().ConceptCount(),
		"revisions":    s.Revisions().Stats(),
		"memory": map[string]interface{}{
			"heapAllocMB": ms.HeapAlloc / 1048576, "heapSysMB": ms.HeapSys / 1048576, "sysMB": ms.Sys / 1048576,
			"objects": ms.HeapObjects, "goroutines": runtime.NumGoroutine(), "framesKept": s.FramesKept(),
		},
	})
}

// ConceptSpaceGoroutinesHandler handles GET /concept-space/goroutines: a
// stack dump of every goroutine, for finding leaks.
func ConceptSpaceGoroutinesHandler(w http.ResponseWriter, r *http.Request) {
	buf := make([]byte, 1<<20)
	n := runtime.Stack(buf, true)
	w.Header().Set("Content-Type", "text/plain; charset=utf-8")
	_, _ = w.Write(buf[:n])
}

// ConceptSpaceFrameHandler handles GET /concept-space/frame?id=N: a JPEG of
// the observation (the latest frame when id is omitted). With overlay=1 the
// frame carries what the probers saw (evidence areas per prober, and the
// pixels they read with pixels=1); with live=1 the overlays of the latest
// observation are drawn over a fresh capture (so the engine view is the
// screen right now), and a new full observation is started in the background
// when the latest one is older than maxAge — the request never waits for it.
func ConceptSpaceFrameHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	q := r.URL.Query()
	live := q.Get("live") == "1"
	overlay := q.Get("overlay") == "1"
	if live {
		maxAge := 500 * time.Millisecond
		if v, err := strconv.Atoi(q.Get("maxAge")); err == nil && v >= 60 {
			maxAge = time.Duration(v) * time.Millisecond
		}
		s.RefreshObservationAsync(maxAge)
	}
	obs := s.LatestFrame()
	if id := q.Get("id"); id != "" {
		if n, err := strconv.ParseInt(id, 10, 64); err == nil {
			if f := s.Frame(n); f != nil {
				obs = f
			}
		}
	}
	// The live engine view has a frame even before the first observation has
	// landed (the fresh capture alone, no overlays yet).
	if obs == nil && !(live && overlay) {
		writeJSONError(w, http.StatusNotFound, "no observation yet")
		return
	}
	var data []byte
	var err error
	switch {
	case overlay && live:
		img, lerr := s.LiveOverlayImage(q.Get("pixels") == "1")
		if lerr != nil {
			writeJSONError(w, http.StatusInternalServerError, lerr.Error())
			return
		}
		var buf bytes.Buffer
		if err = jpeg.Encode(&buf, img, &jpeg.Options{Quality: 70}); err == nil {
			data = buf.Bytes()
		}
	case overlay:
		data, err = s.Overlay(q.Get("pixels") == "1")
	default:
		data, err = obs.Thumbnail(960)
	}
	if err != nil {
		writeJSONError(w, http.StatusInternalServerError, err.Error())
		return
	}
	// ?crop=x0,y0,x1,y1[&scale=N]: a region of the frame as PNG, enlarged —
	// the close look at what the detectors drew (a header, a button).
	if crop := r.URL.Query().Get("crop"); crop != "" {
		var c [4]int
		if _, err := fmt.Sscanf(crop, "%d,%d,%d,%d", &c[0], &c[1], &c[2], &c[3]); err == nil {
			img, _, err := image.Decode(bytes.NewReader(data))
			if err == nil {
				scale := 1
				if v, err := strconv.Atoi(r.URL.Query().Get("scale")); err == nil && v > 1 && v <= 8 {
					scale = v
				}
				cr := image.Rect(max(0, c[0]), max(0, c[1]), min(img.Bounds().Dx(), c[2]), min(img.Bounds().Dy(), c[3])).Intersect(img.Bounds())
				if !cr.Empty() {
					dst := image.NewRGBA(image.Rect(0, 0, cr.Dx()*scale, cr.Dy()*scale))
					xdraw.NearestNeighbor.Scale(dst, dst.Bounds(), img, cr, xdraw.Over, nil)
					var buf bytes.Buffer
					if err := png.Encode(&buf, dst); err == nil {
						w.Header().Set("Content-Type", "image/png")
						w.Header().Set("Cache-Control", "no-store")
						w.Write(buf.Bytes())
						return
					}
				}
			}
		}
	}
	w.Header().Set("Content-Type", "image/jpeg")
	w.Header().Set("Cache-Control", "no-store")
	if obs != nil {
		w.Header().Set("X-Frame-Id", strconv.FormatInt(obs.ID, 10))
		w.Header().Set("X-Frame-Width", strconv.Itoa(obs.W))
		w.Header().Set("X-Frame-Height", strconv.Itoa(obs.H))
	}
	w.Write(data)
}

// ConceptSpaceGraphHandler handles GET /concept-space/graph?concept=ID&depth=N:
// the concept neighborhood with effective probabilities, plus the concept's
// full state when "detail" is requested.
func ConceptSpaceGraphHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	q := r.URL.Query()
	if q.Get("all") == "1" {
		writeJSON(w, http.StatusOK, s.AllView())
		return
	}
	conceptID := q.Get("concept")
	depth := 2
	if d, err := strconv.Atoi(q.Get("depth")); err == nil && d > 0 && d <= 4 {
		depth = d
	}
	resp := map[string]interface{}{"graph": s.GraphView(conceptID, depth)}
	if detail := s.ConceptDetail(resp["graph"].(map[string]interface{})["root"].(string)); detail != nil {
		resp["detail"] = detail
	}
	writeJSON(w, http.StatusOK, resp)
}

// ConceptSpaceObserveHandler handles POST /concept-space/observe[?concept=ID]:
// one full observation of the live screen (salient concepts plus the optional
// concept), without acting.
func ConceptSpaceObserveHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 20*time.Second)
	defer cancel()
	s.StartSentinel(conceptspace.HostCapture, conceptspace.DefaultSentinelConfig())
	rn := conceptspace.NewRunner(conceptspace.RunnerDeps{
		Space: s, Capture: conceptspace.HostCapture, Cursor: conceptspace.HostCursor, Windows: conceptspace.HostWindows,
	})
	if err := rn.ObserveOnce(ctx, r.URL.Query().Get("concept")); err != nil {
		writeJSONError(w, http.StatusBadGateway, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, s.Snapshot(nil))
}

// ConceptSpaceTeachHandler handles POST /concept-space/teach: stores the
// pixel pattern of a rectangle of the latest observation as a concept's
// example ("this icon is the file manager").
//
//	{"concept":"desktop.file-manager","rect":{"x0":920,"y0":1035,"x1":952,"y1":1078}}
func ConceptSpaceTeachHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	var req struct {
		Concept string `json:"concept"`
		Rect    struct {
			X0 int `json:"x0"`
			Y0 int `json:"y0"`
			X1 int `json:"x1"`
			Y1 int `json:"y1"`
		} `json:"rect"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeJSONError(w, http.StatusBadRequest, "Invalid JSON payload")
		return
	}
	if req.Concept == "" || req.Rect.X1 <= req.Rect.X0 || req.Rect.Y1 <= req.Rect.Y0 {
		writeJSONError(w, http.StatusBadRequest, "concept and a non-empty rect are required")
		return
	}
	obs := s.LatestFrame()
	if obs == nil {
		ctx, cancel := context.WithTimeout(r.Context(), 10*time.Second)
		defer cancel()
		img, err := conceptspace.HostCapture(ctx)
		if err != nil {
			writeJSONError(w, http.StatusBadGateway, err.Error())
			return
		}
		obs = s.NewObservation(img, "", image.Point{}, false, 0)
	}
	rect := conceptspace.Rect{X0: req.Rect.X0, Y0: req.Rect.Y0, X1: req.Rect.X1, Y1: req.Rect.Y1}
	if err := s.TeachFrame(req.Concept, obs, rect); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	if err := s.Flush(); err != nil {
		writeJSONError(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]interface{}{"result": "taught", "concept": req.Concept, "patterns": s.CountPrototypes(req.Concept)})
}

// ConceptSpaceTeachImportHandler handles POST /concept-space/teach/import:
// learns from the labeled examples in the samples directory.
func ConceptSpaceTeachImportHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	dir := s.SamplesDir()
	if dir == "" {
		writeJSONError(w, http.StatusConflict, "no samples directory configured")
		return
	}
	n, err := s.ImportSamples(dir)
	if err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	_ = s.Flush()
	writeJSON(w, http.StatusOK, map[string]interface{}{"result": "imported", "patterns": n, "dir": dir})
}

// ConceptSpaceDebugHandler handles GET /concept-space/debug: the tunables,
// the step state, and what every prober did on the latest frame and where.
func ConceptSpaceDebugHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	writeJSON(w, http.StatusOK, s.Debug())
}

// ConceptSpaceDebugTunablesHandler handles POST /concept-space/debug/tunables:
// applies and persists the tunables (identifyThreshold, hardThreshold,
// maxAnchors, entropySpike, envLearnRate).
func ConceptSpaceDebugTunablesHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	var t conceptspace.Tunables
	if err := json.NewDecoder(r.Body).Decode(&t); err != nil {
		writeJSONError(w, http.StatusBadRequest, "Invalid JSON payload")
		return
	}
	if err := s.SetTunables(t); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, s.Debug())
}

// ConceptSpaceDebugStepHandler handles POST /concept-space/debug/step:
// {"enabled":bool} turns investigation on/off; {"deny":bool} lets a waiting
// engine take one step (deny: refuse the action it was about to take).
func ConceptSpaceDebugStepHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	var req struct {
		Enabled *bool `json:"enabled"`
		Deny    bool  `json:"deny"`
		Step    bool  `json:"step"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeJSONError(w, http.StatusBadRequest, "Invalid JSON payload")
		return
	}
	if req.Enabled != nil {
		s.Step().Set(*req.Enabled)
	}
	if req.Step || req.Deny {
		s.Step().Release(req.Deny)
	}
	writeJSON(w, http.StatusOK, s.Debug())
}

// ConceptSpaceDebugPixelsHandler handles POST /concept-space/debug/pixels:
// {"record":bool} starts/stops recording the individual pixels probers read.
func ConceptSpaceDebugPixelsHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	var req struct {
		Record bool `json:"record"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeJSONError(w, http.StatusBadRequest, "Invalid JSON payload")
		return
	}
	s.SetRecordPixels(req.Record)
	writeJSON(w, http.StatusOK, s.Debug())
}

// ConceptSpaceDebugNotAGIHandler handles POST /concept-space/debug/not-agi:
// {"on":bool} — the engine uses the desktop's own window list (X11 API,
// wmctrl, xdotool) as ground truth to tune its pixel window detection.
func ConceptSpaceDebugNotAGIHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	var req struct {
		On bool `json:"on"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeJSONError(w, http.StatusBadRequest, "Invalid JSON payload")
		return
	}
	if err := s.SetNotAGI(req.On); err != nil {
		writeJSONError(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, s.Debug())
}

// ConceptSpaceDebugVerdictHandler handles POST /concept-space/debug/verdict:
// the operator's judgement of an attempt ({"index":N,"success":bool,"note"}),
// which the engine adopts as if it had verified the outcome itself.
func ConceptSpaceDebugVerdictHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	var req struct {
		Index   int    `json:"index"`
		Success bool   `json:"success"`
		Note    string `json:"note"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil {
		writeJSONError(w, http.StatusBadRequest, "Invalid JSON payload")
		return
	}
	if err := s.ApplyVerdict(req.Index, req.Success, req.Note); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]interface{}{"result": "adopted", "index": req.Index, "success": req.Success})
}

// ConceptSpaceFeedbackHandler handles POST /concept-space/feedback: the
// user's verdict of a finished task ({"taskId":"...","approved":bool}),
// which the engine adopts (ways and recognitions reinforced or weakened).
func ConceptSpaceFeedbackHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	var req struct {
		TaskID   string `json:"taskId"`
		Approved bool   `json:"approved"`
		Note     string `json:"note"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil || strings.TrimSpace(req.TaskID) == "" {
		writeJSONError(w, http.StatusBadRequest, "Invalid JSON payload")
		return
	}
	if err := s.ApplyTaskVerdict(req.TaskID, req.Approved, req.Note); err != nil {
		writeJSONError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]interface{}{"result": "adopted", "taskId": req.TaskID, "approved": req.Approved})
}

// ---- Entropy -------------------------------------------------------------------

// ConceptSpaceEntropySurveyHandler handles GET /concept-space/entropy: the
// entropy map of the latest frame — the areas of high entropy isolated in
// bounding boxes, each with its entropy and the concepts that entropy points
// to (closest first). ?tile=N (tile size), ?step=N (sampling step, the
// granularity), ?min=B (bits) tune the measurement.
func ConceptSpaceEntropySurveyHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	q := r.URL.Query()
	tile, _ := strconv.Atoi(q.Get("tile"))
	step, _ := strconv.Atoi(q.Get("step"))
	minE, _ := strconv.ParseFloat(q.Get("min"), 64)
	if tile <= 0 {
		tile = 64
	}
	if step <= 0 {
		step = 2
	}
	if r.URL.Query().Get("all") == "1" {
		writeJSON(w, http.StatusOK, s.SurveyEntropyAll(r.Context(), nil, tile, step, minE))
		return
	}
	sv := s.SurveyEntropy(r.Context(), nil, tile, step, minE)
	if sv == nil {
		writeJSONError(w, http.StatusServiceUnavailable, "no frame yet")
		return
	}
	writeJSON(w, http.StatusOK, sv)
}

// ConceptSpaceEntropyRegionHandler handles POST /concept-space/entropy/region:
// the entropy of one rectangle of the latest frame
// ({"x0":..,"y0":..,"x1":..,"y1":..,"step":2,"cols":4,"rows":3}): color
// entropy, dual (ink/ground) entropy, ink share, the ink grid (the raw
// arguments of the entropy validator) and the concepts the entropy points to.
func ConceptSpaceEntropyRegionHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	var req struct {
		X0, Y0, X1, Y1 int
		Step           int `json:"step"`
		Cols           int `json:"cols"`
		Rows           int `json:"rows"`
	}
	if err := json.NewDecoder(r.Body).Decode(&req); err != nil || req.X1 <= req.X0 || req.Y1 <= req.Y0 {
		writeJSONError(w, http.StatusBadRequest, "Invalid JSON payload")
		return
	}
	obs := s.LatestFrame()
	if obs == nil {
		writeJSONError(w, http.StatusServiceUnavailable, "no frame yet")
		return
	}
	rect := conceptspace.Rect{X0: req.X0, Y0: req.Y0, X1: req.X1, Y1: req.Y1}
	h, ink := conceptspace.DualEntropy(obs, rect, req.Step, 0)
	if req.Cols <= 0 {
		req.Cols = 4
	}
	if req.Rows <= 0 {
		req.Rows = 3
	}
	writeJSON(w, http.StatusOK, map[string]interface{}{
		"rect":         rect,
		"colorEntropy": conceptspace.RegionEntropy(obs, rect, req.Step),
		"dualEntropy":  h,
		"ink":          ink,
		"granularity":  req.Step,
		"inkGrid":      conceptspace.InkGrid(obs, rect, req.Cols, req.Rows, 0),
		"matches":      s.MatchesForEntropy(rect),
	})
}

// ConceptSpaceEntropyGlyphsHandler handles GET /concept-space/entropy/glyphs:
// every letter of every text label on the latest frame with the entropy
// inside its bounding box, its ink share and the font size the boxes imply.
func ConceptSpaceEntropyGlyphsHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	writeJSON(w, http.StatusOK, map[string]interface{}{"labels": s.GlyphEntropySurvey(r.Context())})
}

// ConceptSpaceEntropyReferenceHandler handles GET /concept-space/entropy/reference:
// the reference glyphs (English letters, digits, symbols rendered with the
// engine's font) with their entropy, and whether entropy alone tells them apart.
func ConceptSpaceEntropyReferenceHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	t, err := conceptspace.GlyphReference()
	if err != nil {
		writeJSONError(w, http.StatusInternalServerError, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, t)
}

// ConceptSpaceX11Handler handles GET /concept-space/x11: the window
// manager snapshot as the engine reads it right now (debugging).
func ConceptSpaceX11Handler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	snap, err := conceptspace.HostWindows(r.Context())
	if err != nil {
		writeJSONError(w, http.StatusBadGateway, err.Error())
		return
	}
	w.Header().Set("Content-Type", "application/json")
	_, _ = w.Write([]byte(snap))
}

// ConceptSpaceLayersHandler handles GET /concept-space/layers: the z-ordered
// layer model of the latest frame (what covers what, visible fragments of a
// split object, menus over working areas, inferred occluded windows). It is
// the machine-readable form of the layer outlines the engine view draws.
func ConceptSpaceLayersHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	obs := s.LatestFrame()
	if obs == nil {
		writeJSONError(w, http.StatusServiceUnavailable, "no frame yet")
		return
	}
	m := obs.Layers()
	writeJSON(w, http.StatusOK, map[string]interface{}{
		"frame": obs.ID, "width": m.W, "height": m.H,
		"layers": m.Layers,
	})
}

// ConceptSpaceEvidenceHandler handles GET /concept-space/evidence: the raw
// evidence of the latest frame (every prober's, before any gating), optionally
// filtered by ?concept= and ?prober= — for finding out why something is not
// recognized.
func ConceptSpaceEvidenceHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	obs := s.LatestProbedFrame()
	if obs == nil {
		writeJSONError(w, http.StatusServiceUnavailable, "no frame yet")
		return
	}
	q := r.URL.Query()
	out := map[string]interface{}{}
	for cid, evs := range obs.RawEvidence() {
		if c := q.Get("concept"); c != "" && c != cid {
			continue
		}
		for _, e := range evs {
			if p := q.Get("prober"); p != "" && p != e.ProberID {
				continue
			}
			out[e.ID] = e
		}
	}
	gated := []string{}
	for _, cid := range []string{"desktop.window", "desktop.window-header", "desktop.label", "desktop.panel", "desktop.menu"} {
		for _, e := range obs.Evidence(cid) {
			gated = append(gated, e.ID)
		}
	}
	writeJSON(w, http.StatusOK, map[string]interface{}{"frame": obs.ID, "evidence": out, "passedGate": gated, "x11": x11Summary(obs)})
}

func x11Summary(obs *conceptspace.Observation) []map[string]any {
	var out []map[string]any
	for _, w := range obs.X11Windows() {
		out = append(out, map[string]any{"title": w.Title, "class": w.Class, "rect": w.Rect, "minimized": w.Minimized})
	}
	return out
}

// ConceptSpaceRevisionsHandler handles GET /concept-space/revisions: the
// version history of concepts and working-memory elements. Every concept
// (its attributes and outgoing structure) and every fact/element of working
// memory is versioned; the handler traverses it:
//
//	?scope=concept&entity=app.firefox&limit=50      history, newest first
//	?scope=concept&entity=app.firefox&version=3     that revision and its state
//	?scope=concept&entity=app.firefox&at=2026-…     the revision at a time
//	?scope=concept&entity=app.firefox&from=2&to=4   what changed between versions
//	?scope=fact&entity=background.color             working-memory fact history
//	?anomalies=1&minAnomaly=0.5                     surprising structure changes
func ConceptSpaceRevisionsHandler(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSONError(w, http.StatusMethodNotAllowed, "Method not allowed")
		return
	}
	s, ok := conceptSpace(w)
	if !ok {
		return
	}
	q := r.URL.Query()
	scope := strings.TrimSpace(q.Get("scope"))
	entity := strings.TrimSpace(q.Get("entity"))
	parseTime := func(v string) time.Time {
		v = strings.TrimSpace(v)
		if v == "" {
			return time.Time{}
		}
		if t, err := time.Parse(time.RFC3339Nano, v); err == nil {
			return t
		}
		if n, err := strconv.ParseInt(v, 10, 64); err == nil {
			return time.Unix(n, 0)
		}
		return time.Time{}
	}
	if v := q.Get("version"); v != "" && scope != "" && entity != "" {
		ver, err := strconv.ParseInt(v, 10, 64)
		if err != nil {
			writeJSONError(w, http.StatusBadRequest, "version must be a number")
			return
		}
		rev, found := s.RevisionVersion(scope, entity, ver)
		body := map[string]interface{}{"scope": scope, "entity": entity, "version": ver, "found": found}
		if found {
			body["revision"] = rev
			body["state"] = s.RevisionStateAt(scope, entity, rev.At)
		}
		writeJSON(w, http.StatusOK, body)
		return
	}
	if v := q.Get("at"); v != "" && scope != "" && entity != "" {
		at := parseTime(v)
		if at.IsZero() {
			writeJSONError(w, http.StatusBadRequest, "at must be RFC3339 or a unix timestamp")
			return
		}
		rev, found := s.RevisionAt(scope, entity, at)
		body := map[string]interface{}{"scope": scope, "entity": entity, "at": at, "found": found}
		if found {
			body["revision"] = rev
			body["state"] = s.RevisionStateAt(scope, entity, at)
		}
		writeJSON(w, http.StatusOK, body)
		return
	}
	if fs, ts := q.Get("from"), q.Get("to"); fs != "" && ts != "" {
		if scope == "" || entity == "" {
			writeJSONError(w, http.StatusBadRequest, "from/to need scope and entity")
			return
		}
		v1, err1 := strconv.ParseInt(fs, 10, 64)
		v2, err2 := strconv.ParseInt(ts, 10, 64)
		if err1 != nil || err2 != nil {
			writeJSONError(w, http.StatusBadRequest, "from and to must be version numbers")
			return
		}
		body := map[string]interface{}{
			"scope": scope, "entity": entity, "from": v1, "to": v2,
			"changes": s.DiffRevisions(scope, entity, v1, v2),
		}
		if st, ok := s.Revisions().StateAtVersion(scope, entity, v1); ok {
			body["stateFrom"] = st
		}
		if st, ok := s.Revisions().StateAtVersion(scope, entity, v2); ok {
			body["stateTo"] = st
		}
		writeJSON(w, http.StatusOK, body)
		return
	}
	limit := 50
	if v, err := strconv.Atoi(q.Get("limit")); err == nil && v > 0 && v <= 1000 {
		limit = v
	}
	query := conceptspace.RevisionQuery{
		Scope: scope, Entity: entity,
		Kind: q.Get("kind"), Cause: q.Get("cause"), Source: q.Get("source"),
		Contains: q.Get("contains"),
		Since:    parseTime(q.Get("since")), Until: parseTime(q.Get("until")),
		Desc:  q.Get("desc") != "0",
		Limit: limit,
	}
	if q.Get("anomalies") == "1" || q.Get("minAnomaly") != "" {
		if v, err := strconv.ParseFloat(q.Get("minAnomaly"), 64); err == nil {
			query.MinAnomaly = v
		} else {
			query.MinAnomaly = 0.5
		}
	}
	revs := s.SearchRevisions(query)
	body := map[string]interface{}{
		"revisions": revs, "count": len(revs), "stats": s.Revisions().Stats(),
	}
	if scope != "" && entity != "" && q.Get("state") == "1" {
		body["state"] = s.RevisionStateAt(scope, entity, parseTime(q.Get("at")))
	}
	writeJSON(w, http.StatusOK, body)
}
