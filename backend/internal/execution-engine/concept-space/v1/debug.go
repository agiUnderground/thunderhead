package conceptspace

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"image"
	"image/color"
	"image/draw"
	"image/jpeg"
	"math"
	"sort"
	"strings"
	"sync"

	config "thunderhead/internal/config"
	"time"

	"golang.org/x/image/font"
	"golang.org/x/image/font/basicfont"
	"golang.org/x/image/math/fixed"
)

// ---- Investigation: step mode ----------------------------------------------

// ErrDenied is returned by an action the operator refused at a step.
var ErrDenied = errors.New("action denied by operator")

// errNoObservation is returned by the overlay renderers before any frame was
// observed.
var errNoObservation = errors.New("no observation yet")

// StepState is the investigation switch: when enabled, the engine stops at
// every step (phase change, before every action) until the operator lets it
// go on — or denies the action it was about to take.
type StepState struct {
	mu      sync.Mutex
	enabled bool
	at      string    // where the engine waits ("" while running)
	kind    string    // phase | action
	ch      chan bool // one slot: the reply to the waiting step
}

func (st *StepState) Enabled() bool {
	if st == nil {
		return false
	}
	st.mu.Lock()
	defer st.mu.Unlock()
	return st.enabled
}

// Set turns step mode on or off; turning it off lets a waiting engine go on.
func (st *StepState) Set(enabled bool) {
	st.mu.Lock()
	defer st.mu.Unlock()
	st.enabled = enabled
	if !enabled {
		st.releaseLocked(false)
	}
}

// Wait blocks at a step while step mode is on. It returns false when the
// operator denied the action or the task ended while waiting.
func (st *StepState) Wait(ctx context.Context, kind, note string) bool {
	if st == nil {
		return true
	}
	st.mu.Lock()
	if !st.enabled {
		st.mu.Unlock()
		return true
	}
	ch := make(chan bool, 1)
	st.ch, st.at, st.kind = ch, note, kind
	st.mu.Unlock()
	if ctx == nil {
		ctx = context.Background()
	}
	select {
	case deny := <-ch:
		return !deny
	case <-ctx.Done():
		st.mu.Lock()
		st.releaseLocked(false)
		st.mu.Unlock()
		return false
	}
}

// Release lets a waiting engine take one step (deny: refuse the action).
func (st *StepState) Release(deny bool) bool {
	st.mu.Lock()
	defer st.mu.Unlock()
	return st.releaseLocked(deny)
}

func (st *StepState) releaseLocked(deny bool) bool {
	if st.ch == nil {
		return false
	}
	st.ch <- deny
	st.at, st.kind, st.ch = "", "", nil
	return true
}

// StepView is the step state as the UI shows it (nil when step mode is off).
type StepView struct {
	Enabled bool   `json:"enabled"`
	Paused  bool   `json:"paused"`
	Kind    string `json:"kind,omitempty"`
	At      string `json:"at,omitempty"`
}

func (st *StepState) View() *StepView {
	if st == nil {
		return nil
	}
	st.mu.Lock()
	defer st.mu.Unlock()
	if !st.enabled {
		return nil
	}
	return &StepView{Enabled: true, Paused: st.ch != nil, Kind: st.kind, At: st.at}
}

// steppingActuator wraps the host actuator so every primitive action is a
// step: the engine waits before it, and skips it when denied.
type steppingActuator struct {
	Actuator
	r *Runner
}

func (a *steppingActuator) before(what string) error {
	if err := a.r.guardDialog(); err != nil {
		return err
	}
	// The session's modal dialog (log out / shut down) swallows every action:
	// it is closed before anything is done.
	if a.r.ctx != nil && a.r.deps.Actuator != nil {
		a.r.dismissSessionDialog(a.r.ctx)
	}
	a.r.lastActionAt = time.Now() // from here on the screen may change because of this action
	if a.r.checkpoint("action", what) {
		return nil
	}
	return ErrDenied
}

func (a *steppingActuator) Click(ctx context.Context, x, y int) error {
	if err := a.before(fmt.Sprintf("click (%d,%d)", x, y)); err != nil {
		return err
	}
	return a.Actuator.Click(ctx, x, y)
}

func (a *steppingActuator) DoubleClick(ctx context.Context, x, y int) error {
	if err := a.before(fmt.Sprintf("double-click (%d,%d)", x, y)); err != nil {
		return err
	}
	return a.Actuator.DoubleClick(ctx, x, y)
}

func (a *steppingActuator) RightClick(ctx context.Context, x, y int) error {
	if err := a.before(fmt.Sprintf("right-click (%d,%d)", x, y)); err != nil {
		return err
	}
	return a.Actuator.RightClick(ctx, x, y)
}

func (a *steppingActuator) MoveTo(ctx context.Context, x, y int) error {
	if err := a.before(fmt.Sprintf("move mouse to (%d,%d)", x, y)); err != nil {
		return err
	}
	return a.Actuator.MoveTo(ctx, x, y)
}

func (a *steppingActuator) TypeText(ctx context.Context, text string) error {
	if err := a.before("type " + quoteText(text)); err != nil {
		return err
	}
	err := a.Actuator.TypeText(ctx, text)
	a.r.lastActionAt = time.Now() // a long typing is still the engine's own change
	return err
}

func (a *steppingActuator) TapKey(ctx context.Context, key string, mods []string) error {
	if err := a.before("key " + strings.Join(append(append([]string{}, mods...), key), "+")); err != nil {
		return err
	}
	return a.Actuator.TapKey(ctx, key, mods)
}

func (a *steppingActuator) Scroll(ctx context.Context, x, y, amount int) error {
	if err := a.before(fmt.Sprintf("scroll %d at (%d,%d)", amount, x, y)); err != nil {
		return err
	}
	return a.Actuator.Scroll(ctx, x, y, amount)
}

func (a *steppingActuator) DragTo(ctx context.Context, x, y, toX, toY int) error {
	if err := a.before(fmt.Sprintf("drag (%d,%d) → (%d,%d)", x, y, toX, toY)); err != nil {
		return err
	}
	return a.Actuator.DragTo(ctx, x, y, toX, toY)
}

func (a *steppingActuator) Run(ctx context.Context, command string) error {
	if err := a.before("run " + command); err != nil {
		return err
	}
	return a.Actuator.Run(ctx, command)
}

func (a *steppingActuator) RunSync(ctx context.Context, command string) error {
	if err := a.before("run (wait) " + command); err != nil {
		return err
	}
	return a.Actuator.RunSync(ctx, command)
}

func quoteText(s string) string {
	if len(s) > 40 {
		return fmt.Sprintf("%q…", s[:40])
	}
	return fmt.Sprintf("%q", s)
}

// checkpoint is where the runner stops while investigation is on. It
// publishes the pause so the UI shows the engine's state at this step.
func (r *Runner) checkpoint(kind, note string) bool {
	if !r.s.step.Enabled() {
		return true
	}
	r.event("pause", "", "", note)
	r.emit(true)
	ok := r.s.step.Wait(r.ctx, kind, note)
	if ok {
		r.event("resume", "", "", note)
	} else {
		r.event("deny", "", "", note)
	}
	r.emit(true)
	return ok
}

// ---- Tunables ---------------------------------------------------------------

