package conceptspace

import (
	"fmt"
	"image"
	"image/color"
	"path/filepath"
	"sync"
	"testing"
	"time"
)

// fakeClock is a monotonic test clock for revision timestamps.
type fakeClock struct {
	mu sync.Mutex
	t  time.Time
}

func newFakeClock(t time.Time) *fakeClock { return &fakeClock{t: t} }

func (c *fakeClock) Now() time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.t
}

func (c *fakeClock) Advance(d time.Duration) time.Time {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.t = c.t.Add(d)
	return c.t
}

func TestRevisionLogCore(t *testing.T) {
	log := NewRevisionLog()
	clk := newFakeClock(time.Date(2026, 1, 2, 10, 0, 0, 0, time.UTC))
	log.SetClock(clk.Now)

	r1 := log.Record(Revision{Scope: RevScopeFact, Entity: "k", Kind: RevCreated, Changes: []Change{{Field: "value", New: "a"}}})
	if r1 == nil || r1.Version != 1 || r1.Seq != 1 {
		t.Fatalf("first revision = %+v", r1)
	}
	// Same change recorded twice is dropped.
	if dup := log.Record(Revision{Scope: RevScopeFact, Entity: "k", Kind: RevCreated, Changes: []Change{{Field: "value", New: "a"}}}); dup != nil {
		t.Fatalf("duplicate revision must be dropped, got %+v", dup)
	}
	// Empty revision is dropped.
	if none := log.Record(Revision{Scope: RevScopeFact, Entity: "k", Kind: RevCreated}); none != nil {
		t.Fatalf("empty revision must be dropped, got %+v", none)
	}
	clk.Advance(time.Minute)
	r2 := log.Record(Revision{Scope: RevScopeFact, Entity: "k", Kind: RevValue, Cause: "observed", Source: "screen",
		Changes: []Change{{Field: "value", Old: "a", New: "b"}}})
	if r2 == nil || r2.Version != 2 || r2.Seq != 2 {
		t.Fatalf("second revision = %+v", r2)
	}
	tAfterB := clk.Now()
	clk.Advance(time.Minute)
	r3 := log.Record(Revision{Scope: RevScopeFact, Entity: "k", Kind: RevValue, Cause: "observed", Source: "screen",
		Reason:  "learned from a unique source xyz",
		Changes: []Change{{Field: "value", Old: "b", New: "c"}}})
	if r3 == nil || r3.Version != 3 {
		t.Fatalf("third revision = %+v", r3)
	}

	latest, ok := log.Latest(RevScopeFact, "k")
	if !ok || latest.Version != 3 || latest.Seq != 3 {
		t.Fatalf("latest = %+v, %v", latest, ok)
	}
	if got := log.Count(RevScopeFact, "k"); got != 3 {
		t.Fatalf("count = %d, want 3", got)
	}
	if v, ok := log.AtVersion(RevScopeFact, "k", 2); !ok || v.Version != 2 {
		t.Fatalf("AtVersion(2) = %+v, %v", v, ok)
	}
	if _, ok := log.AtVersion(RevScopeFact, "k", 99); ok {
		t.Fatal("AtVersion(99) should not exist")
	}
	if at, ok := log.At(RevScopeFact, "k", tAfterB); !ok || at.Version != 2 {
		t.Fatalf("At(tAfterB) = %+v, %v, want v2", at, ok)
	}
	if st, ok := log.StateAtVersion(RevScopeFact, "k", 2); !ok || st["value"] != "b" {
		t.Fatalf("state at v2 = %v, %v", st, ok)
	}
	if st, ok := log.StateAt(RevScopeFact, "k", tAfterB); !ok || st["value"] != "b" {
		t.Fatalf("state at time = %v, %v", st, ok)
	}
	diff := log.DiffVersions(RevScopeFact, "k", 1, 3)
	if len(diff) != 1 || diff[0].Field != "value" || diff[0].Old != "a" || diff[0].New != "c" {
		t.Fatalf("diff 1→3 = %+v", diff)
	}

	// Search: desc/limit, cause, contains, min-anomaly.
	got := log.Search(RevisionQuery{Scope: RevScopeFact, Entity: "k", Desc: true, Limit: 2})
	if len(got) != 2 || got[0].Version != 3 || got[1].Version != 2 {
		t.Fatalf("search desc = %+v", got)
	}
	if got := log.Search(RevisionQuery{Contains: "xyz", Desc: false}); len(got) != 1 || got[0].Version != 3 {
		t.Fatalf("search contains xyz = %+v", got)
	}

	// Baseline snapshot + change replay: state keeps untouched fields.
	if b := log.EnsureSnapshot(RevScopeConcept, "widget", map[string]any{"name": "Widget", "attributes.size": 1}, ""); b == nil || b.Kind != RevBaseline {
		t.Fatalf("baseline = %+v", b)
	}
	if again := log.EnsureSnapshot(RevScopeConcept, "widget", map[string]any{"name": "Widget"}, ""); again != nil {
		t.Fatalf("EnsureSnapshot must be idempotent, got %+v", again)
	}
	log.Record(Revision{Scope: RevScopeConcept, Entity: "widget", Kind: RevAttribute,
		Changes: []Change{{Field: "attributes.size", Old: 1, New: 2}}})
	st, ok := log.StateAtVersion(RevScopeConcept, "widget", 2)
	if !ok || st["name"] != "Widget" || !valuesEqual(st["attributes.size"], 2) {
		t.Fatalf("replayed concept state = %v, %v", st, ok)
	}

	// Coalescing merges rapid same-kind updates into one revision.
	c1 := log.RecordCoalesced(Revision{Scope: RevScopeEntity, Entity: "e1", Kind: RevState, Changes: []Change{{Field: "rect", New: 1}}}, time.Second)
	clk.Advance(100 * time.Millisecond)
	c2 := log.RecordCoalesced(Revision{Scope: RevScopeEntity, Entity: "e1", Kind: RevState, Changes: []Change{{Field: "rect", New: 2}}}, time.Second)
	if c1 == nil || c2 == nil || c1.Version != c2.Version {
		t.Fatalf("coalesced = %+v / %+v", c1, c2)
	}
	if n := log.Count(RevScopeEntity, "e1"); n != 1 {
		t.Fatalf("coalesced count = %d, want 1", n)
	}
	if st, _ := log.StateAtVersion(RevScopeEntity, "e1", 1); st["rect"] != 2 {
		t.Fatalf("coalesced state = %v, want rect 2", st)
	}
	clk.Advance(2 * time.Second)
	c3 := log.RecordCoalesced(Revision{Scope: RevScopeEntity, Entity: "e1", Kind: RevState, Changes: []Change{{Field: "rect", New: 3}}}, time.Second)
	if c3 == nil || c3.Version != 2 {
		t.Fatalf("outside window should be a new version: %+v", c3)
	}
	// After a flush the latest revision is immutable: no coalescing into it.
	drained := log.DrainDirty()
	if len(drained) == 0 {
		t.Fatal("dirty revisions were not drained")
	}
	clk.Advance(10 * time.Millisecond)
	c4 := log.RecordCoalesced(Revision{Scope: RevScopeEntity, Entity: "e1", Kind: RevState, Changes: []Change{{Field: "rect", New: 4}}}, time.Second)
	if c4 == nil || c4.Version != 3 {
		t.Fatalf("persisted revision must not be coalesced into: %+v", c4)
	}
	if st := log.Stats(); st.Entities == 0 || st.Revisions == 0 {
		t.Fatalf("stats = %+v", st)
	}
}

