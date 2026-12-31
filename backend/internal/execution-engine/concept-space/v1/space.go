package conceptspace

import (
	"context"
	"fmt"
	"image"
	"math"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"thunderhead/internal/config"
)

// Config holds the engine's tunables.
type Config struct {
	IdentifyThreshold float64 // posterior needed to mark an instance identified
	HardThreshold     float64 // confidence needed to confirm a hard requirement
	MaxAnchors        int     // candidates evaluated per concept
	FrameRing         int     // observations kept for the UI and diff probers
	EnvLearnRate      float64 // EMA rate of environment statistics (0..1)
	EntropySpike      float64 // sentinel change fraction that triggers revalidation
	VisualOnly        bool    // hands only: no host commands, everything through the screen
	SamplesDir        string  // labeled examples taught when the environment is first seen
}

// DefaultConfig returns the default tunables.
func DefaultConfig() Config {
	return Config{IdentifyThreshold: 0.65, HardThreshold: 0.5, MaxAnchors: 8, FrameRing: 3, EnvLearnRate: 0.2, EntropySpike: 0.02}
}

// Space is the living concept space: the graph, its probers, everything
// learned about the current environment and the recent observations.
type Space struct {
	mu       sync.RWMutex
	graph    *Graph
	store    Store
	env      string
	registry *ProberRegistry
	config   Config

	learned    map[string]Learned
	envStats   map[string]float64
	scores     map[string]ProberScore
	runtime    map[string]*ProberScore
	dirty      map[string]bool
	statDirty  map[string]bool
	prototypes map[string][]Prototype
	vocab      map[string]bool

	// The version ledger of concepts and working memory (shared with memory).
	revisions *RevisionLog

	frames   []*Observation
	frameSeq int64
	sentinel *Sentinel

	// Background full observation for the live engine view (at most one in
	// flight): frames never wait for the expensive observation itself.
	obsMu     sync.Mutex
	observing bool
	obsErrAt  time.Time

	// The high-entropy areas of the latest full observation, isolated in
	// bounding boxes by the entropy prober (drawn as invisible boxes).
	entropyAreas []HighEntropyRegion

	// The desktop image as it was when nothing covered it (every bgStride
	// pixels): what "the desktop" looks like at each place when it is a
	// wallpaper and has no single color.
	bgVal      []rgb
	bgKnown    []bool
	bgW, bgH   int
	bgPrev     []rgb       // each cell's value in the previous frame (prevAt > 0: valid)
	bgPrevAt   []int64     // unix ms of that previous frame; 0 when none
	bgChanged  []int64     // since when a known cell has been different
	bgAnyKnown atomic.Bool // some cell is known (read without the space's lock)

	step         *StepState
	recordPixels atomic.Bool   // record individual pixel reads for the overlay
	notAGI       atomic.Bool   // the desktop's window list is ground truth that tunes pixel detection
	taughtRect   map[Rect]bool // windows already taught (keyed by bounds)

	current         *Episode
	seenOnScreen    []*Instance // what the last full look saw on screen (the engine view labels every frame from it)
	episodes        []EpisodeRecord
	memory          *ConceptMemory
	llmBackoffUntil time.Time
	llmLastErr      string

	// The appearance the current task described ("the little blue
	// rectangle"): a soft prior the visual probers consult, nil when the task
	// described nothing visual. Atomic so probers read it without the lock.
	hints      atomic.Pointer[VisualHints]
	lookTarget atomic.Pointer[string]
	lookScope  atomic.Pointer[lookScopeValue]

	// tasksActive counts the tasks running now (a task restores a crash page
	// it meets itself; the idle crash watcher stays out of its way).
	tasksActive atomic.Int32
	crashMu     sync.Mutex
	crashWatch  *crashWatch
}

var defaultSpace struct {
	sync.Mutex
	s   *Space
	err error
}

// Default returns the process-wide concept space, opening the SQLite store
// in the data directory on first use.
func Default() (*Space, error) {
	defaultSpace.Lock()
	defer defaultSpace.Unlock()
	if defaultSpace.s != nil || defaultSpace.err != nil {
		return defaultSpace.s, defaultSpace.err
	}
	path := filepath.Join(config.GetDataDir(), "concept-space.db")
	s, err := Open(path, "")
	if err == nil {
		// Labeled examples (screenshots + labels.json) dropped here teach the
		// engine what concepts look like in this environment; the directory
		// lives in the persistent data directory.
		s.config.SamplesDir = filepath.Join(config.GetDataDir(), "concept-space", "samples")
	}
	if err != nil {
		defaultSpace.err = err
		return nil, err
	}
	defaultSpace.s = s
	return s, nil
}

// SetDefault installs a space as the process-wide instance (tests).
func SetDefault(s *Space) {
	defaultSpace.Lock()
	defaultSpace.s = s
	defaultSpace.err = nil
	defaultSpace.Unlock()
}

// Open creates a space backed by a SQLite database file (":memory:" works).
func Open(dbPath, env string) (*Space, error) {
	store, err := OpenSQLiteStore(dbPath)
	if err != nil {
		return nil, err
	}
	s, err := NewSpace(store, env, DefaultConfig())
	if err != nil {
		_ = store.Close()
		return nil, err
	}
	return s, nil
}

// revisionRestoreLimit is how many recent revisions are loaded into memory
// when a space opens. Older history stays in the store and is loaded on demand
// (per entity) or merged into recent queries.
const revisionRestoreLimit = 2000

// NewSpace creates a space over a store, seeds the graph and loads
// everything learned for the environment.
func NewSpace(store Store, env string, cfg Config) (*Space, error) {
	return newSpace(store, env, cfg, true)
}