// Tunables are the configuration values that shape behavior and may be
// tuned while the engine runs; they persist per environment.
type Tunables struct {
	IdentifyThreshold float64 `json:"identifyThreshold"`
	HardThreshold     float64 `json:"hardThreshold"`
	MaxAnchors        int     `json:"maxAnchors"`
	EntropySpike      float64 `json:"entropySpike"`
	EnvLearnRate      float64 `json:"envLearnRate"`
	// Hands only: no command is run for the user; everything is done the
	// way a person without a terminal would — menus, launchers, dialogs.
	VisualOnly bool `json:"visualOnly"`
}

func tunablesOf(c Config) Tunables {
	return Tunables{IdentifyThreshold: c.IdentifyThreshold, HardThreshold: c.HardThreshold, MaxAnchors: c.MaxAnchors, EntropySpike: c.EntropySpike, EnvLearnRate: c.EnvLearnRate, VisualOnly: c.VisualOnly}
}

// Tunables returns the live tunables.
func (s *Space) Tunables() Tunables {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return tunablesOf(s.config)
}

// SetTunables validates, applies and persists the tunables.
func (s *Space) SetTunables(t Tunables) error {
	switch {
	case t.IdentifyThreshold <= 0 || t.IdentifyThreshold > 1:
		return fmt.Errorf("identify threshold must be in (0, 1]")
	case t.HardThreshold <= 0 || t.HardThreshold > 1:
		return fmt.Errorf("hard threshold must be in (0, 1]")
	case t.MaxAnchors < 1 || t.MaxAnchors > 64:
		return fmt.Errorf("max anchors must be 1..64")
	case t.EntropySpike <= 0 || t.EntropySpike > 1:
		return fmt.Errorf("entropy spike must be in (0, 1]")
	case t.EnvLearnRate <= 0 || t.EnvLearnRate > 1:
		return fmt.Errorf("env learn rate must be in (0, 1]")
	}
	s.mu.Lock()
	s.config.IdentifyThreshold, s.config.HardThreshold = t.IdentifyThreshold, t.HardThreshold
	s.config.MaxAnchors, s.config.EntropySpike, s.config.EnvLearnRate = t.MaxAnchors, t.EntropySpike, t.EnvLearnRate
	s.config.VisualOnly = t.VisualOnly
	for k, v := range tunableStats(t) {
		s.envStats[k] = v
		s.statDirty[k] = true
	}
	s.mu.Unlock()
	return s.Flush()
}

// tunableStats are the env_stats keys the tunables persist under.
func tunableStats(t Tunables) map[string]float64 {
	m := map[string]float64{
		"cfg:identify": t.IdentifyThreshold, "cfg:hard": t.HardThreshold, "cfg:anchors": float64(t.MaxAnchors),
		"cfg:entropy": t.EntropySpike, "cfg:learnRate": t.EnvLearnRate,
	}
	if t.VisualOnly {
		m["cfg:visual"] = 1
	} else {
		m["cfg:visual"] = 0
	}
	return m
}

// applyTunableStats restores persisted tunables (called under the lock).
func (s *Space) applyTunableStats() {
	if v, ok := s.envStats["cfg:identify"]; ok && v > 0 && v <= 1 {
		s.config.IdentifyThreshold = v
	}
	if v, ok := s.envStats["cfg:hard"]; ok && v > 0 && v <= 1 {
		s.config.HardThreshold = v
	}
	if v, ok := s.envStats["cfg:anchors"]; ok && v >= 1 && v <= 64 {
		s.config.MaxAnchors = int(v)
	}
	if v, ok := s.envStats["cfg:entropy"]; ok && v > 0 && v <= 1 {
		s.config.EntropySpike = v
	}
	if v, ok := s.envStats["cfg:visual"]; ok {
		s.config.VisualOnly = v >= 0.5
	}
	if v, ok := s.envStats["cfg:learnRate"]; ok && v > 0 && v <= 1 {
		s.config.EnvLearnRate = v
	}
	if s.envStats["cfg:notagi"] == 1 {
		s.notAGI.Store(true)
	}
}

// ---- What the probers did on the latest frame ------------------------------

const maxReadPoints = 24000

// readPoint is one pixel read by a prober (recorded only on request).
type readPoint struct {
	X, Y uint16
	P    uint8
}

// recordRead remembers a pixel read for the overlay (bounded).
func (o *Observation) recordRead(x, y int, prober string) {
	o.readMu.Lock()
	defer o.readMu.Unlock()
	if len(o.readPoints) >= maxReadPoints {
		return
	}
	if o.readProberIdx == nil {
		o.readProberIdx = map[string]uint8{}
	}
	idx, ok := o.readProberIdx[prober]
	if !ok {
		if len(o.readNames) >= 256 {
			return
		}
		idx = uint8(len(o.readNames))
		o.readNames = append(o.readNames, prober)
		o.readProberIdx[prober] = idx
	}
	o.readPoints = append(o.readPoints, readPoint{uint16(x), uint16(y), idx})
}

// DebugProberView is what one prober did on the latest frame.
type DebugProberView struct {
	ID        string `json:"id"`
	Kind      string `json:"kind"`
	Desc      string `json:"description"`
	Runs      int    `json:"runs"`
	Pixels    int    `json:"pixels"`
	LatencyMs int64  `json:"latencyMs"`
	Hits      int    `json:"hits"`
	RealTime  bool   `json:"realTime"` // runs on every delta frame
	Color     string `json:"color"`
	Rects     []Rect `json:"rects"` // areas its evidence covers
}

// DebugView is everything the debugging tab needs in one call.
type DebugView struct {
	Tunables     Tunables          `json:"tunables"`
	Step         *StepView         `json:"step,omitempty"`
	RecordPixels bool              `json:"recordPixels"`
	NotAGI       bool              `json:"notAGI"`
	FrameID      int64             `json:"frameId"`
	FrameAt      time.Time         `json:"frameAt"`
	Pixels       int               `json:"pixels"`
	Probers      []DebugProberView `json:"probers"`
}

// Debug returns the live debugging view: what each prober did on the latest
// frame and where, plus the step state and the tunables.
func (s *Space) Debug() *DebugView {
	v := &DebugView{Tunables: s.Tunables(), Step: s.step.View(), RecordPixels: s.recordPixels.Load(), NotAGI: s.notAGI.Load(), Probers: []DebugProberView{}}
	obs := s.LatestFrame()
	if obs == nil {
		return v
	}
	v.FrameID, v.FrameAt = obs.ID, obs.At
	byID := map[string]*DebugProberView{}
	get := func(id string) *DebugProberView {
		if p := byID[id]; p != nil {
			return p
		}
		kind, desc := "", ""
		if pr := s.registry.Get(id); pr != nil {
			kind, desc = pr.Kind(), pr.Desc()
		}
		p := &DebugProberView{ID: id, Kind: kind, Desc: desc, RealTime: isRealTimeProber(id), Color: cssColor(proberColor(id))}
		byID[id] = p
		v.Probers = append(v.Probers, *p)
		return p
	}
	for _, run := range obs.Runs() {
		p := get(run.ProberID)
		p.Runs++
		p.Pixels += run.Pixels
		p.LatencyMs += int64(run.LatencyMs)
		p.Hits += run.Hits
	}
	for _, ev := range obs.AllEvidence() {
		if p := get(ev.ProberID); p != nil {
			p.Rects = append(p.Rects, ev.Rect)
		}
	}
	obs.readMu.Lock()
	v.Pixels = len(obs.readPoints)
	obs.readMu.Unlock()
	sort.SliceStable(v.Probers, func(i, j int) bool { return v.Probers[i].Pixels > v.Probers[j].Pixels })
	for i := range v.Probers {
		v.Probers[i] = *byID[v.Probers[i].ID]
	}
	return v
}