func TestRevisionLogBoundedMemory(t *testing.T) {
	log := NewRevisionLog()
	log.SetLimits(8, 16)
	log.EnsureSnapshot(RevScopeFact, "x", map[string]any{"value": 0}, "")
	for i := 1; i <= 200; i++ {
		log.Record(Revision{Scope: RevScopeFact, Entity: "x", Kind: RevValue,
			Changes: []Change{{Field: "value", Old: i - 1, New: i}}})
	}
	if got := log.Count(RevScopeFact, "x"); got != 201 {
		t.Fatalf("total versions = %d, want 201", got)
	}
	list := log.List(RevScopeFact, "x")
	if len(list) > 8 {
		t.Fatalf("in-memory history = %d, want <= 8", len(list))
	}
	if list[0].Kind != RevBaseline || list[0].Version != 1 {
		t.Fatalf("baseline must be kept at the front, got %+v", list[0])
	}
	if last := list[len(list)-1]; last.Version != 201 {
		t.Fatalf("latest = %+v, want v201", last)
	}
	// The baseline snapshot is always replayable; a version beyond the trimmed
	// window reports false so the caller loads the full history from the store.
	if st, ok := log.StateAtVersion(RevScopeFact, "x", 1); !ok || !valuesEqual(st["value"], 0) {
		t.Fatalf("baseline state = %v, %v", st, ok)
	}
	if _, ok := log.StateAtVersion(RevScopeFact, "x", 201); ok {
		t.Fatal("state beyond a trimmed window must be reported as unavailable")
	}
	if !log.Trimmed(RevScopeFact, "x") {
		t.Fatal("history should report trimmed")
	}
}

func TestConceptVersioningFirefox(t *testing.T) {
	s := newTestSpace(t)
	clk := newFakeClock(time.Date(2026, 3, 1, 9, 0, 0, 0, time.UTC))
	s.Revisions().SetClock(clk.Now)
	if _, ok := s.Graph().Get("app.firefox"); !ok {
		t.Fatal("app.firefox missing from seed graph")
	}

	rev1, err := s.SetConceptAttribute("app.firefox", "latestVersion", "1.4", RevisionMeta{
		Cause: "learned", Source: "website", Reason: "firefox.com says the current release is 1.4", Confidence: 0.9,
	})
	if err != nil || rev1 == nil {
		t.Fatalf("set 1.4: %+v, %v", rev1, err)
	}
	if c, _ := s.Graph().Get("app.firefox"); c.Attributes["latestVersion"] != "1.4" {
		t.Fatalf("graph attribute not updated: %v", c.Attributes)
	}
	t14 := clk.Now()
	before15 := clk.Now()
	clk.Advance(time.Hour)

	// Repeating the same value records nothing.
	if same, err := s.SetConceptAttribute("app.firefox", "latestVersion", "1.4", RevisionMeta{Cause: "learned", Source: "website"}); err != nil || same != nil {
		t.Fatalf("same value must not create a revision: %+v, %v", same, err)
	}

	rev2, err := s.SetConceptAttribute("app.firefox", "latestVersion", "1.5", RevisionMeta{
		Cause: "learned", Source: "website", Reason: "firefox.com now lists 1.5", Confidence: 0.95,
	})
	if err != nil || rev2 == nil {
		t.Fatalf("set 1.5: %+v, %v", rev2, err)
	}

	hist := s.ConceptHistory("app.firefox")
	if len(hist) != 3 {
		t.Fatalf("history length = %d, want baseline + 1.4 + 1.5: %+v", len(hist), hist)
	}
	if hist[0].Kind != RevBaseline || hist[0].Version != 1 {
		t.Fatalf("first revision should be the baseline snapshot: %+v", hist[0])
	}
	if hist[1].Kind != RevAttribute || hist[1].Changes[0].Field != "attributes.latestVersion" ||
		hist[1].Changes[0].New != "1.4" || hist[1].Cause != "learned" || hist[1].Source != "website" {
		t.Fatalf("1.4 revision = %+v", hist[1])
	}
	if hist[2].Version != 3 || hist[2].Changes[0].Old != "1.4" || hist[2].Changes[0].New != "1.5" {
		t.Fatalf("1.5 revision = %+v", hist[2])
	}
	if !hist[2].At.Equal(clk.Now()) {
		t.Fatalf("revision time = %v, want %v", hist[2].At, clk.Now())
	}

	// State at past times: 1.4 before the update, 1.5 after.
	if v, ok := s.ConceptAttributeAt("app.firefox", "latestVersion", before15); !ok || v != "1.4" {
		t.Fatalf("attribute before 1.5 = %v, %v; want 1.4", v, ok)
	}
	if v, ok := s.ConceptAttributeAt("app.firefox", "latestVersion", clk.Now()); !ok || v != "1.5" {
		t.Fatalf("attribute after 1.5 = %v, %v; want 1.5", v, ok)
	}
	if v, ok := s.ConceptAttributeAt("app.firefox", "latestVersion", t14); !ok || v != "1.4" {
		t.Fatalf("attribute at 1.4 time = %v, %v; want 1.4", v, ok)
	}
	// Latest revision at a past time.
	if at, ok := s.RevisionAt(RevScopeConcept, "app.firefox", before15); !ok || at.Version != 2 {
		t.Fatalf("revision at before15 = %+v, %v", at, ok)
	}
	// Diff between the two versions.
	diff := s.DiffRevisions(RevScopeConcept, "app.firefox", 2, 3)
	if len(diff) != 1 || diff[0].Field != "attributes.latestVersion" || diff[0].Old != "1.4" || diff[0].New != "1.5" {
		t.Fatalf("diff 2→3 = %+v", diff)
	}
	// Search by cause/source picks the updates, not the baseline.
	learned := s.SearchRevisions(RevisionQuery{Scope: RevScopeConcept, Entity: "app.firefox", Cause: "learned"})
	if len(learned) != 2 {
		t.Fatalf("learned revisions = %+v", learned)
	}
	// Snapshot-based state at version 2 includes the seed structure.
	if st := s.ConceptStateAtVersion("app.firefox", 2); st == nil || st["attributes.latestVersion"] != "1.4" || st["name"] == "" {
		t.Fatalf("state at v2 = %v", st)
	}
}