// newSpace is NewSpace with the catalog write optional: tests open a fresh
// in-memory store per test and never read the seeded catalog back, so
// skipping the write saves the dominant cost of opening a space.
func newSpace(store Store, env string, cfg Config, persistCatalog bool) (*Space, error) {
	if cfg.MaxAnchors <= 0 {
		cfg.MaxAnchors = 8
	}
	if cfg.FrameRing <= 0 {
		cfg.FrameRing = 3
	}
	if cfg.IdentifyThreshold <= 0 {
		cfg.IdentifyThreshold = 0.65
	}
	if cfg.HardThreshold <= 0 {
		cfg.HardThreshold = 0.5
	}
	if cfg.EnvLearnRate <= 0 {
		cfg.EnvLearnRate = 0.2
	}
	if cfg.EntropySpike <= 0 {
		cfg.EntropySpike = 0.02
	}
	s := &Space{
		graph:      SeedGraph(),
		store:      store,
		env:        env,
		registry:   NewProberRegistry(),
		config:     cfg,
		learned:    map[string]Learned{},
		envStats:   map[string]float64{},
		scores:     map[string]ProberScore{},
		runtime:    map[string]*ProberScore{},
		dirty:      map[string]bool{},
		statDirty:  map[string]bool{},
		prototypes: map[string][]Prototype{},
		revisions:  NewRevisionLog(),
		memory:     NewConceptMemory(),
		step:       &StepState{},
		taughtRect: map[Rect]bool{},
	}
	s.memory.SetRevisionLog(s.revisions)
	registerProbers(s)
	if persistCatalog {
		if err := store.SaveCatalog(s.graph); err != nil {
			return nil, fmt.Errorf("seed concept space: %w", err)
		}
	}
	// What the user asked to keep (goals, preferences, constraints,
	// remembered facts) is user-level, not per environment: it comes back
	// with the space whatever its screen size.
	if err := s.loadSemanticMemory(); err != nil {
		return nil, err
	}
	if err := s.loadEnv(); err != nil {
		return nil, err
	}
	// Restore revision history: all concept revisions (the engine reasons with
	// concepts and there are few; they are replayed onto the seeded graph
	// below) plus the recent working-memory history. Older revisions of any
	// entity are loaded from the store on demand. Restored revisions are
	// history, not new changes: they are not appended to the store again.
	var restored []Revision
	if revs, err := store.LoadRevisionsByScope(RevScopeConcept, 0); err == nil {
		restored = append(restored, revs...)
	}
	if revs, err := store.LoadRecentRevisions(time.Time{}, revisionRestoreLimit); err == nil {
		restored = append(restored, revs...)
	}
	if len(restored) > 0 {
		s.revisions.Restore(restored)
	}
	s.applyConceptRevisionsOnLoad()
	eps, err := store.ListEpisodes(50)
	if err != nil {
		return nil, err
	}
	s.episodes = eps
	return s, nil
}

// setEntropyAreas remembers the high-entropy areas of the latest observation.
func (s *Space) setEntropyAreas(areas []HighEntropyRegion) {
	s.mu.Lock()
	s.entropyAreas = areas
	s.mu.Unlock()
}

// EntropyAreas are the high-entropy areas of the latest observation.
func (s *Space) EntropyAreas() []HighEntropyRegion {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return append([]HighEntropyRegion(nil), s.entropyAreas...)
}

// loadSemanticMemory loads the durable semantic memory (goals and the
// elements the user asked to keep) back into working memory.
func (s *Space) loadSemanticMemory() error {
	elements, err := s.store.LoadSemanticElements()
	if err != nil {
		return err
	}
	goals, err := s.store.LoadGoals()
	if err != nil {
		return err
	}
	s.memory.RestoreSemantic(elements, goals)
	return nil
}

// SetVisualHints installs the appearance the current task described ("the
// little blue rectangle"); nil (or empty) clears it.
func (s *Space) SetVisualHints(h *VisualHints) {
	if h == nil || h.Empty() {
		s.hints.Store(nil)
		return
	}
	s.hints.Store(h)
}

// VisualHints returns the appearance the current task described, or nil.
func (s *Space) VisualHints() *VisualHints { return s.hints.Load() }

// SetLookTarget names the concept the current task is about: a described look
// is looked for as that thing only (three orange buttons on a page are "the
// orange button" the request named, never a crash page's button).
func (s *Space) SetLookTarget(id string) { s.lookTarget.Store(&id) }

// LookTarget returns the concept the current task is about ("" when none).
func (s *Space) LookTarget() string {
	if p := s.lookTarget.Load(); p != nil {
		return *p
	}
	return ""
}

// lookScopeValue is where a described look is looked for: the window a
// request named (its program word, if any), or "" for the page/screen.
type lookScopeValue struct {
	Kind   string // page | window | screen
	Window string // the program word naming the window ("terminal", "browser")
}

// SetLookScope names the context a described look is looked for in: "window"
// (the window the request named or the active one), "page" (the web page a
// browser shows) or "screen" (the whole screen); "" leaves it to lookArea.
func (s *Space) SetLookScope(kind, window string) {
	if kind == "" && window == "" {
		s.lookScope.Store(nil)
		return
	}
	s.lookScope.Store(&lookScopeValue{Kind: kind, Window: window})
}

// LookScope returns the context a described look is looked for in.
func (s *Space) LookScope() (kind, window string) {
	if p := s.lookScope.Load(); p != nil {
		return p.Kind, p.Window
	}
	return "", ""
}