func isRealTimeProber(id string) bool {
	return strings.Contains(id, "delta") || strings.Contains(id, "diff") || strings.Contains(id, "entropy")
}

// SetRecordPixels turns the recording of individual pixel reads on or off.
func (s *Space) SetRecordPixels(on bool) { s.recordPixels.Store(on) }

// ---- Operator verdicts -------------------------------------------------------

// ApplyVerdict adopts the operator's judgement of an attempt as if the engine
// had verified it itself: the way of acting and the recognition chain behind
// it are reinforced or weakened, and the change persists. Index 0 judges the
// target's recognition only (no action).
func (s *Space) ApplyVerdict(attemptIndex int, success bool, note string) error {
	s.mu.RLock()
	ep := s.current
	s.mu.RUnlock()
	if ep == nil {
		return fmt.Errorf("no episode to judge")
	}
	var att *Attempt
	for i := range ep.Attempts {
		if ep.Attempts[i].Index == attemptIndex {
			att = &ep.Attempts[i]
			break
		}
	}
	var chain []*ChainItem
	edgeID := ""
	switch {
	case attemptIndex == 0:
		chain = ep.Chain
	case att != nil:
		chain, edgeID = att.Chain, att.PlanEdge
	default:
		return fmt.Errorf("no attempt %d in this episode", attemptIndex)
	}
	learned := 0
	if edgeID != "" {
		if e, ok := s.graph.EdgeByID(edgeID); ok {
			s.Learn(e, "", success)
			learned++
		}
	}
	for _, item := range chain {
		if e, ok := s.graph.EdgeByID(item.EdgeID); ok {
			s.Learn(e, "", success)
			learned++
		}
		for _, ev := range item.Evidence {
			s.RecordOutcome(ev.ProberID, ev.ConceptID, success)
		}
	}
	target, name := "", ""
	if ep.Target != nil {
		target, name = ep.Target.ConceptID, ep.Target.ConceptName
	}
	verdict := "denied"
	if success {
		verdict = "approved"
	}
	if note != "" {
		verdict += " (" + note + ")"
	}
	s.memory.RecordEvent("verdict", target, name, fmt.Sprintf("attempt %d %s by operator: %d relation(s) %s", attemptIndex, verdict, learned,
		map[bool]string{true: "reinforced", false: "weakened"}[success]), 0)
	return s.Flush()
}

// ApplyTaskVerdict adopts the user's judgement of a finished task (the
// thumbs on its card): what the engine took for a success is reinforced or
// weakened as if it had verified the outcome itself, the verdict is kept as
// the concept's success rate for that action, and everything persists. The
// task's episodes are found by task id (a chain of tasks has several).
func (s *Space) ApplyTaskVerdict(taskID string, approved bool, note string) error {
	s.mu.RLock()
	var recs []EpisodeRecord
	for i := range s.episodes {
		if s.episodes[i].TaskID == taskID {
			recs = append(recs, s.episodes[i])
		}
	}
	s.mu.RUnlock()
	if len(recs) == 0 {
		return fmt.Errorf("no episode of task %s is remembered", taskID)
	}
	learned := 0
	var targets []string
	for _, rec := range recs {
		var ep Episode
		if err := json.Unmarshal(rec.Detail, &ep); err != nil || ep.Target == nil {
			continue
		}
		targets = append(targets, ep.Target.ConceptName)
		// An approved task: the recognition of the target and every attempt
		// that met its expectation were right. A rejected one: what the engine
		// believed succeeded was wrong — those ways and recognitions weaken.
		judge := func(chain []*ChainItem, edgeID string, met bool) {
			if !met {
				return
			}
			if edgeID != "" {
				if e, ok := s.graph.EdgeByID(edgeID); ok {
					s.Learn(e, "", approved)
					learned++
				}
			}
			for _, item := range chain {
				if e, ok := s.graph.EdgeByID(item.EdgeID); ok {
					s.Learn(e, "", approved)
					learned++
				}
				for _, ev := range item.Evidence {
					s.RecordOutcome(ev.ProberID, ev.ConceptID, approved)
				}
			}
		}
		judge(ep.Chain, "", approved)
		for _, att := range ep.Attempts {
			judge(att.Chain, att.PlanEdge, att.Outcome == "met")
		}
	}
	verdict := "rejected"
	if approved {
		verdict = "approved"
	}
	target := strings.Join(uniqStrings(targets), ", ")
	withNote := verdict
	if note != "" {
		withNote += " (" + note + ")"
	}
	s.memory.RecordEvent("verdict", "", target, fmt.Sprintf("task %s %s by the user: %d relation(s) %s", taskID, withNote, learned,
		map[bool]string{true: "reinforced", false: "weakened"}[approved]), 0)
	// The action's success rate for this concept, as the user judges it.
	for _, cid := range uniqStrings(conceptIDs(recs)) {
		key := "verdict:" + cid + ":" + actionID(recs)
		counts := map[string]any{}
		if f, ok := s.memory.GetFact(key); ok {
			if m, ok := f.Value.(map[string]any); ok {
				counts = m
			}
		}
		n, _ := counts[verdict].(float64)
		counts[verdict] = n + 1
		counts["last"] = verdict
		s.memory.SetFact(key, cid, counts, 1.0, "user", 0)
	}
	return s.Flush()
}

func conceptIDs(recs []EpisodeRecord) []string {
	var out []string
	for _, rec := range recs {
		out = append(out, rec.Target)
	}
	return out
}

func actionID(recs []EpisodeRecord) string {
	if len(recs) == 0 {
		return ""
	}
	return recs[0].Action
}

// ---- Overlay: what the engine sees ------------------------------------------

// Overlay renders the latest observation with every prober's evidence areas
// outlined in its own color, the recognized concepts annotated (name and
// posterior at their bounds), and (optionally) the pixels the probers read,
// as a JPEG (quality 70).
func (s *Space) Overlay(withPixels bool) ([]byte, error) {
	img, err := s.OverlayImage(withPixels)
	if err != nil {
		return nil, err
	}
	var buf bytes.Buffer
	if err := jpeg.Encode(&buf, img, &jpeg.Options{Quality: 70}); err != nil {
		return nil, err
	}
	return buf.Bytes(), nil
}

// ObserveNow runs one full observation of the host screen into the space and
// stores it as the latest frame (the source of the live engine-view stream).
func (s *Space) ObserveNow(ctx context.Context) error {
	rn := NewRunner(RunnerDeps{Space: s, Capture: HostCapture, Cursor: HostCursor, Windows: HostWindows, NoSentinel: true})
	return rn.ObserveOnce(ctx, "")
}

// RefreshObservationAsync starts a full observation in the background when
// the latest one is missing or older than maxAge, and returns at once. A full
// observation is expensive (the letter prober and every salient concept's
// evaluator run over the frame), so a live frame never waits for one: it is
// drawn from the latest result, and the next result is picked up as soon as
// it lands. At most one observation is in flight per space.
func (s *Space) RefreshObservationAsync(maxAge time.Duration) {
	s.obsMu.Lock()
	if s.observing {
		s.obsMu.Unlock()
		return
	}
	if f := s.LatestFrame(); f != nil && time.Since(f.At) < maxAge {
		s.obsMu.Unlock()
		return
	}
	s.observing = true
	s.obsMu.Unlock()
	go func() {
		defer func() {
			s.obsMu.Lock()
			s.observing = false
			s.obsMu.Unlock()
		}()
		ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
		defer cancel()
		if err := s.ObserveNow(ctx); err != nil {
			s.obsMu.Lock()
			logIt := time.Since(s.obsErrAt) >= 5*time.Second
			if logIt {
				s.obsErrAt = time.Now()
			}
			s.obsMu.Unlock()
			if logIt {
				logf("engine view observation failed: %v", err)
			}
		}
	}()
}