func TestConceptStructureAnomalyCalculator(t *testing.T) {
	s := newTestSpace(t)
	var digit5 *Edge
	for _, e := range s.Graph().Out("desktop.number-pad", RelHasPart) {
		if e.To == "desktop.button-digit-5" {
			digit5 = e
		}
	}
	if digit5 == nil || digit5.P < 0.85 {
		t.Fatalf("expected desktop.number-pad —has-part→ desktop.button-digit-5 with high p, got %+v", digit5)
	}
	expectedRel := map[string]bool{RelHasPart: true, RelRequires: true, RelIsA: true}
	var observed, allExpected []string
	for _, e := range s.Graph().Out("desktop.number-pad", "") {
		if !expectedRel[e.Relation] || e.P < 0.5 {
			continue
		}
		allExpected = append(allExpected, e.To)
		if e.To != "desktop.button-digit-5" {
			observed = append(observed, e.To)
		}
	}
	rev, err := s.LearnConceptStructure("desktop.number-pad", observed, RevisionMeta{
		Cause: "observed", Source: "screen", Confidence: 0.9,
		Reason: "calculator version 1.5 on screen has no 5 button",
		Data:   map[string]any{"version": "1.5"},
	})
	if err != nil || rev == nil {
		t.Fatalf("LearnConceptStructure: %+v, %v", rev, err)
	}
	if rev.Kind != RevAnomaly {
		t.Fatalf("kind = %q, want anomaly", rev.Kind)
	}
	if rev.Anomaly < 0.85 {
		t.Fatalf("anomaly = %.3f, want >= 0.85 (the expected probability of the 5 button)", rev.Anomaly)
	}
	if digit5.P >= 0.5 {
		t.Fatalf("missing part probability not lowered: %v", digit5.P)
	}
	missing, _ := rev.Data["missing"].([]string)
	if len(missing) != 1 || missing[0] != "desktop.button-digit-5" {
		t.Fatalf("missing = %v", rev.Data["missing"])
	}
	if rev.Data["version"] != "1.5" {
		t.Fatalf("version metadata lost: %v", rev.Data)
	}
	exp, _ := rev.Data["expectedProbabilities"].(map[string]float64)
	if exp["desktop.button-digit-5"] < 0.85 {
		t.Fatalf("expected probability metadata = %v", rev.Data["expectedProbabilities"])
	}
	// One change: the edge's probability was revised.
	if len(rev.Changes) != 1 || rev.Changes[0].Field != "edges."+digit5.ID {
		t.Fatalf("changes = %+v", rev.Changes)
	}
	// The concept's state before the anomaly still shows the old expectation.
	base := s.ConceptStateAtVersion("desktop.number-pad", 1)
	em, ok := base["edges."+digit5.ID].(map[string]any)
	if !ok || !valuesEqual(em["p"], 0.9) {
		t.Fatalf("baseline edge state = %v, %v", base["edges."+digit5.ID], ok)
	}
	// The anomaly is discoverable through the anomaly query.
	an := s.Anomalies(time.Time{}, 0.5, 10)
	found := false
	for _, r := range an {
		if r.Seq == rev.Seq {
			found = true
		}
	}
	if !found {
		t.Fatalf("anomaly revision not returned by Anomalies: %+v", an)
	}
	// The same observation again: the part is no longer expected at >=0.5,
	// so nothing new is recorded.
	if again, err := s.LearnConceptStructure("desktop.number-pad", observed, RevisionMeta{Cause: "observed", Source: "screen"}); err != nil || again != nil {
		t.Fatalf("repeat anomaly should not duplicate: %+v, %v", again, err)
	}
	// Seeing all the parts (after restoring the expectation) records no change.
	if _, err := s.SetEdgeProbability(digit5.ID, 0.9, RevisionMeta{Cause: "learned", Source: "screen"}); err != nil {
		t.Fatal(err)
	}
	if okRev, err := s.LearnConceptStructure("desktop.number-pad", allExpected, RevisionMeta{Cause: "observed", Source: "screen"}); err != nil || okRev != nil {
		t.Fatalf("matching structure must record nothing: %+v, %v", okRev, err)
	}
}

