package conceptspace

import (
	"time"
)

// Engine identity.
const (
	EngineName        = "Concept space"
	EngineFullName    = "Probabilistic concept space"
	EngineVersion     = "1"
	EngineDescription = "Recognizes concepts through a probabilistic requirement chain of local probers (geometric primitives, entropy, pixels, the window manager), acts on them and learns from every outcome."
)

// EngineInfo identifies the engine in snapshots.
type EngineInfo struct {
	Name     string `json:"name"`
	FullName string `json:"fullName"`
	Version  string `json:"version"`
}

// Engine phases.
const (
	PhaseResolve  = "resolve"
	PhaseObserve  = "observe"
	PhaseRecognze = "recognize"
	PhaseAct      = "act"
	PhaseVerify   = "verify"
	PhaseLearn    = "learn"
	PhaseDone     = "done"
	PhaseIdle     = "idle"
)

// Resolution is the result of mapping a request to a target concept and an
// action: the object of the request and what should happen to it.
type Resolution struct {
	ConceptID   string         `json:"conceptId"`
	ConceptName string         `json:"conceptName"`
	ActionID    string         `json:"actionId"`
	ActionName  string         `json:"actionName"`
	By          string         `json:"by"` // "local" or "llm"
	Confidence  float64        `json:"confidence"`
	Tokens      []string       `json:"tokens,omitempty"`
	Reason      string         `json:"reason,omitempty"`
	Params      map[string]any `json:"params,omitempty"`    // key, mods, text named by the request
	ActOn       string         `json:"actOn,omitempty"`     // concept acted on when it differs from the named one
	Question    *Question      `json:"question,omitempty"`  // the request asks for information, not a change
	Semantics   *SemanticFrame `json:"semantics,omitempty"` // the semantic reading of the request
}

// Attempt is one try of acting on a recognized instance and verifying the
// expected outcome. Failed attempts are kept with the reason they failed so
// successful and failed branches can both be reused later.
type Attempt struct {
	Index      int          `json:"index"`
	InstanceID string       `json:"instanceId"`
	Rect       Rect         `json:"rect"`
	Posterior  float64      `json:"posterior"`
	ActionID   string       `json:"actionId"`
	At         time.Time    `json:"at"`
	Outcome    string       `json:"outcome"`            // met | missed | error
	NoEffect   bool         `json:"noEffect,omitempty"` // a pointer action after which the screen was exactly as before
	Note       string       `json:"note,omitempty"`
	Chain      []*ChainItem `json:"chain,omitempty"`
	PlanEdge   string       `json:"planEdge,omitempty"` // the way (means edge) this attempt used; what a verdict teaches
	LatencyMs  int64        `json:"latencyMs"`          // action to verification
	// What undo needs to know about an action: what it was for, what it
	// typed, and which windows were there before and after.
	Goal          string   `json:"goal,omitempty"`
	Text          string   `json:"text,omitempty"`
	ConceptID     string   `json:"conceptId,omitempty"`
	WindowID      uint32   `json:"windowId,omitempty"`      // the window acted on (window manager id)
	WindowsBefore []uint32 `json:"windowsBefore,omitempty"` // application windows before the action
	WindowsAfter  []uint32 `json:"windowsAfter,omitempty"`  // application windows after it
}

// ExpectationState tracks one expected consequence of an action over time.
type ExpectationState struct {
	ConceptID   string `json:"conceptId"`
	ConceptName string `json:"conceptName"`
	Relation    string `json:"relation,omitempty"`
	Group       string `json:"group,omitempty"`      // expectations of one group are alternatives: any one met is enough
	Target      string `json:"target,omitempty"`     // for "window-of": the program whose window is expected
	Gone        bool   `json:"gone,omitempty"`       // the concept must have disappeared
	Hidden      bool   `json:"hidden,omitempty"`     // a minimized window: still listed by the window manager, but not shown
	WindowID    uint32 `json:"windowId,omitempty"`   // the window manager's id of the window the concept is (gone is judged by id then, never by place)
	MatchSize   bool   `json:"matchSize,omitempty"`  // at-rect also matches the window's width and height
	InsideWork  bool   `json:"insideWork,omitempty"` // at-rect: the window must stay whole inside the screen work area (panels excluded)
	Want        string `json:"want,omitempty"`       // the text the thing should show after the action (the digit a calculator's display shows after its key)
	WantColor   string `json:"wantColor,omitempty"`  // the #rrggbb color the thing should now show (a named color given to the background)
	MayHold     bool   `json:"mayHold,omitempty"`    // the thing may also show what it showed (an operation key holds the number)
	// Optional: the thing is expected (a dialog the way opens — F2 rename,
	// the new-folder name field, the delete confirmation) but it is not
	// awaited on its own: the dialog is not an interruption (interrupt.go)
	// and the way goes on to fill it in and confirm.
	Optional  bool      `json:"optional,omitempty"`
	MinMs     int64     `json:"minMs"`
	MaxMs     int64     `json:"maxMs"`
	Status    string    `json:"status"` // pending | waiting | met | missed
	ActualMs  int64     `json:"actualMs"`
	Posterior float64   `json:"posterior"`
	Rect      Rect      `json:"rect"`
	Test      *TestView `json:"test,omitempty"` // sequential confirmation state
	Polls     int       `json:"polls"`
	// Settling: the thing showed what was asked for (a site's address in the
	// browser's address bar, its page loaded) but had not stopped changing at
	// the last look; a frame that did not change since is what settles it, so
	// the look is not skipped on an unchanged frame (not serialized).
	Settling bool `json:"-"`
}