// LiveOverlayImage is the live engine-view frame: a fresh capture of the
// screen with the latest observation's overlays drawn over it. With no
// observation yet it is the capture alone.
func (s *Space) LiveOverlayImage(withPixels bool) (image.Image, error) {
	base, err := HostCapture(context.Background())
	if err != nil {
		return nil, err
	}
	img, err := s.OverlayImageOn(base, withPixels)
	if err != nil {
		if errors.Is(err, errNoObservation) {
			return base, nil
		}
		return nil, err
	}
	return img, nil
}

// OverlayImage is Overlay without the JPEG encode: the full-resolution RGBA
// frame (the delta video stream tiles and encodes it itself).
func (s *Space) OverlayImage(withPixels bool) (*image.RGBA, error) {
	return s.OverlayImageOn(nil, withPixels)
}

// OverlayImageOn renders the latest observation's overlays (evidence areas,
// entropy boxes, labels, read pixels) on top of base instead of the
// observation's own screenshot; nil uses the screenshot. The live engine
// view passes a fresh capture, so the screen is current while the overlays
// come from the last observation.
func (s *Space) OverlayImageOn(base image.Image, withPixels bool) (*image.RGBA, error) {
	obs := s.LatestFrame()
	if obs == nil {
		return nil, errNoObservation
	}
	// Full resolution: the browser scales it for display, and a click on the
	// displayed image maps 1:1 to screen pixels — no scale to guess anywhere.
	img := obs.Img
	w, h := obs.W, obs.H
	if base != nil {
		// The overlays are screen coordinates: only a base of the same size
		// as the observation keeps them on what they were found on.
		if b := base.Bounds(); b.Dx() == w && b.Dy() == h {
			img = base
		}
	}
	dst := image.NewRGBA(image.Rect(0, 0, w, h))
	draw.Draw(dst, dst.Bounds(), img, img.Bounds().Min, draw.Src)
	for _, ev := range obs.AllEvidence() {
		drawOutline(dst, scaledRect(ev.Rect, w, h), proberColor(ev.ProberID))
	}
	// The layer stack: each layer's full extent as a dashed outline when it is
	// partly or fully covered, and its visible fragments as solid outlines.
	// This is what lets a covered dialog read as two wings around a window.
	if lm := obs.Layers(); lm != nil {
		for _, l := range lm.Layers {
			if l.Kind == LayerDesktop {
				continue
			}
			col := layerOutlineColor(l.Kind)
			full := scaledRect(l.Rect, w, h)
			if l.Occlusion > 0.02 || l.Split || l.Inferred {
				drawDashedOutline(dst, full, col)
			} else {
				drawOutline(dst, full, col)
			}
			for _, fr := range l.VisibleFragments {
				if l.Occlusion > 0.02 || l.Split || l.Inferred {
					drawOutline(dst, scaledRect(fr, w, h), color.RGBA{R: 0x00, G: 0xd0, B: 0x90, A: 0xff})
				}
			}
		}
	}
	// High-entropy areas, isolated in bounding boxes by the entropy prober:
	// dashed frames (every other pixel) named by their entropy and the
	// concept it points to. Invisible on the real screen; shown here.
	anns := []ann{}
	var recognized []*Instance
	for _, a := range s.EntropyAreas() {
		r := scaledRect(a.Rect, w, h)
		for x := r.X0; x < r.X1; x += 2 {
			drawOutline(dst, Rect{X0: x, Y0: r.Y0, X1: x + 1, Y1: r.Y0 + 1}, color.RGBA{R: 0xff, G: 0x80, B: 0x00, A: 0xff})
			drawOutline(dst, Rect{X0: x, Y0: r.Y1 - 1, X1: x + 1, Y1: r.Y1}, color.RGBA{R: 0xff, G: 0x80, B: 0x00, A: 0xff})
		}
		for y := r.Y0; y < r.Y1; y += 2 {
			drawOutline(dst, Rect{X0: r.X0, Y0: y, X1: r.X0 + 1, Y1: y + 1}, color.RGBA{R: 0xff, G: 0x80, B: 0x00, A: 0xff})
			drawOutline(dst, Rect{X0: r.X1 - 1, Y0: y, X1: r.X1, Y1: y + 1}, color.RGBA{R: 0xff, G: 0x80, B: 0x00, A: 0xff})
		}
		label := fmt.Sprintf("≈%.2f bits", a.Color)
		if len(a.Matches) > 0 {
			label += " → " + a.Matches[0].ConceptName
		}
		ccx, ccy := r.Center()
		anns = append(anns, ann{label: label, toX: ccx, toY: ccy, color: color.RGBA{R: 0xff, G: 0x80, B: 0x00, A: 0xff}})
	}
	// Recognized objects: a bold frame and a name tag beside each one.
	// What the last full look saw is shown on every frame (a current
	// episode's own list while one runs, else the remembered one), so the
	// labels are not there only on the frames that follow a full look.
	if list := s.CurrentEpisode(); list != nil && len(list.OnScreen) > 0 {
		recognized = list.OnScreen
	} else {
		recognized = s.SeenOnScreen()
	}
	// One label per thing, and none for the whole screen or a whole strip
	// (the desktop environment, the panel, the background): there is
	// nothing to point at. Of two concepts on the same thing (the dock's
	// icon is a launcher and a panel button) the deeper kind names it.
	type labelled struct {
		inst  *Instance
		depth int
	}
	var things []labelled
	// Every identified thing gets its outline and its label; the whole
	// screen and its strips (the desktop environment, the panel, the
	// background) get no line — there is nothing to point at.
	for _, inst := range recognized {
		if inst == nil || !inst.Identified || inst.Rect.Empty() {
			continue
		}
		depth := len(s.graph.Ancestors(inst.ConceptID))
		dup := -1
		for i, t := range things {
			if t.inst.Rect.IoU(inst.Rect) >= 0.7 {
				dup = i
				break
			}
		}
		if dup < 0 {
			things = append(things, labelled{inst, depth})
		} else if depth > things[dup].depth || depth == things[dup].depth && inst.Posterior > things[dup].inst.Posterior {
			things[dup] = labelled{inst, depth}
		}
	}
	face := basicfont.Face7x13
	measure := func(text string) (int, int) {
		d := font.Drawer{Face: face}
		return d.MeasureString(text).Ceil() + 4, face.Metrics().Height.Ceil() + 4
	}
	// The labels: one per thing, big things (a window) before the small ones
	// in it (its header buttons).
	type item struct {
		inst  *Instance
		label string
		lw    int
		color color.RGBA
	}
	var items []item
	for _, t := range things {
		inst := t.inst
		label := inst.ConceptName
		if inst.Posterior > 0 {
			label += fmt.Sprintf(" %.2f", inst.Posterior)
		}
		lw, _ := measure(label)
		items = append(items, item{inst: inst, label: label, lw: lw, color: proberColor("concept:" + inst.ConceptID)})
	}
	for _, it := range items {
		r := scaledRect(it.inst.Rect, w, h)
		for i := 0; i < 2; i++ {
			drawOutline(dst, Rect{X0: r.X0 - i, Y0: r.Y0 - i, X1: r.X1 + i, Y1: r.Y1 + i}, it.color)
		}
	}
	// The text the engine read off the screen (the letter reader): shown
	// apart from the concept labels, in one pack of its own. Light frames
	// (verification polls) read no text, so the last reading stands in for
	// them.
	texts := s.recognizedTextsOn(obs)
	if len(items) == 0 && len(texts) == 0 {
		return dst, nil
	}
	// The bareness map: cells of the frame (24 px) that are bare desktop and
	// not in a panel. A stack of labels lies only on bare cells — never on
	// what is on screen.
	px := &Pixels{obs: obs, prober: "overlay"}
	desktop := desktopColor(px, Scope{Space: s})
	const cs = 24
	lh := 24
	gw, gh := (w+cs-1)/cs, (h+cs-1)/cs
	bareCell := make([]bool, gw*gh)
	var panels []Rect
	for _, pn := range obs.Evidence("desktop.panel") {
		if pn.Conf >= 0.5 {
			panels = append(panels, pn.Rect)
		}
	}
	// What is on screen is not a label spot whatever its color: a
	// terminal's black interior looks like the bare desktop.
	var occupied []Rect
	for _, inst := range recognized {
		if inst == nil || !inst.Identified || inst.Rect.Empty() || inst.Rect.Area() >= w*h/4 {
			continue
		}
		if inst.ConceptID == "desktop.cursor" {
			continue
		}
		occupied = append(occupied, inst.Rect.Pad(4))
	}
	for gy := 0; gy < gh; gy++ {
		for gx := 0; gx < gw; gx++ {
			lr := Rect{X0: gx * cs, Y0: gy * cs, X1: gx*cs + cs, Y1: gy*cs + cs}
			inPanel := false
			for _, pr := range panels {
				if pr.Intersection(lr).Area()*2 >= lr.Area() {
					inPanel = true
					break
				}
			}
			if inPanel {
				continue
			}
			onThing := false
			for _, t := range occupied {
				if t.Overlaps(lr) {
					onThing = true
					break
				}
			}
			if onThing {
				continue
			}
			misses := 0
			for _, off := range [][2]int{{4, 4}, {cs - 4, 4}, {4, cs - 4}, {cs - 4, cs - 4}, {cs / 2, cs / 2}} {
				if dist(px.At(min(w-1, lr.X0+off[0]), min(h-1, lr.Y0+off[1])), desktop) > 36 {
					misses++
				}
			}
			bareCell[gy*gw+gx] = misses == 0
		}
	}
	maxLW := 0
	for _, it := range items {
		maxLW = max(maxLW, it.lw)
	}
	cw := (maxLW + cs - 1) / cs
	free := make([]bool, gw*gh)
	copy(free, bareCell)
	// cellsFree: the stack's own cells must be free (bare and untaken); the
	// ring around it must be bare too — or hold the cluster's own objects
	// (a stack right above the dock touches the dock, which is what it labels).
	// A ring cell that is not bare may still hold one of the cluster's own
	// small things (a stack right above the dock touches the dock): never a
	// big thing (a window), so a stack never sits on a window.
	var ringTolerated []Rect
	cellsFree := func(x0, y0, x1, y1 int) bool {
		if x0 < 0 || y0 < 0 || x1 > gw || y1 > gh {
			return false
		}
		for gy := y0; gy < y1; gy++ {
			for gx := x0; gx < x1; gx++ {
				if free[gy*gw+gx] {
					continue
				}
				if !bareCell[gy*gw+gx] {
					cell := Rect{X0: gx * cs, Y0: gy * cs, X1: gx*cs + cs, Y1: gy*cs + cs}
					tolerated := false
					for _, t := range ringTolerated {
						if t.Area() <= w*h/100 && cell.Overlaps(t) {
							tolerated = true
							break
						}
					}
					if tolerated {
						continue
					}
				}
				return false
			}
		}
		return true
	}
	take := func(x0, y0, x1, y1 int) {
		for gy := max(0, y0); gy < min(gh, y1); gy++ {
			for gx := max(0, x0); gx < min(gw, x1); gx++ {
				free[gy*gw+gx] = false
			}
		}
	}
	// Things that lie together are labelled together: one stack per cluster
	// of objects. A stack is a column of labels on bare cells nearest the
	// cluster (a ring of bare cells around it keeps it off everything). When
	// no quiet area fits the whole stack, it is split: as many labels as the
	// largest quiet area near the cluster holds go there, the rest form the
	// next stack in the next quiet area.
	type cluster struct {
		items          []item
		cx, cy         float64
		x0, y0, x1, y1 int
	}
	var clusters []*cluster
	order := append([]item(nil), items...)
	sort.SliceStable(order, func(i, j int) bool {
		ri, rj := order[i].inst.Rect, order[j].inst.Rect
		if ri.Y0 != rj.Y0 {
			return ri.Y0 < rj.Y0
		}
		return ri.X0 < rj.X0
	})
	for _, it := range order {
		r := it.inst.Rect
		cxp, cyp := float64((r.X0+r.X1)/2), float64((r.Y0+r.Y1)/2)
		placedIn := false
		for _, c := range clusters {
			if math.Hypot(cxp-c.cx, cyp-c.cy) <= 260 {
				c.items = append(c.items, it)
				c.x0, c.y0 = min(c.x0, r.X0), min(c.y0, r.Y0)
				c.x1, c.y1 = max(c.x1, r.X1), max(c.y1, r.Y1)
				c.cx = (c.cx*float64(len(c.items)-1) + cxp) / float64(len(c.items))
				c.cy = (c.cy*float64(len(c.items)-1) + cyp) / float64(len(c.items))
				placedIn = true
				break
			}
		}
		if !placedIn {
			clusters = append(clusters, &cluster{items: []item{it}, cx: cxp, cy: cyp, x0: r.X0, y0: r.Y0, x1: r.X1, y1: r.Y1})
		}
	}
	type block struct{ x, y, n int }
	// bestBlock finds the free column of n label rows nearest the cluster.
	bestBlock := func(c *cluster, n int) (block, bool) {
		best, bestD := block{}, 0.0
		found := false
		ringTolerated = ringTolerated[:0]
		for _, it := range c.items {
			ringTolerated = append(ringTolerated, scaledRect(it.inst.Rect, w, h))
		}
		for sx := 0; sx+cw <= gw; sx++ {
			for sy := 1; sy+n <= gh-1; sy++ {
				if !cellsFree(sx-1, sy-1, sx+cw+1, sy+n+1) {
					continue
				}
				bx, by := sx*cs+maxLW/2, sy*cs+(n*lh)/2
				dx := float64(max(0, max(c.x0-(sx*cs+maxLW), sx*cs-c.x1)))
				dy := float64(max(0, max(c.y0-(sy*cs+n*lh), sy*cs-c.y1)))
				d := math.Hypot(dx, dy) + math.Hypot(float64(bx)-c.cx, float64(by)-c.cy)*0.25
				d += float64(min(bx, w-bx)) * 2 // along a side is a little better
				if !found || d < bestD {
					best, bestD, found = block{sx, sy, n}, d, true
				}
			}
		}
		return best, found
	}
	var placed int
	for _, c := range clusters {
		remaining := c.items
		for len(remaining) > 0 {
			// The whole stack if a quiet area fits it; else as many as the
			// largest quiet area near the cluster holds.
			chosen, ok := block{}, false
			for k := len(remaining); k >= 1; k-- {
				if b, fits := bestBlock(c, k); fits {
					chosen, ok = b, true
					break
				}
			}
			if !ok {
				// Nothing bare at all: along the left edge, over whatever is there.
				for _, it := range remaining {
					lr := Rect{X0: 12, Y0: 30 + lh + 4 + placed*22, X1: 12 + it.lw}
					lr.Y1 = lr.Y0 + lh
					for lr.Y1 > h-4 {
						lr.Y0 -= 22
						lr.Y1 -= 22
					}
					box := drawLabel(dst, it.label, lr, it.color)
					if it.inst.Rect.Area() < w*h/4 {
						drawLeader(dst, box, scaledRect(it.inst.Rect, w, h), it.color)
					}
					placed++
				}
				break
			}
			take(chosen.x-1, chosen.y-1, chosen.x+cw+1, chosen.y+chosen.n+1)
			for i, it := range remaining[:chosen.n] {
				lr := Rect{X0: chosen.x * cs, Y0: chosen.y*cs + i*lh, X1: chosen.x*cs + it.lw, Y1: chosen.y*cs + i*lh + lh}
				box := drawLabel(dst, it.label, lr, it.color)
				// A dotted leader when the label is not touching its thing;
				// never to the whole screen or a strip of it.
				if it.inst.Rect.Area() < w*h/4 && !box.Pad(1).Overlaps(scaledRect(it.inst.Rect, w, h).Pad(1)) {
					drawLeader(dst, box, scaledRect(it.inst.Rect, w, h), it.color)
				}
				placed++
			}
			remaining = remaining[chosen.n:]
		}
	}
	// The recognized-text pack: one bordered box of rows — the words read
	// from the pixels and how sure the reader was — on a quiet spot of the
	// screen of its own, never over what it describes.
	if len(texts) > 0 {
		packColor := proberColor("pixel.letters")
		head := fmt.Sprintf("recognized text (%d)", len(texts))
		lines := make([]string, 0, len(texts))
		for _, t := range texts {
			label := t.text
			if runes := []rune(label); len(runes) > 64 {
				label = string(runes[:63]) + "…"
			}
			if t.conf > 0 {
				label += fmt.Sprintf("  %.2f", t.conf)
			}
			lines = append(lines, label)
		}
		maxW, _ := measure(head)
		for _, l := range lines {
			if lw, _ := measure(l); lw > maxW {
				maxW = lw
			}
		}
		rows := len(lines) + 1
		cols := (maxW + 8 + cs - 1) / cs
		// A quiet block for the pack, nearest the bottom-right corner (out of
		// the way of the desktop's own things) — the same bare cells the
		// label stacks use, after they took theirs.
		ringTolerated = ringTolerated[:0]
		bx, by, fits := 0, 0, false
		bestD := 0.0
		for sx := 0; sx+cols <= gw; sx++ {
			for sy := 1; sy+rows <= gh-1; sy++ {
				if !cellsFree(sx-1, sy-1, sx+cols+1, sy+rows+1) {
					continue
				}
				cx, cy := sx*cs+cols*cs/2, sy*cs+rows*lh/2
				d := math.Hypot(float64(w-cx), float64(h-cy))
				if !fits || d < bestD {
					bx, by, fits, bestD = sx, sy, true, d
				}
			}
		}
		packBox := Rect{X0: 8, Y0: 8, X1: min(w-8, 8+maxW+8), Y1: min(h-8, 8+rows*lh+8)}
		if fits {
			take(bx-1, by-1, bx+cols+1, by+rows+1)
			packBox = Rect{X0: bx * cs, Y0: by * cs, X1: min(w-4, bx*cs+maxW+8), Y1: min(h-4, by*cs+rows*lh+8)}
		}
		drawTextPack(dst, packBox, head, lines, packColor)
	}
	if withPixels {
		obs.readMu.Lock()
		names := append([]string(nil), obs.readNames...)
		pts := append([]readPoint(nil), obs.readPoints...)
		obs.readMu.Unlock()
		step := 1
		for len(pts)/step > 20000 {
			step++
		}
		for i := 0; i < len(pts); i += step {
			pt := pts[i]
			if int(pt.P) >= len(names) {
				continue
			}
			x, y := int(pt.X), int(pt.Y)
			c := proberColor(names[pt.P])
			dst.Set(x, y, c)

		}
	}
	return dst, nil
}