func TestConceptEdgeVersioningAndRevert(t *testing.T) {
	s := newTestSpace(t)
	clk := newFakeClock(time.Date(2026, 4, 1, 8, 0, 0, 0, time.UTC))
	s.Revisions().SetClock(clk.Now)

	e := mustEdge(t, s, "act.open", RelMeans, CAbstractActClick)
	oldP := e.P
	rev, err := s.SetEdgeProbability(e.ID, 0.95, RevisionMeta{Cause: "learned", Source: "action", Reason: "worked 20 times"})
	if err != nil || rev == nil {
		t.Fatalf("SetEdgeProbability: %+v, %v", rev, err)
	}
	if e.P != 0.95 {
		t.Fatalf("edge p = %v, want 0.95", e.P)
	}
	hist := s.ConceptHistory(e.From)
	if len(hist) != 2 || hist[0].Kind != RevBaseline || hist[1].Kind != RevProbability {
		t.Fatalf("history = %+v", hist)
	}
	ch := hist[1].Changes[0]
	if ch.Field != "edges."+e.ID {
		t.Fatalf("change field = %q", ch.Field)
	}
	oldState, _ := ch.Old.(map[string]any)
	newState, _ := ch.New.(map[string]any)
	if !valuesEqual(oldState["p"], oldP) || !valuesEqual(newState["p"], 0.95) {
		t.Fatalf("edge change = %v → %v", oldState["p"], newState["p"])
	}

	// Add a new structural edge and remove it again.
	added, addRev, err := s.AddEdge("desktop.number-pad", "desktop.button-digit-5", RelRequires, 0.7,
		map[string]any{"note": "test relation"}, RevisionMeta{Cause: "learned", Source: "test"})
	if err != nil || added == nil {
		t.Fatalf("AddEdge: %+v, %v", added, err)
	}
	// The edge existed already as has-part (different relation), so this is new.
	if addRev == nil || addRev.Kind != RevStructural {
		t.Fatalf("add revision = %+v", addRev)
	}
	if _, _, err := s.AddEdge("desktop.number-pad", "desktop.button-digit-5", RelRequires, 0.7,
		map[string]any{"note": "test relation"}, RevisionMeta{Cause: "learned"}); err != nil {
		t.Fatal(err)
	}
	// Duplicate add is a no-op (no revision).
	n, rmRev, err := s.RemoveEdge("desktop.number-pad", "desktop.button-digit-5", RelRequires, RevisionMeta{Cause: "learned", Source: "test", Reason: "gone in new version"})
	if err != nil || n != 1 || rmRev == nil || rmRev.Kind != RevStructural {
		t.Fatalf("RemoveEdge: n=%d rev=%+v err=%v", n, rmRev, err)
	}
	if _, ok := s.Graph().EdgeByID(added.ID); ok {
		t.Fatal("edge still in graph after removal")
	}

	// Revert the probability change back to the baseline version (v1).
	clk.Advance(time.Minute)
	rv, err := s.RevertConcept(e.From, 1, RevisionMeta{Cause: "user", Source: "user", Reason: "that p was wrong"})
	if err != nil || rv == nil || rv.Kind != RevReverted {
		t.Fatalf("RevertConcept: %+v, %v", rv, err)
	}
	if e2, _ := s.Graph().EdgeByID(e.ID); e2 == nil || !valuesEqual(e2.P, oldP) {
		t.Fatalf("edge p after revert = %+v, want %v", e2, oldP)
	}
	// Reverting itself is a revision; the previous versions remain.
	hist = s.ConceptHistory(e.From)
	last := hist[len(hist)-1]
	if last.Kind != RevReverted || last.Data["revertedToVersion"] != int64(1) {
		t.Fatalf("revert revision = %+v", last)
	}
}

func TestWorkingMemoryFactVersioning(t *testing.T) {
	s := newTestSpace(t)
	clk := newFakeClock(time.Date(2026, 5, 1, 12, 0, 0, 0, time.UTC))
	s.Revisions().SetClock(clk.Now)

	s.Memory().SetFactMeta("ui.theme", "theme", "light", 0.9, "observation", 0, RevisionMeta{
		Cause: "observed", Source: "screen", Reason: "settings window shows light theme",
	})
	h := s.FactHistory("ui.theme")
	if len(h) != 1 || h[0].Kind != RevCreated || h[0].Changes[0].New != "light" || h[0].Cause != "observed" {
		t.Fatalf("fact history after create = %+v", h)
	}
	tLight := clk.Now()
	clk.Advance(time.Hour)
	s.Memory().SetFactMeta("ui.theme", "theme", "dark", 0.9, "observation", 0, RevisionMeta{
		Cause: "observed", Source: "screen", Reason: "settings window shows dark theme",
	})
	h = s.FactHistory("ui.theme")
	if len(h) != 2 || h[1].Kind != RevValue || h[1].Changes[0].Old != "light" || h[1].Changes[0].New != "dark" {
		t.Fatalf("fact history after change = %+v", h)
	}
	if !h[1].At.Equal(clk.Now()) {
		t.Fatalf("fact revision timestamp = %v, want %v", h[1].At, clk.Now())
	}
	// Same value again: no revision, no timeline event.
	evBefore := len(s.Memory().Snapshot().Timeline)
	s.Memory().SetFact("ui.theme", "theme", "dark", 0.9, "observation", 0)
	if len(s.FactHistory("ui.theme")) != 2 {
		t.Fatal("same fact value must not create a revision")
	}
	if got := len(s.Memory().Snapshot().Timeline); got != evBefore {
		t.Fatalf("same fact value added timeline events: %d → %d", evBefore, got)
	}
	// Value at past times.
	if v, ok := s.FactValueAt("ui.theme", tLight); !ok || v != "light" {
		t.Fatalf("value at tLight = %v, %v", v, ok)
	}
	if v, ok := s.FactValueAt("ui.theme", clk.Now()); !ok || v != "dark" {
		t.Fatalf("value at now = %v, %v", v, ok)
	}
	if v, ok := s.FactValueAt("ui.theme", time.Time{}); !ok || v != "dark" {
		t.Fatalf("latest value = %v, %v", v, ok)
	}
}

func TestObserveEnvBackgroundRevision(t *testing.T) {
	s := newTestSpace(t)
	mk := func(c color.RGBA) image.Image {
		img := image.NewRGBA(image.Rect(0, 0, 400, 300))
		fill(img, Rect{0, 0, 400, 300}, c)
		return img
	}
	first := color.RGBA{20, 40, 60, 255}
	second := color.RGBA{220, 30, 30, 255}
	obs1 := s.NewObservation(mk(first), "", image.Point{}, false, 0)
	s.ObserveEnv(obs1)
	h := s.FactHistory("background.color")
	if len(h) != 1 {
		t.Fatalf("background history after first look = %+v", h)
	}
	want1 := rgbHex(quantizeRGB(rgb{first.R, first.G, first.B}))
	if h[0].Changes[0].New != want1 || h[0].Cause != "observed" || h[0].Source != "screen" {
		t.Fatalf("first background revision = %+v, want %s", h[0], want1)
	}
	if f, ok := s.Memory().GetFact("background.color"); !ok || f.Value != want1 || f.ConceptID != "background" {
		t.Fatalf("background fact = %+v, %v", f, ok)
	}
	// Background changes color.
	obs2 := s.NewObservation(mk(second), "", image.Point{}, false, 0)
	s.ObserveEnv(obs2)
	h = s.FactHistory("background.color")
	if len(h) != 2 {
		t.Fatalf("background history after recolor = %d revisions: %+v", len(h), h)
	}
	want2 := rgbHex(quantizeRGB(rgb{second.R, second.G, second.B}))
	ch := h[1].Changes[0]
	if ch.Old != want1 || ch.New != want2 || h[1].Kind != RevValue {
		t.Fatalf("background change = %+v (want %s → %s)", h[1], want1, want2)
	}
	// Same background again: no new revision.
	for i := 0; i < 3; i++ {
		obs3 := s.NewObservation(mk(second), "", image.Point{}, false, 0)
		s.ObserveEnv(obs3)
	}
	if len(s.FactHistory("background.color")) != 2 {
		t.Fatalf("stable background created extra revisions: %+v", s.FactHistory("background.color"))
	}
}