// loadEnv loads learned weights, statistics, scores and prototypes for the environment.
func (s *Space) loadEnv() error {
	if s.env == "" {
		return nil
	}
	learned, err := s.store.LoadLearned(s.env)
	if err != nil {
		return err
	}
	prototypes, err := s.store.LoadPrototypes(s.env)
	if err != nil {
		return err
	}
	stats, err := s.store.LoadEnvStats(s.env)
	if err != nil {
		return err
	}
	scores, err := s.store.LoadScores()
	if err != nil {
		return err
	}
	facts, err := s.store.LoadFacts(s.env)
	if err != nil {
		return err
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	s.learned = learned
	s.envStats = stats
	s.applyTunableStats()
	s.prototypes = map[string][]Prototype{}
	for _, pt := range prototypes {
		s.prototypes[pt.ConceptID] = append(s.prototypes[pt.ConceptID], pt)
	}
	for _, sc := range scores {
		if sc.Source != "runtime" {
			s.scores[scoreKey(sc.ProberID, sc.ConceptID, sc.Source)] = sc
		}
	}
	// What the engine durably knew about this environment comes back with it.
	s.memory.Restore(facts)
	return nil
}

// SetEnv switches the environment (screen size) and reloads its learned state.
func (s *Space) SetEnv(env string) error {
	s.mu.Lock()
	if s.env == env {
		s.mu.Unlock()
		return nil
	}
	s.env = env
	s.learned = map[string]Learned{}
	s.envStats = map[string]float64{}
	s.prototypes = map[string][]Prototype{}
	samples := s.config.SamplesDir
	s.mu.Unlock()
	if err := s.loadEnv(); err != nil {
		return err
	}
	if samples != "" {
		if _, err := os.Stat(samples); err == nil {
			if n, err := s.ImportSamples(samples); err != nil {
				logf("teaching samples in %s: %v", samples, err)
			} else if n > 0 {
				logf("learned %d pixel patterns from examples in %s", n, samples)
			}
		}
	}
	return nil
}

// Env returns the environment key.
func (s *Space) Env() string {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return s.env
}

// Graph returns the concept graph (read-only after open).
func (s *Space) Graph() *Graph { return s.graph }

// Registry returns the prober registry.
func (s *Space) Registry() *ProberRegistry { return s.registry }

// Config returns the tunables.
func (s *Space) Config() Config { return s.config }

// Memory returns the working concept memory and world timeline.
func (s *Space) Memory() *ConceptMemory { return s.memory }

// Step returns the investigation (step mode) switch.
func (s *Space) Step() *StepState { return s.step }

// LLMAllowed reports whether an optional LLM call may be attempted right now
// (returns false during cooldown after a recent API failure so the engine
// keeps moving locally without stalling).
func (s *Space) LLMAllowed() bool {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return time.Now().After(s.llmBackoffUntil)
}

// RecordLLMFailure puts optional LLM calls into a brief cooldown and notes the
// failure in working memory without stopping the engine.
func (s *Space) RecordLLMFailure(err error) {
	s.mu.Lock()
	s.llmBackoffUntil = time.Now().Add(45 * time.Second)
	if err != nil {
		s.llmLastErr = err.Error()
	}
	s.mu.Unlock()
	if err != nil && s.memory != nil {
		s.memory.SetFact("llm.last-error", "", err.Error(), 1.0, "probe", 2*time.Minute)
	}
}

// Close flushes and closes the store.
func (s *Space) Close() error {
	_ = s.Flush()
	s.StopCrashWatch()
	if sent := s.sentinel; sent != nil {
		sent.stop()
		s.sentinel = nil
	}
	if s.store != nil {
		return s.store.Close()
	}
	return nil
}

// NewObservation wraps a captured frame and keeps it in the ring.
func (s *Space) NewObservation(img image.Image, windows string, cursor image.Point, hasCursor bool, latency time.Duration) *Observation {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.frameSeq++
	var prev *Observation
	if n := len(s.frames); n > 0 {
		prev = s.frames[n-1]
	}
	var obs *Observation
	if prev != nil && img != nil && prev.Img != nil && len(prev.Pix) > 0 {
		if sameImage(img, prev.Img) {
			// The very same capture handed over again (the frame did not
			// change): its pixels are shared, not converted once more.
			obs = newObservation(s.frameSeq, img, prev, prev.Pix, prev.W, prev.H, true)
		} else {
			pix, w, h := toRGB(img)
			obs = newObservation(s.frameSeq, img, prev, pix, w, h, w == prev.W && h == prev.H && pixEqual(pix, prev.Pix))
		}
	} else {
		obs = NewObservation(s.frameSeq, img, prev)
	}
	obs.space = s
	obs.Windows = windows
	obs.CursorX, obs.CursorY, obs.HasCursor = cursor.X, cursor.Y, hasCursor
	obs.CaptureLatency = latency
	s.frames = append(s.frames, obs)
	if len(s.frames) > s.config.FrameRing {
		s.frames = s.frames[len(s.frames)-s.config.FrameRing:]
	}
	return obs
}

// NewPrivateObservation wraps a frame for a background goroutine (the crash
// watch) without putting it in the shared frame ring: the frame is probed by
// that goroutine alone, never concurrently with a running task.
func (s *Space) NewPrivateObservation(img image.Image, windows string) *Observation {
	s.mu.Lock()
	s.frameSeq++
	id := s.frameSeq
	s.mu.Unlock()
	obs := NewObservation(id, img, nil)
	obs.space = s
	obs.Windows = windows
	return obs
}

// LatestFrame returns the most recent observation (nil when none).
func (s *Space) LatestFrame() *Observation {
	s.mu.RLock()
	defer s.mu.RUnlock()
	if len(s.frames) == 0 {
		return nil
	}
	return s.frames[len(s.frames)-1]
}

// Frame returns an observation by id.
func (s *Space) Frame(id int64) *Observation {
	s.mu.RLock()
	defer s.mu.RUnlock()
	for _, f := range s.frames {
		if f.ID == id {
			return f
		}
	}
	return nil
}

// words is the vocabulary the letter reader knows: every word of the
// concept names and aliases, to settle letters alike at a small size.
func (s *Space) words() map[string]bool {
	s.mu.RLock()
	if s.vocab != nil {
		s.mu.RUnlock()
		return s.vocab
	}
	s.mu.RUnlock()
	v := map[string]bool{}
	for _, c := range s.graph.Concepts() {
		for _, w := range Tokenize(c.Name) {
			v[w] = true
		}
		for _, a := range c.Aliases {
			for _, w := range Tokenize(a) {
				v[w] = true
			}
		}
	}
	// The glue of English and the words desktop messages are made of: the
	// concept space has no concept for "the" or "to", but a label is read
	// word by word and these words settle letters alike at a small size
	// (l/I/1, rn/m, c/e).
	for _, w := range []string{
		"the", "of", "and", "to", "or", "a", "an", "in", "on", "at", "by", "for", "with", "from", "into", "onto",
		"over", "under", "up", "down", "out", "off", "is", "are", "was", "were", "be", "been", "not", "no", "yes",
		"as", "than", "that", "this", "these", "those", "it", "its", "if", "then", "else", "when", "where", "what",
		"which", "who", "whom", "whose", "why", "how", "can", "could", "will", "would", "shall", "should", "may",
		"might", "must", "have", "has", "had", "do", "does", "did", "done", "more", "most", "all", "any", "some",
		"each", "every", "other", "another", "only", "own", "same", "too", "very", "just", "also", "now", "still",
		"after", "before", "between", "through", "while", "because", "about", "without", "during", "since", "until",
		"again", "once", "ever", "never", "always", "often", "first", "second", "next", "last", "such",
		"run", "program", "open", "new", "file", "files", "edit", "view", "go", "bookmarks", "help", "quit", "exit",
		"settings", "preferences", "system", "tools", "window", "close", "ok", "cancel", "apply", "user", "home",
		"root", "desktop", "documents", "downloads", "pictures", "music", "videos", "trash",
		"failed", "failure", "error", "cannot", "unable", "missing", "found", "command", "child", "process",
		"execute", "execve", "directory", "permission", "denied", "invalid", "unknown", "exists", "exist",
		"already", "available", "install", "installed", "package", "repository", "update", "upgrade", "warning",
		"please", "try", "sure", "make", "made", "using", "used", "started", "stopped", "running", "success",
	} {
		v[w] = true
	}
	s.mu.Lock()
	s.vocab = v
	s.mu.Unlock()
	return v
}

// ensureEvidence runs the probers able to find a concept (its own, or those
// of the concepts that propose instances for it) until evidence exists on
// the observation.
func (s *Space) ensureEvidence(ctx context.Context, obs *Observation, conceptID string, depth int) error {
	if depth > 6 || ctx.Err() != nil {
		return ctx.Err()
	}
	c, ok := s.graph.Get(conceptID)
	if !ok {
		return nil
	}
	ids := []string{conceptID}
	if len(c.Probers) == 0 {
		ids = s.graph.AnchorConcepts(conceptID)
	}
	// A visual concept (one with an entropy profile) is also looked for by
	// its entropy: the entropy prober runs once per observation.
	if c.Entropy != nil && !containsString(c.Probers, "pixel.entropy") {
		if p := s.registry.Get("pixel.entropy"); p != nil && len(p.Needs()) == 0 {
			key := p.ID() + "|screen"
			if !obs.Ran(key) {
				obs.MarkRan(key, ProberRun{ProberID: p.ID(), ConceptID: conceptID, Scope: "screen", At: time.Now()})
				if err := s.runProber(ctx, p, obs, Scope{ConceptID: conceptID}); err != nil {
					return err
				}
			}
		}
	}
	for _, id := range ids {
		c, ok := s.graph.Get(id)
		if !ok {
			continue
		}
		for _, pid := range c.Probers {
			p := s.registry.Get(pid)
			if p == nil || (obs.StaticOnly && p.Kind() == "dynamic") {
				continue
			}
			needs := p.Needs()
			if len(needs) == 0 {
				key := p.ID() + "|screen"
				if p.ID() == "pixel.synth" || p.ID() == "x11.env" {
					// These probers answer about one named concept at a time
					// (the environment of "kde", the locker of "de.lock-screen"):
					// the run is keyed per concept so one concept's run does not
					// swallow the other's answer.
					key = p.ID() + "|" + c.ID + "|screen"
				}
				if !obs.Ran(key) {
					obs.MarkRan(key, ProberRun{ProberID: p.ID(), ConceptID: c.ID, Scope: "screen", At: time.Now()})
					if err := s.runProber(ctx, p, obs, Scope{ConceptID: c.ID}); err != nil {
						return err
					}
				}
				continue
			}
			for _, need := range needs {
				if err := s.ensureEvidence(ctx, obs, need, depth+1); err != nil {
					return err
				}
				fanout := 6
				if f, ok := p.(interface{ Fanout() int }); ok {
					fanout = f.Fanout()
				}
				cands := obs.Evidence(need)
				if p.ID() == "pixel.letters" {
					// A window's content is read before the desktop's chrome:
					// a calculator's buttons are what a task acts on, the
					// panel's labels are read a hundred times already. Within
					// each, the more confident first (the budget is finite).
					wins := x11WindowsOf(obs)
					inside := func(e *Evidence) bool {
						cx, cy := e.Rect.Center()
						for _, w := range wins {
							if w.app() && !w.OverrideRedirect && w.rect().ContainsPoint(cx, cy) {
								return true
							}
						}
						return false
					}
					cands = append([]*Evidence(nil), cands...)
					sort.SliceStable(cands, func(i, j int) bool {
						a, b := inside(cands[i]), inside(cands[j])
						if a != b {
							return a
						}
						return cands[i].Conf > cands[j].Conf
					})
					// A label of the web page a browser shows is read by the
					// page text prober (see pageContentCovering): the letter
					// reader leaves the page's paragraphs to it.
					areas := pageAreas(obs, s.graph)
					var kept []*Evidence
					for _, e := range cands {
						if e.Conf >= 0.15 && !rectInAreas(e.Rect, areas) {
							kept = append(kept, e)
						}
					}
					cands = kept
				}
				anchors := topEvidence(cands, fanout, 0.15)
				if p.ID() == "pixel.letters" {
					anchors = cands
					if len(anchors) > fanout {
						anchors = anchors[:fanout]
					}
				}
				for _, anchor := range anchors {
					key := p.ID() + "|" + anchor.ID
					if obs.Ran(key) {
						continue
					}
					obs.MarkRan(key, ProberRun{ProberID: p.ID(), ConceptID: c.ID, Scope: anchor.ID, At: time.Now()})
					if p.ID() == "pixel.pager" {
						logf("pager: run on panel anchor %v (%s)", anchor.Rect, c.ID)
					}
					if err := s.runProber(ctx, p, obs, Scope{ConceptID: c.ID, Rect: anchor.Rect, Anchor: anchor}); err != nil {
						return err
					}
				}
			}
		}
	}
	s.ensureLookProber(ctx, obs, c)
	return nil
}

// ensureLookProber runs the colour staircase prober for a concept when the
// request described what the thing looks like ("the orange button"): the
// prober is constructed on the fly from the described look — no concept lists
// it — and is scoped to the page content when a browser page is the context.
func (s *Space) ensureLookProber(ctx context.Context, obs *Observation, c *Concept) {
	if c == nil || c.Kind != KindDesktop || !hintsApplyToConcept(c.ID) || !lookProbeable(c, s.graph) {
		return
	}
	// Only the thing the request is about: a described look is not evidence
	// for every button-like concept the graph holds (a crash page's restore
	// button is a desktop button too).
	if t := s.LookTarget(); t != "" && c.ID != t {
		return
	}
	hints := s.VisualHints()
	if hints == nil || len(hints.Colors) == 0 {
		return
	}
	p := s.registry.Get("pixel.look")
	if p == nil {
		return
	}
	key := p.ID() + "|" + c.ID + "|screen"
	if obs.Ran(key) {
		return
	}
	obs.MarkRan(key, ProberRun{ProberID: p.ID(), ConceptID: c.ID, Scope: "screen", At: time.Now()})
	_ = s.runProber(ctx, p, obs, Scope{ConceptID: c.ID})
}

// lookProbeable reports whether a concept is a thing found by its look: a
// clickable thing or a part of a page — a button, a page's element, an icon, a
// launcher — never a state, a surface or a whole window (a lock screen is not
// "the orange thing" because three orange buttons are on the page).
func lookProbeable(c *Concept, g *Graph) bool {
	if c == nil || g == nil {
		return false
	}
	for _, kind := range []string{"desktop.button", "desktop.actionable", "web.page.element", "desktop.icon", "desktop.launcher", "desktop.toggle"} {
		if g.IsA(c.ID, kind) {
			return true
		}
	}
	return false
}

// ensureProber runs one prober for every evidence of a concept (the panel's
// items), without the fan-out that looking for the concept itself would do.
func (s *Space) ensureProber(ctx context.Context, obs *Observation, proberID, conceptID, of string) error {
	p := s.registry.Get(proberID)
	if p == nil {
		return nil
	}
	if err := s.ensureEvidence(ctx, obs, of, 0); err != nil {
		return err
	}
	var areas []Rect
	if proberID == "pixel.letters" {
		areas = pageAreas(obs, s.graph)
	}
	for _, anchor := range obs.Evidence(of) {
		if rectInAreas(anchor.Rect, areas) {
			continue // the page text prober reads a browser page's text
		}
		key := p.ID() + "|" + anchor.ID
		if obs.Ran(key) {
			continue
		}
		obs.MarkRan(key, ProberRun{ProberID: p.ID(), ConceptID: conceptID, Scope: anchor.ID, At: time.Now()})
		if err := s.runProber(ctx, p, obs, Scope{ConceptID: conceptID, Rect: anchor.Rect, Anchor: anchor}); err != nil {
			return err
		}
	}
	return nil
}

// runProber executes one prober with an instrumented pixel reader and
// records its evidence, latency, hits and pixel reads.
func (s *Space) runProber(ctx context.Context, p Prober, obs *Observation, scope Scope) error {
	scope.Space = s
	px := &Pixels{obs: obs, prober: p.ID()}
	start := time.Now()
	evs, err := safeProbe(p, ctx, obs, px, scope)
	latency := time.Since(start)
	for _, e := range evs {
		if e.Conf <= 0 {
			continue
		}
		// The same thing found twice (two scopes over one header, bands that
		// overlap) is one evidence: a near-identical rect of the same prober
		// and concept already on record replaces it — or one whose center lies
		// within a few pixels (a header seen by two scopes with slightly
		// different bounds).
		dup := false
		cx, cy := e.Rect.Center()
		for _, o := range obs.evidenceAll(e.ConceptID) {
			if o.ProberID != e.ProberID {
				continue
			}
			ox, oy := o.Rect.Center()
			if o.Rect.IoU(e.Rect) >= 0.8 || (abs64(ox-cx) <= 8 && abs64(oy-cy) <= 8 && abs64(o.Rect.W()-e.Rect.W()) <= 12) {
				dup = true
				break
			}
		}
		if dup {
			continue
		}
		// A window header or window button never lies inside a panel: what
		// the probers see there are the panel's own buttons and the task
		// list (a header prober run on the panel's lower edge is a false
		// positive that would be clicked as a window's control).
		if (e.ConceptID == "desktop.window-header" || e.ConceptID == "desktop.window-button" || strings.HasPrefix(e.ConceptID, "desktop.window-button.")) && inPanel(obs, e.Rect) {
			continue
		}
		// A calculator's digit or operation button is inside a window, never
		// in a panel: a digit the letter reader sees on the panel's clock is
		// not a digit button to press.
		if (strings.HasPrefix(e.ConceptID, "desktop.button-digit-") || e.ConceptID == "desktop.number-pad" || e.ConceptID == "desktop.display-area") && inPanel(obs, e.Rect) {
			continue
		}
		// What the user said the thing looks like (shape, color family, size)
		// is a soft prior: it orders candidates and nudges a confidence, never
		// makes a thing appear the prober did not find.
		if hints := s.VisualHints(); hints != nil {
			applyHintsToEvidence(obs, px, e, hints)
		}
		e.LatencyMs = float64(latency.Microseconds()) / 1000
		obs.Add(e)
	}
	if err != nil {
		logf("prober %s failed: %v", p.ID(), err)
	}
	obs.CompleteRun(latency, len(evs), px.Reads())
	s.recordRun(p.ID(), scope.ConceptID, latency, len(evs))
	return nil
}

// backgroundGateExempt are the concepts that are the desktop itself or lie
// on it without covering it (the cursor).
var backgroundGateExempt = map[string]bool{"background": true, "desktop": true, "de.lock-screen": true, "desktop.cursor": true, "desktop.window-header": true, // a title bar is never the empty desktop, even where the desktop was learned under it
	CMenu: true, "desktop.context-menu": true, "desktop.dropdown": true, "desktop.dialog": true} // popups: often translucent, always over the desktop

// frameWidth is the width of the last frame (1920 when there was none).
func (s *Space) frameWidth() int {
	if f := s.LatestFrame(); f != nil && f.W > 0 {
		return f.W
	}
	return 1920
}

func scoreKey(prober, concept, source string) string { return prober + "|" + concept + "|" + source }

// recordRun accumulates runtime statistics of a prober.
// inPanel reports whether a rect lies mostly inside one of the panels.
func inPanel(obs *Observation, r Rect) bool {
	for _, pn := range obs.evidenceAll(CPanel) {
		if pn.DetailBool("partial") || pn.Rect.W() < obs.W/3 {
			continue
		}
		if pn.Rect.Intersection(r).Area()*10 >= r.Area()*6 {
			return true
		}
	}
	return false
}

func (s *Space) recordRun(prober, concept string, latency time.Duration, hits int) {
	s.mu.Lock()
	defer s.mu.Unlock()
	key := scoreKey(prober, concept, "runtime")
	sc := s.runtime[key]
	if sc == nil {
		sc = &ProberScore{ProberID: prober, ConceptID: concept, Source: "runtime"}
		s.runtime[key] = sc
	}
	sc.Runs++
	sc.TotalLatency += latency
	if hits > 0 {
		sc.Samples++
	}
	sc.UpdatedAt = time.Now()
}

// RecordOutcome records whether a prober's evidence led to the expected
// result (runtime scoring: hit → TP, miss → FP).
func (s *Space) RecordOutcome(prober, concept string, hit bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	key := scoreKey(prober, concept, "runtime")
	sc := s.runtime[key]
	if sc == nil {
		sc = &ProberScore{ProberID: prober, ConceptID: concept, Source: "runtime"}
		s.runtime[key] = sc
	}
	if hit {
		sc.TP++
	} else {
		sc.FP++
	}
	sc.UpdatedAt = time.Now()
}

// EdgeProb returns the effective probability of an edge: the seeded belief
// updated by outcomes observed in this environment, or the environment's
// observed frequency for environment beliefs.
func (s *Space) EdgeProb(e *Edge) float64 {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return s.edgeProb(e)
}

func (s *Space) edgeProb(e *Edge) float64 {
	if from, ok := s.graph.Get(e.From); ok && from.Kind == KindEnv {
		if v, ok := s.envStats["edge:"+e.ID]; ok {
			return v
		}
	}
	if e.Relation == RelMeans || e.Relation == RelDoneBy {
		if l, ok := s.learned[e.ID]; ok && l.Count() > 0 {
			return clamp01((PriorStrength*e.P + l.Successes) / (PriorStrength + l.Count()))
		}
	}
	return e.P
}

// FalsePositive returns the base rate of a concept's evidence among random
// candidates (how unspecific it is).
func (s *Space) FalsePositive(conceptID string) float64 {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return s.falsePositive(conceptID)
}

func (s *Space) falsePositive(conceptID string) float64 {
	if v, ok := s.envStats["fpr:"+conceptID]; ok {
		return clamp(v, 0.01, 0.99)
	}
	if c, ok := s.graph.Get(conceptID); ok {
		return clamp(c.FalsePositive, 0.01, 0.99)
	}
	return 0.3
}

// Prior returns the effective prior of a concept.
func (s *Space) Prior(c *Concept) float64 {
	s.mu.RLock()
	defer s.mu.RUnlock()
	if v, ok := s.envStats["prior:"+c.ID]; ok {
		return v
	}
	return c.Prior
}

// Reliability weights an edge's contribution by how reliable its probers
// proved to be in this environment (0.5..1.5).
func (s *Space) Reliability(e *Edge, evids []*Evidence) float64 {
	// Recognition is not trained per task: what a thing looks like is the
	// probers' business, and one failed click says nothing about whether the
	// thing was recognized. Only ways (means) and commands learn.
	return 1
}

// Learn records an outcome for an edge and the prober that confirmed it.
// When the outcome moves the edge's effective probability enough to matter,
// the source concept gets a new probability revision (with the successes and
// failures that produced it), so the evolution of a belief can be traversed.
func (s *Space) Learn(e *Edge, proberID string, success bool) {
	s.mu.Lock()
	defer s.mu.Unlock()
	now := time.Now()
	oldP := s.edgeProb(e)
	for _, key := range []string{e.ID, e.ID + "@" + proberID} {
		l := s.learned[key]
		if success {
			l.Successes++
		} else {
			l.Failures++
		}
		l.UpdatedAt = now
		s.learned[key] = l
		s.dirty[key] = true
	}
	newP := s.edgeProb(e)
	if math.Abs(newP-oldP) >= 0.005 {
		if from, ok := s.graph.Get(e.From); ok {
			s.ensureConceptBaselineLocked(from)
			changes := []Change{{Field: "edges." + e.ID, Old: edgeStateValue(e, oldP), New: edgeStateValue(e, newP)}}
			l := s.learned[e.ID]
			outcome := "failure"
			if success {
				outcome = "success"
			}
			meta := RevisionMeta{
				Cause: "learned", Source: proberID, Confidence: math.Abs(newP - oldP),
				Reason: fmt.Sprintf("outcome %s: probability %.3f → %.3f", outcome, oldP, newP),
				Data: map[string]any{
					"successes": l.Successes, "failures": l.Failures,
					"success": success, "prober": proberID,
				},
			}
			s.revisions.Record(meta.toRevision(RevScopeConcept, e.From, RevProbability, changes))
		}
	}
}

// ObserveEnv updates the environment statistics from an observation: where
// panels are, which shapes dominate the screen. These statistics keep the
// configuration fluid (they feed priors, environment beliefs and false
// positive rates).
func (s *Space) ObserveEnv(obs *Observation) {
	s.mu.Lock()
	a := s.config.EnvLearnRate
	ema := func(key string, v float64) {
		if old, ok := s.envStats[key]; ok {
			v = old*(1-a) + v*a
		}
		s.envStats[key] = v
		s.statDirty[key] = true
	}
	// The desktop's own color, remembered from frames where the desktop is
	// mostly empty: whatever differs from it over a large area later is
	// very likely a window, whatever the finer window probers say.
	//
	// A frame whose screen is mostly one or more application windows (two
	// calculators tiled side by side fill the screen with their light bodies;
	// a maximized window fills it all) is not the desktop: learning its
	// dominant color as the desktop's would make the panels and the wallpaper
	// look like window content from then on.
	px := &Pixels{obs: obs, prober: "pixel.screen"}
	est := px.RectEstimate(Rect{X0: 0, Y0: 0, X1: obs.W, Y1: obs.H}, 64, 24)
	covered := 0
	for _, w := range x11WindowsOf(obs) {
		if w.app() && !w.Minimized {
			covered += w.rect().Clamp(obs.W, obs.H).Area()
		}
	}
	windowsCover := int64(covered)*4 > int64(obs.W)*int64(obs.H)
	var bgColor rgb
	bgChanged := false
	if est.Share >= 0.7 && !windowsCover {
		bgColor = quantizeRGB(est.Color)
		if old, ok := s.envStats["desktop.color"]; ok {
			s.envStats["desktop.color"] = old*0.7 + float64(packColor(est.Color))*0.3
			// Compare what is on screen now with the last desktop color the
			// environment statistics held: a real recoloring (not the EMA
			// converging) is a new revision of the background in working
			// memory.
			oldRGB := rgb{uint8(int(old) >> 16), uint8(int(old) >> 8), uint8(int(old))}
			if dist(oldRGB, est.Color) >= 48 {
				bgChanged = true
			}
		} else {
			s.envStats["desktop.color"] = float64(packColor(est.Color))
			bgChanged = true
		}
		s.statDirty["desktop.color"] = true
	}
	s.learnBackground(obs)
	for _, de := range []string{"kde", "xfce", "gnome", "mate", "cinnamon"} {
		if len(obs.Evidence(de)) > 0 {
			s.graph.SetDE(de)
		}
	}
	// Panel positions.
	positions := map[string]bool{"top": false, "bottom": false, "left": false, "right": false}
	for _, e := range obs.Evidence("desktop.panel") {
		r := e.Rect
		if r.Y0 <= 2 && r.W() > r.H() {
			positions["top"] = true
		}
		if r.Y1 >= obs.H-2 && r.W() > r.H() {
			positions["bottom"] = true
		}
		if r.X0 <= 2 && r.H() > r.W() {
			positions["left"] = true
		}
		if r.X1 >= obs.W-2 && r.H() > r.W() {
			positions["right"] = true
		}
	}
	for pos, present := range positions {
		v := 0.0
		if present {
			v = 1
		}
		ema("panel."+pos, v)
	}
	// Shape frequencies.
	counts := map[string]int{"geo.rectangle": 0, "geo.ring": 0}
	total := 0
	for _, shape := range []string{"geo.rectangle", "geo.ring"} {
		n := len(obs.Evidence(shape))
		counts[shape] = n
		total += n
	}
	if total > 0 {
		for shape, n := range counts {
			ema("shape."+shape, float64(n)/float64(total))
		}
		for _, e := range s.graph.Out("env.common-shape", RelIs) {
			if v, ok := s.envStats["shape."+e.To]; ok {
				s.envStats["edge:"+e.ID] = v
				s.statDirty["edge:"+e.ID] = true
			}
		}
	}
	s.mu.Unlock()
	// A changed background color is a new revision of the background concept
	// in working memory, with when, what changed and why (observed on screen).
	if bgChanged {
		hex := rgbHex(bgColor)
		s.Memory().SetFactMeta("background.color", "background", hex, 0.9, "observation", 0, RevisionMeta{
			Cause: "observed", Source: "screen", Confidence: 0.85,
			Reason: "desktop background color observed: " + hex,
		})
	}
}

// quantizeRGB drops the lowest bits of each channel so sampling noise does not
// masquerade as a color change.
func quantizeRGB(c rgb) rgb {
	return rgb{R: c.R &^ 7, G: c.G &^ 7, B: c.B &^ 7}
}

// rgbHex renders a color as "#rrggbb".
func rgbHex(c rgb) string {
	return fmt.Sprintf("#%02x%02x%02x", c.R, c.G, c.B)
}

// Flush persists learned weights, statistics and runtime scores.
func (s *Space) Flush() error {
	s.mu.Lock()
	learned := map[string]Learned{}
	for k := range s.dirty {
		learned[k] = s.learned[k]
	}
	stats := map[string]float64{}
	for k := range s.statDirty {
		stats[k] = s.envStats[k]
	}
	var scores []ProberScore
	for _, sc := range s.runtime {
		if sc.TP > 0 || sc.FP > 0 {
			scores = append(scores, *sc)
		}
	}
	env := s.env
	s.dirty = map[string]bool{}
	s.statDirty = map[string]bool{}
	s.mu.Unlock()
	elements, removedElements, goals, removedGoals := s.memory.DrainSemanticDirty()
	revs := s.revisions.DrainDirty()
	if s.store == nil {
		return nil
	}
	// Semantic memory (goals, preferences, constraints, remembered things) is
	// user-level, not per environment: it is written whatever the env.
	for _, key := range removedElements {
		if err := s.store.DeleteSemanticElement(key); err != nil {
			return err
		}
	}
	for _, el := range elements {
		if err := s.store.SaveSemanticElement(el); err != nil {
			return err
		}
	}
	for _, id := range removedGoals {
		if err := s.store.DeleteGoal(id); err != nil {
			return err
		}
	}
	for _, g := range goals {
		if err := s.store.SaveGoal(g); err != nil {
			return err
		}
	}
	// Revision history is not scoped to an environment: concepts are global
	// and working-memory revisions carry their env in the fact itself.
	if len(revs) > 0 {
		if err := s.store.AppendRevisions(revs); err != nil {
			return err
		}
	}
	if env == "" {
		return nil
	}
	upserts, removed := s.memory.DrainDirty()
	for k, l := range learned {
		if err := s.store.SaveLearned(env, k, l); err != nil {
			return err
		}
	}
	for k, v := range stats {
		if err := s.store.SaveEnvStat(env, k, v); err != nil {
			return err
		}
	}
	for _, sc := range scores {
		if err := s.store.SaveScore(sc); err != nil {
			return err
		}
	}
	for _, key := range removed {
		if err := s.store.DeleteFact(env, key); err != nil {
			return err
		}
	}
	for _, f := range upserts {
		if err := s.store.SaveFact(env, f); err != nil {
			return err
		}
	}
	return nil
}

// countPrototypes returns how many pixel patterns are known for a concept.
func (s *Space) countPrototypes(conceptID string) int {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return len(s.prototypes[conceptID])
}

// hasPrototypeProber reports whether a concept can be recognized by pixel patterns.
// hasRepresentative reports whether a pattern of the concept was taught or
// learned (the pixel prototype a launcher or an icon is found by).
func (s *Space) hasRepresentative(conceptID string) bool {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return len(s.prototypes[conceptID]) > 0
}

func (s *Space) hasPrototypeProber(conceptID string) bool {
	for _, cid := range s.graph.Lineage(conceptID) {
		if c, ok := s.graph.Get(cid); ok {
			for _, p := range c.Probers {
				if p == "pixel.prototype" {
					return true
				}
			}
		}
	}
	return false
}

// SamplesDir returns the directory of labeled examples.
func (s *Space) SamplesDir() string { return s.config.SamplesDir }

// CountPrototypes returns how many pixel patterns are known for a concept.
func (s *Space) CountPrototypes(conceptID string) int { return s.countPrototypes(conceptID) }

// FramesKept is the number of observations held in memory (for the UI and
// diff probers).
func (s *Space) FramesKept() int {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return len(s.frames)
}

// WriteTaskLog keeps everything about one task — the request, the target,
// every plan considered, every observation, action, expectation and its
// outcome, the recognition chains — as one JSON file under
// <data>/concept-space/tasks/, so an execution can be replayed and every
// decision studied later.
func (s *Space) WriteTaskLog(ep *Episode, detail []byte) {
	if config.GetDataDir() == "" {
		return // no data directory (tests): nothing to keep
	}
	dir := filepath.Join(config.GetDataDir(), "concept-space", "tasks")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		logf("task log: %v", err)
		return
	}
	name := fmt.Sprintf("%s-%s.json", ep.StartedAt.UTC().Format("20060102T150405.000000000Z"), sanitizeName(ep.TaskID))
	path := filepath.Join(dir, name)
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, detail, 0o644); err != nil {
		logf("task log: %v", err)
		return
	}
	_ = os.Rename(tmp, path)
}