// drawLabel writes a tagged label in the given rectangle (as large as its
// text) on a dark backing so it reads on anything, and returns the rectangle
// it drew — the leader line attaches to exactly that.
func drawLabel(img *image.RGBA, text string, r Rect, c color.RGBA) Rect {
	face := basicfont.Face7x13
	d := font.Drawer{Dst: img, Face: face}
	width := d.MeasureString(text).Ceil()
	lh := face.Metrics().Height.Ceil()
	pad := 2
	box := Rect{X0: r.X0, Y0: r.Y0, X1: min(img.Bounds().Dx(), r.X0+width+2*pad), Y1: min(img.Bounds().Dy(), r.Y0+lh+2*pad)}
	draw.Draw(img, image.Rect(box.X0, box.Y0, box.X1, box.Y1), image.NewUniform(color.RGBA{0, 0, 0, 0xb0}), image.Point{}, draw.Over)
	drawOutline(img, box, c)
	d.Src = image.NewUniform(color.RGBA{0xff, 0xff, 0xff, 0xff})
	d.Dot = fixed.P(box.X0+pad, box.Y0+pad+face.Metrics().Ascent.Ceil())
	d.DrawString(text)
	return box
}

// drawLeader draws a dotted line between a label's box and the thing's
// rectangle: from the point of the box nearest the rectangle to the point
// of the rectangle nearest the box, so it crosses neither. The dots are
// dense at both ends and sparse in the middle — the eye follows it from
// the label to the thing, and the middle covers little.
func drawLeader(img *image.RGBA, box, thing Rect, c color.RGBA) {
	near := func(r Rect, x, y int) (int, int) { return clampI(x, r.X0, r.X1), clampI(y, r.Y0, r.Y1) }
	sx, sy := box.Center()
	tx, ty := thing.Center()
	x0, y0 := near(box, tx, ty)
	x1, y1 := near(thing, sx, sy)
	dx, dy := abs64(x1-x0), -abs64(y1-y0)
	xstep, ystep := 1, 1
	if x0 > x1 {
		xstep = -1
	}
	if y0 > y1 {
		ystep = -1
	}
	err := dx + dy
	x, y := x0, y0
	W, H := img.Bounds().Dx(), img.Bounds().Dy()
	total := float64(max(1, max(abs64(x1-x0), abs64(y1-y0))))
	travelled, nextDot := 0.0, 0.0
	for {
		if travelled >= nextDot {
			if x >= 0 && y >= 0 && x < W && y < H {
				img.Set(x, y, c)
			}
			t := travelled / total
			nextDot += 2 + 7*math.Sin(math.Pi*t) // 2 px apart at the ends, 9 in the middle
		}
		if x == x1 && y == y1 {
			break
		}
		e2 := 2 * err
		if e2 >= dy {
			err += dy
			x += xstep
			travelled++
		}
		if e2 <= dx {
			err += dx
			y += ystep
			travelled++
		}
	}
}