func TestSemanticElementVersioning(t *testing.T) {
	s := newTestSpace(t)
	clk := newFakeClock(time.Date(2026, 6, 1, 9, 0, 0, 0, time.UTC))
	s.Revisions().SetClock(clk.Now)
	m := s.Memory()
	m.RememberElement(SemanticElement{Key: "pref:wallpaper", Kind: ElemPreference, Text: "my wallpaper is blue", Value: "blue", Importance: 0.8, Source: "user"})
	h := s.Revisions().List(RevScopeElement, "pref:wallpaper")
	if len(h) != 1 || h[0].Kind != RevCreated {
		t.Fatalf("element history after create = %+v", h)
	}
	clk.Advance(time.Minute)
	m.RememberElement(SemanticElement{Key: "pref:wallpaper", Kind: ElemPreference, Text: "my wallpaper is green", Value: "green", Importance: 0.8, Source: "user"})
	h = s.Revisions().List(RevScopeElement, "pref:wallpaper")
	if len(h) != 2 {
		t.Fatalf("element history after change = %+v", h)
	}
	var gotValue bool
	for _, c := range h[1].Changes {
		if c.Field == "value" && c.Old == "blue" && c.New == "green" {
			gotValue = true
		}
	}
	if !gotValue {
		t.Fatalf("element change = %+v", h[1].Changes)
	}
	// Repeating the same value and text does not add a revision.
	m.RememberElement(SemanticElement{Key: "pref:wallpaper", Kind: ElemPreference, Text: "my wallpaper is green", Value: "green", Importance: 0.8, Source: "user"})
	if len(s.Revisions().List(RevScopeElement, "pref:wallpaper")) != 2 {
		t.Fatalf("same element value created a revision: %+v", s.Revisions().List(RevScopeElement, "pref:wallpaper"))
	}
}

func TestTrackedEntityVersioning(t *testing.T) {
	s := newTestSpace(t)
	m := s.Memory()
	t0 := time.Date(2026, 7, 1, 14, 0, 0, 0, time.UTC)
	inst := func(r Rect) []*Instance {
		return []*Instance{{ConceptID: CWindow, ConceptName: "window", Rect: r, Posterior: 0.95, Identified: true}}
	}
	m.SyncObservation(t0, inst(Rect{100, 100, 400, 300}), s.Graph())
	entities := m.Snapshot().Entities
	if len(entities) != 1 {
		t.Fatalf("entities = %+v", entities)
	}
	id := entities[0].ID
	h := s.Revisions().List(RevScopeEntity, id)
	if len(h) != 1 || h[0].Kind != RevCreated {
		t.Fatalf("entity history after appear = %+v", h)
	}
	// A move: new revision with the rect change.
	m.SyncObservation(t0.Add(100*time.Millisecond), inst(Rect{150, 120, 450, 320}), s.Graph())
	h = s.Revisions().List(RevScopeEntity, id)
	if len(h) != 2 || h[1].Kind != RevState {
		t.Fatalf("entity history after move = %+v", h)
	}
	if ch := h[1].Changes[0]; ch.Field != "rect" || ch.Old != (Rect{100, 100, 400, 300}) || ch.New != (Rect{150, 120, 450, 320}) {
		t.Fatalf("move change = %+v", ch)
	}
	// Another move 100ms later coalesces into the same revision.
	m.SyncObservation(t0.Add(200*time.Millisecond), inst(Rect{180, 150, 480, 350}), s.Graph())
	h = s.Revisions().List(RevScopeEntity, id)
	if len(h) != 2 {
		t.Fatalf("rapid move should coalesce: %+v", h)
	}
	st, ok := s.Revisions().StateAt(RevScopeEntity, id, t0.Add(250*time.Millisecond))
	if !ok || st["rect"] != (Rect{180, 150, 480, 350}) {
		t.Fatalf("state after coalesced move = %v, %v", st, ok)
	}
	// A move after the coalesce window is a new version.
	m.SyncObservation(t0.Add(2*time.Second), inst(Rect{250, 180, 550, 380}), s.Graph())
	h = s.Revisions().List(RevScopeEntity, id)
	if len(h) != 3 {
		t.Fatalf("entity history after slow move = %+v", h)
	}
	// Disappearing changes the state to gone.
	m.SyncObservation(t0.Add(3*time.Second), nil, s.Graph())
	h = s.Revisions().List(RevScopeEntity, id)
	if len(h) != 4 {
		t.Fatalf("entity history after disappear = %+v", h)
	}
	last := h[len(h)-1]
	if ch := last.Changes[0]; ch.Field != "state" || ch.Old != "present" || ch.New != "gone" {
		t.Fatalf("disappear change = %+v", ch)
	}
}

func TestLearnRecordsProbabilityRevision(t *testing.T) {
	s := newTestSpace(t)
	e := mustEdge(t, s, "act.open", RelMeans, CAbstractActClick)
	oldP := s.EdgeProb(e)
	s.Learn(e, "", true)
	h := s.ConceptHistory(e.From)
	if len(h) != 2 || h[0].Kind != RevBaseline || h[1].Kind != RevProbability {
		t.Fatalf("learn revision history = %+v", h)
	}
	ch := h[1].Changes[0]
	if ch.Field != "edges."+e.ID {
		t.Fatalf("learn change field = %q", ch.Field)
	}
	oldState, _ := ch.Old.(map[string]any)
	newState, _ := ch.New.(map[string]any)
	if !(newState["p"].(float64) > oldState["p"].(float64)) {
		t.Fatalf("success should raise probability: %v → %v", oldState["p"], newState["p"])
	}
	if !valuesEqual(oldState["p"], oldP) {
		t.Fatalf("old probability %v, want %v", oldState["p"], oldP)
	}
	if h[1].Data["success"] != true || h[1].Data["successes"] != float64(1) {
		t.Fatalf("learn revision metadata = %v", h[1].Data)
	}
}