func sanitizeName(s string) string {
	var b strings.Builder
	for _, c := range s {
		if c >= 'a' && c <= 'z' || c >= 'A' && c <= 'Z' || c >= '0' && c <= '9' || c == '-' || c == '_' {
			b.WriteRune(c)
		}
	}
	if b.Len() == 0 {
		return "task"
	}
	return b.String()
}

// packColor packs a color into one integer (stored as a statistic).
func packColor(c rgb) int { return int(c.R)<<16 | int(c.G)<<8 | int(c.B) }

const (
	bgStride    = 8  // one remembered pixel per 8×8 of screen
	bgTolerance = 28 // how far from the remembered image a desktop pixel may be
)

// learnBackground keeps the desktop image itself, cell by cell. A wallpaper
// has no single color, so the desktop's color cannot tell a window from it;
// the pixels the desktop had at each place can. A cell is learned when it
// is not under a window, a menu or a dialog and has been still over two
// frames (so a window that is open is never learned as desktop; its cells
// are learned once it is gone); a known cell that has been different for
// ten minutes becomes desktop itself (a changed wallpaper). Nothing is
// learned while the screen is locked.
func (s *Space) learnBackground(obs *Observation) {
	if _, ok := s.envStats["desktop.color"]; ok && !s.anyBackgroundKnown() {
		return // a flat desktop: its color is enough
	}
	if len(obs.Evidence("de.lock-screen")) > 0 {
		s.bgPrevAt = nil
		return
	}
	gw, gh := (obs.W+bgStride-1)/bgStride, (obs.H+bgStride-1)/bgStride
	if len(s.bgVal) != gw*gh { // first time, or the screen changed size
		s.bgVal, s.bgKnown, s.bgPrev, s.bgPrevAt, s.bgChanged = make([]rgb, gw*gh), make([]bool, gw*gh), make([]rgb, gw*gh), make([]int64, gw*gh), make([]int64, gw*gh)
		s.bgW, s.bgH = gw, gh
		s.bgAnyKnown.Store(false)
	}
	now, nowMs := time.Now(), time.Now().UnixMilli()
	for i := range s.bgVal {
		x, y := (i%gw)*bgStride+bgStride/2, (i/gw)*bgStride+bgStride/2
		blocked := false
		for _, cid := range []string{CWindow, CMenu, "desktop.dialog"} {
			for _, e := range obs.evidenceAll(cid) { // not Evidence(): its gate would lock the space we hold
				if e.Rect.ContainsPoint(x, y) {
					blocked = true
					break
				}
			}
		}
		// A full-width panel is a thing too (the partial strips a wallpaper
		// produces are not: they are desktop and must be learned as such).
		for _, e := range obs.evidenceAll(CPanel) {
			if !e.DetailBool("partial") && e.Rect.W() >= obs.W/2 && e.Rect.ContainsPoint(x, y) {
				blocked = true
				break
			}
		}
		// So is anything the window manager says is an application window — even
		// one the pixels did not recognize in this frame (mid-move, mid-drag):
		// otherwise its pixels would be learned as "desktop", and the gate would
		// then hide the window at that place forever after.
		for _, w := range x11WindowsOf(obs) {
			if w.app() && !w.Minimized && w.rect().ContainsPoint(x, y) {
				blocked = true
				break
			}
		}
		// So is a desktop icon whose label was read as a name (Trash, Home):
		// it sits on the desktop but it is a thing one can act on.
		for _, cid := range []string{"desktop.launcher", "desktop.icon"} {
			for _, e := range obs.evidenceAll(cid) {
				if e.DetailBool("named") && e.Rect.ContainsPoint(x, y) {
					blocked = true
					break
				}
			}
		}
		if blocked { // under something: not desktop, and no memory of it
			s.bgPrevAt[i], s.bgChanged[i] = 0, 0
			continue
		}
		c := obs.Pix[min(obs.H-1, y)*obs.W+min(obs.W-1, x)]
		if !s.bgKnown[i] {
			if s.bgPrevAt[i] > 0 && nowMs-s.bgPrevAt[i] < 5000 && dist(s.bgPrev[i], c) <= bgTolerance {
				s.bgVal[i], s.bgKnown[i] = c, true
				s.bgAnyKnown.Store(true)
			}
			s.bgPrev[i], s.bgPrevAt[i] = c, nowMs
			continue
		}
		if dist(c, s.bgVal[i]) <= bgTolerance {
			s.bgChanged[i] = 0
		} else if s.bgChanged[i] == 0 {
			s.bgChanged[i] = now.Unix()
		} else if now.Unix()-s.bgChanged[i] > 600 {
			s.bgVal[i] = c
			s.bgChanged[i] = 0
		}
	}
}