func clampI(v, lo, hi int) int { return max(lo, min(hi, v)) }

func scaledRect(r Rect, w, h int) Rect {
	out := Rect{X0: max(0, r.X0), Y0: max(0, r.Y0), X1: min(w, max(r.X0+1, r.X1)), Y1: min(h, max(r.Y0+1, r.Y1))}
	return out
}

func drawOutline(img *image.RGBA, r Rect, c color.RGBA) {
	if r.X1 <= r.X0 || r.Y1 <= r.Y0 {
		return
	}
	for x := r.X0; x < r.X1; x++ {
		img.Set(x, r.Y0, c)
		img.Set(x, r.Y1-1, c)
	}
	for y := r.Y0; y < r.Y1; y++ {
		img.Set(r.X0, y, c)
		img.Set(r.X1-1, y, c)
	}
}

// drawDashedOutline marks a layer whose full extent is not fully visible.
func drawDashedOutline(img *image.RGBA, r Rect, c color.RGBA) {
	if r.X1 <= r.X0 || r.Y1 <= r.Y0 {
		return
	}
	for x := r.X0; x < r.X1; x++ {
		if (x/6)%2 == 0 {
			img.Set(x, r.Y0, c)
			img.Set(x, r.Y1-1, c)
		}
	}
	for y := r.Y0; y < r.Y1; y++ {
		if (y/6)%2 == 0 {
			img.Set(r.X0, y, c)
			img.Set(r.X1-1, y, c)
		}
	}
}