func TestAddConceptLLMStyleAndRestore(t *testing.T) {
	path := filepath.Join(t.TempDir(), "space.db")
	s, err := Open(path, "1920x1080")
	if err != nil {
		t.Fatal(err)
	}
	s.Revisions().SetClock(newFakeClock(time.Date(2026, 8, 1, 10, 0, 0, 0, time.UTC)).Now)
	c, rev := s.AddConcept(&Concept{ID: "app.demo", Name: "Demo", Description: "a demo program", Kind: KindSoftware, Aliases: []string{"demo"}, Taskable: true},
		RevisionMeta{Cause: "llm", Source: "llm", Confidence: 0.6, Reason: "suggested"})
	if c == nil || rev == nil || rev.Kind != RevCreated {
		t.Fatalf("AddConcept = %+v, %+v", c, rev)
	}
	if _, addRev, err := s.AddEdge("app.demo", "program", RelIsA, 0.6, nil, RevisionMeta{Cause: "llm", Source: "llm"}); err != nil || addRev == nil {
		t.Fatalf("AddEdge on new concept: %+v, %v", addRev, err)
	}
	// Change an attribute of a seeded concept too.
	if _, err := s.SetConceptAttribute("app.firefox", "latestVersion", "1.5", RevisionMeta{Cause: "learned", Source: "website"}); err != nil {
		t.Fatal(err)
	}
	s.Memory().SetFactMeta("ui.theme", "theme", "dark", 0.9, "observation", 0, RevisionMeta{Cause: "observed", Source: "screen"})
	if err := s.Flush(); err != nil {
		t.Fatal(err)
	}
	if err := s.Close(); err != nil {
		t.Fatal(err)
	}

	// Reopen: runtime concepts, their edges and learned attributes are back.
	s2, err := Open(path, "1920x1080")
	if err != nil {
		t.Fatal(err)
	}
	defer s2.Close()
	c2, ok := s2.Graph().Get("app.demo")
	if !ok || c2.Name != "Demo" || !c2.Taskable {
		t.Fatalf("runtime concept not restored: %+v, %v", c2, ok)
	}
	if !s2.Graph().IsA("app.demo", "program") {
		t.Fatal("runtime edge not restored")
	}
	if f, _ := s2.Graph().Get("app.firefox"); f.Attributes["latestVersion"] != "1.5" {
		t.Fatalf("learned attribute not restored on reopen: %v", f.Attributes)
	}
	if v, ok := s2.FactValueAt("ui.theme", time.Time{}); !ok || v != "dark" {
		t.Fatalf("fact revision not restored: %v, %v", v, ok)
	}
	if hist := s2.ConceptHistory("app.firefox"); len(hist) != 2 {
		t.Fatalf("concept history not restored: %+v", hist)
	}
	// The edge learned at runtime is visible in the restored concept's history.
	if hist := s2.ConceptHistory("app.demo"); len(hist) < 2 {
		t.Fatalf("runtime concept history = %+v", hist)
	}
}