// TimelineEvent is a dated step of an episode; expectation events carry the
// time window they were expected in and the time they actually took.
type TimelineEvent struct {
	Seq         int       `json:"seq"`
	At          time.Time `json:"at"`
	OffsetMs    int64     `json:"offsetMs"`
	Type        string    `json:"type"`
	Concept     string    `json:"concept,omitempty"`
	Prober      string    `json:"prober,omitempty"`
	Note        string    `json:"note,omitempty"`
	ExpectMinMs int64     `json:"expectMinMs,omitempty"`
	ExpectMaxMs int64     `json:"expectMaxMs,omitempty"`
	ActualMs    int64     `json:"actualMs,omitempty"`
}

// EpisodeEffect is a change a step made to the file system: undo reads it to
// reverse the step (a created folder or file is removed, a renamed entry is
// renamed back; a deleted file's content is not kept, so it cannot be
// restored).
type EpisodeEffect struct {
	Op   string `json:"op"`             // create | rename | delete
	Path string `json:"path"`           // the file or folder (the old path for rename, the deleted path)
	To   string `json:"to,omitempty"`   // the new path of a rename
	Kind string `json:"kind,omitempty"` // file | folder (create)
}

// Episode is one engine run: the request, how it was conceptualized, what
// was recognized, which actions were tried and what came of them.
type Episode struct {
	ID           string              `json:"id"`
	TaskID       string              `json:"taskId"`
	Request      string              `json:"request"`
	Phase        string              `json:"phase"`
	Outcome      string              `json:"outcome"`
	Summary      string              `json:"summary"`
	StartedAt    time.Time           `json:"startedAt"`
	UpdatedAt    time.Time           `json:"updatedAt"`
	Target       *Resolution         `json:"target,omitempty"`
	Effects      []EpisodeEffect     `json:"effects,omitempty"` // file-system changes the episode made (undo reads them)
	Attempts     []Attempt           `json:"attempts"`
	Plans        []Plan              `json:"plans,omitempty"`
	Expectations []*ExpectationState `json:"expectations"`
	OnScreen     []*Instance         `json:"onScreen"`
	Instances    []*Instance         `json:"instances"`
	Chain        []*ChainItem        `json:"chain"`
	Frame        *FrameInfo          `json:"frame,omitempty"`
	Timeline     []TimelineEvent     `json:"timeline"`
	LLMRequests  int                 `json:"llmRequests"`
	Semantics    *SemanticFrame      `json:"semantics,omitempty"` // how the request was read
}

// ScoreView is a compact prober score.
type ScoreView struct {
	TP        int     `json:"tp"`
	FP        int     `json:"fp"`
	FN        int     `json:"fn"`
	Precision float64 `json:"precision"`
	Recall    float64 `json:"recall"`
	F1        float64 `json:"f1"`
	Samples   int     `json:"samples"`
}

func scoreView(s *ProberScore) *ScoreView {
	if s == nil || (s.TP+s.FP+s.FN) == 0 {
		return nil
	}
	return &ScoreView{TP: s.TP, FP: s.FP, FN: s.FN, Precision: round(s.Precision(), 3), Recall: round(s.Recall(), 3), F1: round(s.F1(), 3), Samples: s.Samples}
}

// ProberView describes a prober for the UI.
type ProberView struct {
	ID           string     `json:"id"`
	Kind         string     `json:"kind"`
	Description  string     `json:"description"`
	Concepts     []string   `json:"concepts"`
	Runs         int        `json:"runs"`
	AvgLatencyMs float64    `json:"avgLatencyMs"`
	Hits         int        `json:"hits"`
	Runtime      *ScoreView `json:"runtime,omitempty"`
	Benchmark    *ScoreView `json:"benchmark,omitempty"`
}

// BeliefView is a fluid probability: a learned edge or an observed frequency.
type BeliefView struct {
	Kind      string  `json:"kind"` // edge | stat
	Key       string  `json:"key"`
	From      string  `json:"from,omitempty"`
	To        string  `json:"to,omitempty"`
	FromName  string  `json:"fromName,omitempty"`
	ToName    string  `json:"toName,omitempty"`
	Relation  string  `json:"relation,omitempty"`
	P         float64 `json:"p"`
	PBase     float64 `json:"pBase"`
	Successes float64 `json:"successes,omitempty"`
	Failures  float64 `json:"failures,omitempty"`
}

// Snapshot is the complete live state of the engine for the UI.
type Snapshot struct {
	Engine     EngineInfo          `json:"engine"`
	Env        string              `json:"env"`
	Phase      string              `json:"phase"`
	UpdatedAt  time.Time           `json:"updatedAt"`
	Concepts   int                 `json:"concepts"`
	Edges      int                 `json:"edges"`
	Task       *Episode            `json:"task"`
	Frame      *FrameInfo          `json:"frame"`
	OnScreen   []*Instance         `json:"onScreen"`
	Probers    []ProberView        `json:"probers"`
	Beliefs    []BeliefView        `json:"beliefs"`
	Entropy    *EntropyReport      `json:"entropy,omitempty"`      // latest whole-screen entropy map (change)
	Areas      []HighEntropyRegion `json:"entropyAreas,omitempty"` // high-entropy areas isolated in bounding boxes, with the concepts they point to
	Foci       []Focus             `json:"foci,omitempty"`         // region watchers and their frequencies
	Prototypes int                 `json:"prototypes"`             // learned pixel patterns
	Memory     *MemoryView         `json:"memory,omitempty"`       // working concept memory & world timeline
	Step       *StepView           `json:"step,omitempty"`         // investigation: where the engine is paused
	Thresholds struct {
		Identify float64 `json:"identify"`
		Hard     float64 `json:"hard"`
	} `json:"thresholds"`
}