// layerOutlineColor is the engine-view colour of a layer kind.
func layerOutlineColor(k LayerKind) color.RGBA {
	switch k {
	case LayerPanel:
		return color.RGBA{R: 0x99, G: 0x99, B: 0x99, A: 0xff}
	case LayerDialog:
		return color.RGBA{R: 0xff, G: 0xd0, B: 0x40, A: 0xff}
	case LayerMenu, LayerContextMenu, LayerWindowMenu, LayerPopup:
		return color.RGBA{R: 0xff, G: 0x60, B: 0xd0, A: 0xff}
	case LayerIcon:
		return color.RGBA{R: 0x60, G: 0xd0, B: 0x60, A: 0xff}
	case LayerTooltip, LayerCursor:
		return color.RGBA{R: 0xff, G: 0xff, B: 0xff, A: 0xff}
	default:
		return color.RGBA{R: 0x40, G: 0xc8, B: 0xff, A: 0xff}
	}
}

// proberColor gives each prober a stable, distinct color.
func proberColor(id string) color.RGBA {
	h := uint32(2166136261)
	for i := 0; i < len(id); i++ {
		h = (h ^ uint32(id[i])) * 16777619
	}
	r, g, b := hueToRGB(float64(h%360)/360, 0.95, 0.6)
	return color.RGBA{r, g, b, 0xff}
}

func cssColor(c color.RGBA) string { return fmt.Sprintf("#%02x%02x%02x", c.R, c.G, c.B) }

func hueToRGB(h, s, l float64) (uint8, uint8, uint8) {
	var q, p float64
	if l < 0.5 {
		q = l * (1 + s)
	} else {
		q = l + s - l*s
	}
	p = 2*l - q
	return uint8(hue(p, q, h+1.0/3) * 255), uint8(hue(p, q, h) * 255), uint8(hue(p, q, h-1.0/3) * 255)
}

func hue(p, q, t float64) float64 {
	if t < 0 {
		t++
	}
	if t > 1 {
		t--
	}
	switch {
	case t < 1.0/6:
		return p + (q-p)*6*t
	case t < 0.5:
		return q
	case t < 2.0/3:
		return p + (q-p)*(2.0/3-t)*6
	}
	return p
}

// ---- "Not AGI": the desktop's own window list as ground truth ---------------

// SetNotAGI turns the X11 ground-truth tuning on or off (persisted per env).
func (s *Space) SetNotAGI(on bool) error {
	s.notAGI.Store(on)
	s.mu.Lock()
	s.envStats["cfg:notagi"] = map[bool]float64{true: 1, false: 0}[on]
	s.statDirty["cfg:notagi"] = true
	s.mu.Unlock()
	return s.Flush()
}

// tuneFromX11 teaches the pixel window detector from the window manager's own
// list (X11/xprop: geometry and titles of every real window): a pixel window
// matching a real one is confirmed, a real one the pixels missed becomes a
// taught window pattern, a pixel window with no real counterpart is a false
// positive. The taught patterns persist, so detection stays reliable with the
// switch off (and after a reboot).
func (s *Space) tuneFromX11(obs *Observation) {
	if !s.notAGI.Load() || obs.Windows == "" {
		return
	}
	var wins []x11Window
	_ = json.Unmarshal([]byte(obs.Windows), &wins)
	for _, w := range x11WindowsCLI(*config.Display) { // wmctrl / xdotool: what Xfce's own tools report
		wins = append(wins, w)
	}
	if len(wins) == 0 {
		return
	}
	evs := obs.Evidence(CWindow)
	matched := map[*Evidence]bool{}
	real := 0
	for _, w := range wins {
		if w.OverrideRedirect || w.Width < 80 || w.Height < 60 {
			continue
		}
		r := Rect{X0: w.X, Y0: w.Y, X1: w.X + w.Width, Y1: w.Y + w.Height}
		if r.X1 <= 0 || r.Y1 <= 0 || r.X0 >= obs.W || r.Y0 >= obs.H {
			continue
		}
		real++
		var best *Evidence
		bestIoU := 0.5
		for _, ev := range evs {
			if !matched[ev] && ev.Rect.IoU(r) > bestIoU {
				best, bestIoU = ev, ev.Rect.IoU(r)
			}
		}
		if best != nil {
			matched[best] = true
			continue
		}
		// Missed by the pixels: this is what a window looks like here.
		if s.countPrototypes(CWindow) < 60 && !s.taughtRect[r] {
			if err := s.TeachFrame(CWindow, obs, r); err == nil {
				s.taughtRect[r] = true
				s.memory.RecordEvent("fact", CWindow, "window", fmt.Sprintf("taught window pattern from X11: %q at (%d,%d %dx%d)", w.Title, r.X0, r.Y0, r.W(), r.H()), 0)
			}
		}
	}
	taught := 0
	for _, ev := range evs {
		if matched[ev] {
			s.RecordOutcome(ev.ProberID, CWindow, true)
		} else {
			s.RecordOutcome(ev.ProberID, CWindow, false)
			taught++
		}
	}
	if len(s.taughtRect) > 500 {
		s.taughtRect = map[Rect]bool{}
	}
	if real > 0 {
		s.memory.SetFact("x11.windows", CWindow, fmt.Sprintf("%d real, %d pixel-matched, %d pixel-unmatched", real, len(matched), taught), 1.0, "probe", 30*time.Second)
	}
}