func TestComplexEvolutionTimeline(t *testing.T) {
	s := newTestSpace(t)
	clk := newFakeClock(time.Date(2026, 9, 1, 8, 0, 0, 0, time.UTC))
	s.Revisions().SetClock(clk.Now)

	// Firefox release knowledge changes over time: 1.4 → 1.5 → 1.6 (wrong) → revert → 1.7.
	steps := []struct {
		value  string
		source string
		reason string
	}{
		{"1.4", "website", "firefox.com lists 1.4"},
		{"1.5", "website", "firefox.com lists 1.5"},
		{"1.6", "rumor", "a blog claims 1.6"},
	}
	for _, st := range steps {
		if st.value != "1.4" {
			clk.Advance(24 * time.Hour)
		}
		if _, err := s.SetConceptAttribute("app.firefox", "latestVersion", st.value, RevisionMeta{
			Cause: "learned", Source: st.source, Reason: st.reason, Confidence: 0.9,
		}); err != nil {
			t.Fatal(err)
		}
	}
	// The blog was wrong: go back to the version that said 1.5 (v3).
	clk.Advance(time.Hour)
	if _, err := s.RevertConcept("app.firefox", 3, RevisionMeta{Cause: "user", Source: "user", Reason: "the blog was wrong"}); err != nil {
		t.Fatal(err)
	}
	if v, _ := s.Graph().Get("app.firefox"); v.Attributes["latestVersion"] != "1.5" {
		t.Fatalf("after revert attribute = %v, want 1.5", v.Attributes["latestVersion"])
	}
	clk.Advance(48 * time.Hour)
	if _, err := s.SetConceptAttribute("app.firefox", "latestVersion", "1.7", RevisionMeta{Cause: "learned", Source: "website", Reason: "release notes"}); err != nil {
		t.Fatal(err)
	}
	hist := s.ConceptHistory("app.firefox")
	// baseline, 1.4, 1.5, 1.6, revert, 1.7
	if len(hist) != 6 {
		t.Fatalf("firefox history = %d revisions: %+v", len(hist), hist)
	}
	if hist[5].Changes[0].Old != "1.5" || hist[5].Changes[0].New != "1.7" {
		t.Fatalf("post-revert change = %+v", hist[5].Changes)
	}
	// Reconstruct the value at each point in time.
	start := time.Date(2026, 9, 1, 8, 0, 0, 0, time.UTC)
	checkAt := func(at time.Time, want string) {
		t.Helper()
		v, ok := s.ConceptAttributeAt("app.firefox", "latestVersion", at)
		if !ok || v != want {
			t.Fatalf("value at %v = %v, %v; want %s", at, v, ok, want)
		}
	}
	checkAt(start.Add(1*time.Hour), "1.4")
	checkAt(start.Add(24*time.Hour+1*time.Hour), "1.5")
	checkAt(start.Add(48*time.Hour+30*time.Minute), "1.6")
	checkAt(start.Add(48*time.Hour+2*time.Hour), "1.5") // reverted an hour after 1.6
	checkAt(start.Add(96*time.Hour+2*time.Hour+1*time.Hour), "1.7")

	// Calculator anomaly in the middle of the timeline.
	clk.Advance(time.Hour)
	var digit5 *Edge
	for _, e := range s.Graph().Out("desktop.number-pad", RelHasPart) {
		if e.To == "desktop.button-digit-5" {
			digit5 = e
		}
	}
	_, err := s.LearnConceptStructure("desktop.number-pad", []string{
		"desktop.button-digit-7", "desktop.button-digit-8", "desktop.button-digit-9",
		"desktop.button-digit-4", "desktop.button-digit-6",
		"desktop.button-digit-1", "desktop.button-digit-2", "desktop.button-digit-3",
		"desktop.button-digit-0",
	}, RevisionMeta{Cause: "observed", Source: "screen", Data: map[string]any{"version": "2.0"}})
	if err != nil {
		t.Fatal(err)
	}
	// Background changes twice in working memory.
	s.Memory().SetFactMeta("background.color", "background", "#000000", 0.9, "observation", 0, RevisionMeta{Cause: "observed", Source: "screen"})
	clk.Advance(time.Hour)
	s.Memory().SetFactMeta("background.color", "background", "#ffffff", 0.9, "observation", 0, RevisionMeta{Cause: "observed", Source: "screen"})

	// Traversal: anomalies, changes since, search.
	an := s.Anomalies(start, 0.5, 5)
	if len(an) != 1 || an[0].Entity != "desktop.number-pad" {
		t.Fatalf("anomalies = %+v", an)
	}
	recent := s.ChangesSince(start.Add(70*time.Hour), 20)
	if len(recent) == 0 {
		t.Fatal("no changes since the revert window")
	}
	// A summary can be extracted from any revision.
	sum := DescribeRevision(an[0])
	if !stringsContains(sum, "desktop.number-pad") || !stringsContains(sum, "anomaly") {
		t.Fatalf("summary = %q", sum)
	}
	// Search across all scopes by entity.
	bg := s.SearchRevisions(RevisionQuery{Entity: "background.color", Desc: true})
	if len(bg) != 2 || bg[0].Changes[0].New != "#ffffff" {
		t.Fatalf("background search = %+v", bg)
	}
	// Search by kind.
	anomalies := s.SearchRevisions(RevisionQuery{Kind: RevAnomaly})
	if len(anomalies) != 1 {
		t.Fatalf("anomaly search = %+v", anomalies)
	}
	// The calculator's baseline still had the old probability.
	base := s.ConceptStateAtVersion("desktop.number-pad", 1)
	if em, ok := base["edges."+digit5.ID].(map[string]any); !ok || !valuesEqual(em["p"], 0.9) {
		t.Fatalf("calculator baseline edge = %v", base["edges."+digit5.ID])
	}
}

func stringsContains(s, sub string) bool {
	return len(s) >= len(sub) && (func() bool {
		for i := 0; i+len(sub) <= len(s); i++ {
			if s[i:i+len(sub)] == sub {
				return true
			}
		}
		return false
	})()
}

func TestRevisionLogConcurrent(t *testing.T) {
	s := newTestSpace(t)
	// Several goroutines record concept/working-memory revisions while others
	// traverse them; the log must stay consistent under -race.
	var wg sync.WaitGroup
	for w := 0; w < 4; w++ {
		wg.Add(1)
		go func(w int) {
			defer wg.Done()
			for i := 0; i < 100; i++ {
				s.Memory().SetFact(fmt.Sprintf("fact.%d", w), "", i, 0.9, "test", 0)
				_, _ = s.SetConceptAttribute("app.firefox", fmt.Sprintf("attr%d", w%2), i, RevisionMeta{Cause: "test", Source: "test"})
			}
		}(w)
	}
	for r := 0; r < 4; r++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for i := 0; i < 100; i++ {
				_ = s.ConceptHistory("app.firefox")
				_ = s.RecentRevisions(time.Time{}, 20)
				_ = s.SearchRevisions(RevisionQuery{Contains: "fact", Limit: 10})
				_, _ = s.Revisions().Latest(RevScopeFact, "fact.0")
			}
		}()
	}
	wg.Wait()
	// Every fact has its latest value and every revision has a unique seq.
	seen := map[int64]bool{}
	for _, rev := range s.Revisions().List(RevScopeFact, "fact.0") {
		if seen[rev.Seq] {
			t.Fatalf("duplicate seq %d", rev.Seq)
		}
		seen[rev.Seq] = true
	}
	if f, ok := s.Memory().GetFact("fact.0"); !ok || !valuesEqual(f.Value, 99) {
		t.Fatalf("final fact.0 = %+v, %v", f, ok)
	}
}

func TestFactRevisionMetadata(t *testing.T) {
	s := newTestSpace(t)
	s.Memory().RememberElement(SemanticElement{Key: "last.task", Kind: ElemTask, Text: "open firefox"})
	seq := s.Memory().RecordAction("app.firefox", "Firefox", "clicked the Firefox launcher")
	if seq == 0 {
		t.Fatal("action event not recorded")
	}
	s.Memory().SetFactMeta("last.opened", "program", "firefox", 0.95, "action", 0, RevisionMeta{
		Cause: "action", Source: "action", Reason: "opened after clicking the launcher",
	})
	h := s.FactHistory("last.opened")
	if len(h) != 1 || h[0].Data["actionSeq"] != seq {
		t.Fatalf("fact revision should carry the causal action seq %d: %+v", seq, h)
	}
	if h[0].Data["conceptId"] != "program" {
		t.Fatalf("fact revision metadata = %v", h[0].Data)
	}
}

// ---- benchmarks -------------------------------------------------------------

func BenchmarkRevisionRecord(b *testing.B) {
	log := NewRevisionLog()
	log.SetLimits(96, 4096)
	for i := 0; i < b.N; i++ {
		log.Record(Revision{Scope: RevScopeFact, Entity: "bench", Kind: RevValue,
			Changes: []Change{{Field: "value", Old: i, New: i + 1}}})
	}
}