// AnyBackgroundKnown reports whether the desktop image is remembered at all.
// Lock-free: evidence is read while the space is locked elsewhere.
func (s *Space) AnyBackgroundKnown() bool { return s.bgAnyKnown.Load() }

func (s *Space) anyBackgroundKnown() bool {
	for _, k := range s.bgKnown {
		if k {
			return true
		}
	}
	return false
}

// backgroundAt is the remembered desktop image at a screen position.
func (s *Space) backgroundAt(x, y int) (rgb, bool) {
	// No lock on purpose: evidence is gated while the space is locked elsewhere.
	if len(s.bgVal) == 0 || s.bgW == 0 {
		return rgb{}, false
	}
	i := (y/bgStride)*s.bgW + x/bgStride
	if i < 0 || i >= len(s.bgVal) || !s.bgKnown[i] {
		return rgb{}, false
	}
	return s.bgVal[i], true
}

// DesktopColor is the remembered color of an empty desktop.
func (s *Space) DesktopColor() (rgb, bool) {
	s.mu.RLock()
	v, ok := s.envStats["desktop.color"]
	s.mu.RUnlock()
	if !ok {
		return rgb{}, false
	}
	n := int(v)
	return rgb{uint8(n >> 16), uint8(n >> 8), uint8(n)}, true
}

// SetSeenOnScreen keeps what the engine's last full look saw on screen: the
// engine view labels every frame from it, not only from the frames that
// follow a full observation (most frames are light polls without one).
func (s *Space) SetSeenOnScreen(list []*Instance) {
	s.mu.Lock()
	s.seenOnScreen = list
	s.mu.Unlock()
}

// SeenOnScreen is what the last full look saw.
func (s *Space) SeenOnScreen() []*Instance {
	s.mu.RLock()
	defer s.mu.RUnlock()
	return s.seenOnScreen
}