// guardDialog notices that something appeared on screen while the engine is
// about to act — a dialog, a prompt, a popup — from the sentinel grid alone:
// the fixed 16×9 samples (one per 120 px cell) compared with the previous
// frame show a cluster of changed cells, and that box is the new thing. A
// change right after the engine's own action is expected; any other is a
// stranger: it is dismissed with Escape — never with its own buttons — and if
// it stays, the task stops with the reason instead of acting through it.
func (r *Runner) guardDialog() error {
	if r.deps.Capture == nil || r.raw == nil || r.ctx == nil {
		return nil
	}
	// A crash-reporter dialog left by a program that crashed (an earlier
	// task's GIMP, a browser, an editor) is closed by its Close button before
	// anything is acted on — even before the engine has acted once, so the
	// first action of a task does not land on the crash dialog.
	if r.namedCrashReporterWindow(r.ctx) != "" {
		if obs := r.observe(r.ctx, false); obs != nil && r.dismissStrayCrashReporters(r.ctx, obs) {
			return nil
		}
	}
	if time.Since(r.lastDialogCheck) < scaledDur(1500*time.Millisecond) {
		return nil
	}
	r.lastDialogCheck = time.Now()
	if r.lastActionAt.IsZero() || time.Since(r.lastActionAt) < scaledDur(2500*time.Millisecond) {
		return nil // nothing of the engine's yet, or the screen is still settling after its action
	}
	obs := r.observe(r.ctx, false)
	if obs == nil {
		return nil
	}
	// A crash-reporter dialog (a program that crashed — an earlier task's
	// GIMP, a browser, an editor) is not a stranger to back out of with
	// Escape: its Close button is clicked (never Restart or Send report) and
	// the action goes on as if the screen had been clean.
	if r.dismissStrayCrashReporters(r.ctx, obs) {
		return nil
	}
	box, changed, total := sentinelChange(obs)
	if total == 0 || changed*50 < total || box.Empty() || box.W() > obs.W*7/10 || box.H() > obs.H*7/10 {
		return nil
	}
	if r.plan.Target != "" && r.s.graph.IsA(r.plan.Target, "desktop.dialog") {
		return nil // the way acts on a dialog it opens itself
	}
	// A terminal's screen changes as the command in it prints: a command is
	// running there (ours, or the person's), not a strange dialog appearing.
	if r.s.graph != nil {
		cx, cy := box.Center()
		for _, w := range r.x11ProgramWindows(obs, "desktop.terminal") {
			if w.Minimized {
				continue
			}
			if w.rect().Pad(obs.W/16).ContainsPoint(cx, cy) {
				return nil
			}
		}
	}
	// A cookie/consent banner drawn inside the web page is part of the page,
	// not a dialog of another program: it is dismissed with its own
	// Reject/Accept button (a person does the same) or, with no consent
	// button read on it, ignored — never backed out of with Escape, which
	// does not close it, and never the reason a task stops.
	if r.dismissCookieBanner(r.ctx, obs, box) {
		return nil
	}
	r.event("guard", "desktop.dialog", "", fmt.Sprintf("something appeared on screen since the last step (%d of %d sentinel cells changed, at %v): dismissing it with Escape, nothing of it is clicked", changed, total, box))
	_ = r.raw.TapKey(r.ctx, "esc", nil)
	sleepCtx(r.ctx, 700*time.Millisecond)
	if again := r.observe(r.ctx, false); again != nil {
		if box2, ch2, tot2 := sentinelChange(again); tot2 > 0 && ch2*50 >= tot2 && !box2.Empty() {
			// A crash reporter that ignored Escape is closed by its Close
			// button (the way a person dismisses it), not left to stop the task.
			if r.dismissStrayCrashReporters(r.ctx, again) {
				r.event("guard", "desktop.dialog", "", "the crash reporter is gone: the action goes on")
				return nil
			}
			r.s.Memory().RecordEvent("guard", "desktop.dialog", "dialog", fmt.Sprintf("something is still on screen at %v after Escape: the task stops rather than acting through it", box2), 0)
			return fmt.Errorf("a dialog or popup is open on screen (at %v) that this task did not open and did not go away — close it and try again", box2)
		}
	}
	r.event("guard", "desktop.dialog", "", "it is gone")
	return nil
}

// sentinelChange compares the fixed sentinel grid of a frame with the previous
// frame's: how many cells changed and the box they lie in.
func sentinelChange(obs *Observation) (Rect, int, int) {
	ref := obs.Prev()
	if ref == nil || ref.W != obs.W || ref.H != obs.H {
		return Rect{}, 0, 0
	}
	a, b := obs.Sentinel(), ref.Sentinel()
	const cols, rows = 16, 9
	if len(a) < cols*rows || len(b) < cols*rows {
		return Rect{}, 0, 0
	}
	x0, y0, x1, y1 := cols, rows, -1, -1
	changed := 0
	for i := 0; i < cols*rows; i++ {
		if dist(a[i], b[i]) <= 40 {
			continue
		}
		changed++
		cx, cy := i%cols, i/cols
		x0, y0, x1, y1 = min(x0, cx), min(y0, cy), max(x1, cx), max(y1, cy)
	}
	if changed == 0 {
		return Rect{}, 0, cols * rows
	}
	cw, ch := obs.W/cols, obs.H/rows
	return Rect{X0: x0 * cw, Y0: y0 * ch, X1: (x1 + 1) * cw, Y1: (y1 + 1) * ch}, changed, cols * rows
}

// ann is one label placed away from its object and tied to it with a line.
type ann struct {
	label    string
	toX, toY int
	color    color.RGBA
}

// recognizedTextsOn returns the text read on the observation, or — when the
// frame is a light one that read no text — the last reading in the ring.
func (s *Space) recognizedTextsOn(obs *Observation) []recognizedText {
	if t := recognizedTexts(obs); len(t) > 0 {
		return t
	}
	s.mu.RLock()
	defer s.mu.RUnlock()
	for i := len(s.frames) - 1; i >= 0 && i >= len(s.frames)-5; i-- {
		if t := recognizedTexts(s.frames[i]); len(t) > 0 {
			return t
		}
	}
	return nil
}

// recognizedText is one line of text the engine read from the pixels.
type recognizedText struct {
	text string
	conf float64
	rect Rect
}

// recognizedTexts lists what the letter reader read on the frame: every
// label whose reading is known (its words), in reading order. A lone glyph
// (a key's digit, a stray mark) is not a line of text and is left out; the
// same box is listed once.
func recognizedTexts(obs *Observation) []recognizedText {
	if obs == nil {
		return nil
	}
	var out []recognizedText
	seen := map[Rect]bool{}
	// The labels the letter reader read: the text prober's label boxes, each
	// carrying its reading ("text") and how sure the reading was ("textConf").
	for _, ev := range obs.Evidence("desktop.label") {
		if ev == nil || ev.Details == nil {
			continue
		}
		text := strings.TrimSpace(ev.DetailString("text"))
		if text == "" || ev.DetailBool("single") {
			continue
		}
		if seen[ev.Rect] {
			continue
		}
		seen[ev.Rect] = true
		out = append(out, recognizedText{text: text, conf: ev.DetailFloat("textConf"), rect: ev.Rect})
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].rect.Y0 != out[j].rect.Y0 {
			return out[i].rect.Y0 < out[j].rect.Y0
		}
		return out[i].rect.X0 < out[j].rect.X0
	})
	return out
}

// drawTextPack draws the pack of recognized text: a bordered box with a
// heading and one row per reading (the words, and how sure the reader was).
func drawTextPack(img *image.RGBA, r Rect, head string, lines []string, c color.RGBA) Rect {
	face := basicfont.Face7x13
	b := img.Bounds()
	box := Rect{X0: max(0, r.X0), Y0: max(0, r.Y0), X1: min(b.Dx(), r.X1), Y1: min(b.Dy(), r.Y1)}
	if box.X1 <= box.X0 || box.Y1 <= box.Y0 {
		return box
	}
	draw.Draw(img, image.Rect(box.X0, box.Y0, box.X1, box.Y1), image.NewUniform(color.RGBA{0, 0, 0, 0xb8}), image.Point{}, draw.Over)
	drawOutline(img, box, c)
	lh := face.Metrics().Height.Ceil() + 4
	asc := face.Metrics().Ascent.Ceil()
	d := font.Drawer{Dst: img, Face: face}
	d.Src = image.NewUniform(c)
	d.Dot = fixed.P(box.X0+4, box.Y0+4+asc)
	d.DrawString(head)
	d.Src = image.NewUniform(color.RGBA{0xff, 0xff, 0xff, 0xff})
	for i, l := range lines {
		d.Dot = fixed.P(box.X0+4, box.Y0+4+lh+i*lh+asc)
		d.DrawString(l)
	}
	return box
}