func BenchmarkRevisionRecordDedupe(b *testing.B) {
	log := NewRevisionLog()
	rev := Revision{Scope: RevScopeFact, Entity: "bench", Kind: RevValue,
		Changes: []Change{{Field: "value", Old: 1, New: 2}}}
	log.Record(rev)
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		log.Record(rev)
	}
}

func BenchmarkConceptAttributeRevision(b *testing.B) {
	s, err := Open(":memory:", "1920x1080")
	if err != nil {
		b.Fatal(err)
	}
	defer s.Close()
	meta := RevisionMeta{Cause: "learned", Source: "website", Confidence: 0.9}
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		if _, err := s.SetConceptAttribute("app.firefox", "latestVersion", fmt.Sprintf("1.%d", i%1000), meta); err != nil {
			b.Fatal(err)
		}
	}
}

func BenchmarkFactSetUnchanged(b *testing.B) {
	s, err := Open(":memory:", "1920x1080")
	if err != nil {
		b.Fatal(err)
	}
	defer s.Close()
	s.Memory().SetFact("focused.rect", "window", Rect{10, 10, 500, 400}, 0.9, "action", 0)
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		s.Memory().SetFact("focused.rect", "window", Rect{10, 10, 500, 400}, 0.9, "action", 0)
	}
}

func BenchmarkRevisionStateAtVersion(b *testing.B) {
	log := NewRevisionLog()
	log.EnsureSnapshot(RevScopeConcept, "c", map[string]any{"name": "C", "attributes.x": 0}, "")
	for i := 1; i <= 50; i++ {
		log.Record(Revision{Scope: RevScopeConcept, Entity: "c", Kind: RevAttribute,
			Changes: []Change{{Field: "attributes.x", Old: i - 1, New: i}}})
	}
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		if _, ok := log.StateAtVersion(RevScopeConcept, "c", int64(1+(i%50))); !ok {
			b.Fatal("missing state")
		}
	}
}

func BenchmarkRevisionSearch(b *testing.B) {
	log := NewRevisionLog()
	for i := 0; i < 500; i++ {
		log.Record(Revision{Scope: RevScopeFact, Entity: fmt.Sprintf("k%d", i%20), Kind: RevValue,
			Changes: []Change{{Field: "value", Old: i, New: i + 1}}})
	}
	q := RevisionQuery{Scope: RevScopeFact, Entity: "k3", Desc: true, Limit: 10}
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		if len(log.Search(q)) == 0 {
			b.Fatal("no results")
		}
	}
}

func TestWhatChangedQuestionAndAnswer(t *testing.T) {
	s := newTestSpace(t)
	s.Memory().SetFactMeta("background.color", "background", "#102030", 0.9, "observation", 0, RevisionMeta{
		Cause: "observed", Source: "screen", Reason: "desktop background observed",
	})
	s.Memory().SetFactMeta("background.color", "background", "#405060", 0.9, "observation", 0, RevisionMeta{
		Cause: "observed", Source: "screen", Reason: "desktop background changed",
	})
	q := parseQuestion("what changed about the background?", "", "")
	if q == nil || q.Kind != "changes" || q.Query == "" {
		t.Fatalf("question parse = %+v", q)
	}
	r := NewRunner(RunnerDeps{Space: s, TaskID: "t", Request: "what changed?", NoSentinel: true})
	ans := r.changesAnswer(&Question{Kind: "changes"})
	if !stringsContains(ans, "background.color") || !stringsContains(ans, "#405060") {
		t.Fatalf("changes answer = %q", ans)
	}
	ansAbout := r.changesAnswer(q)
	if !stringsContains(ansAbout, "background.color") {
		t.Fatalf("changes answer about background = %q", ansAbout)
	}
}

// When the in-memory window is full, older revisions are still reachable: they
// are loaded from the store on demand for a version, a time or a diff.
func TestOldRevisionsLoadFromStore(t *testing.T) {
	path := filepath.Join(t.TempDir(), "space.db")
	s, err := Open(path, "1920x1080")
	if err != nil {
		t.Fatal(err)
	}
	defer s.Close()
	clk := newFakeClock(time.Date(2026, 10, 1, 8, 0, 0, 0, time.UTC))
	s.Revisions().SetClock(clk.Now)
	s.Revisions().SetLimits(4, 8)
	for i := 0; i < 10; i++ {
		if i > 0 {
			clk.Advance(time.Minute)
		}
		if _, err := s.SetConceptAttribute("app.firefox", "counter", i, RevisionMeta{Cause: "learned", Source: "test"}); err != nil {
			t.Fatal(err)
		}
	}
	if err := s.Flush(); err != nil {
		t.Fatal(err)
	}
	if !s.Revisions().Trimmed(RevScopeConcept, "app.firefox") {
		t.Fatalf("history should have been trimmed: %d in memory of %d", len(s.ConceptHistory("app.firefox")), s.Revisions().Count(RevScopeConcept, "app.firefox"))
	}
	// v1 baseline, v2 counter=0 … v5 counter=3 … v11 counter=9.
	rev, ok := s.RevisionVersion(RevScopeConcept, "app.firefox", 5)
	if !ok || rev.Version != 5 || !valuesEqual(rev.Changes[0].New, 3) {
		t.Fatalf("trimmed version 5 = %+v, %v", rev, ok)
	}
	st := s.ConceptStateAtVersion("app.firefox", 5)
	if st == nil || !valuesEqual(st["attributes.counter"], 3) {
		t.Fatalf("state at trimmed version 5 = %v", st)
	}
	at := time.Date(2026, 10, 1, 8, 3, 0, 0, time.UTC)
	if revAt, ok := s.RevisionAt(RevScopeConcept, "app.firefox", at); !ok || revAt.Version != 5 {
		t.Fatalf("revision at %v = %+v, %v; want v5", at, revAt, ok)
	}
	if v, ok := s.ConceptAttributeAt("app.firefox", "counter", at); !ok || !valuesEqual(v, 3) {
		t.Fatalf("attribute at %v = %v, %v; want 3", at, v, ok)
	}
	diff := s.DiffRevisions(RevScopeConcept, "app.firefox", 5, 9)
	if len(diff) != 1 || !valuesEqual(diff[0].Old, 3) || !valuesEqual(diff[0].New, 7) {
		t.Fatalf("diff 5→9 = %+v", diff)
	}
}
