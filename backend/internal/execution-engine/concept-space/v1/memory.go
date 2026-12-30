package conceptspace

import (
	"fmt"
	"sort"
	"sync"
	"time"
)

// TrackedConcept is a concept instance tracked across frames and tasks in
// working memory (pure symbolic/spatial state — never raw images).
type TrackedConcept struct {
	ID          string         `json:"id"`
	ConceptID   string         `json:"conceptId"`
	ConceptName string         `json:"conceptName"`
	Rect        Rect           `json:"rect"`
	PrevRect    Rect           `json:"prevRect,omitempty"`
	Posterior   float64        `json:"posterior"`
	State       string         `json:"state"` // present | gone
	FirstSeen   time.Time      `json:"firstSeen"`
	LastSeen    time.Time      `json:"lastSeen"`
	LastChanged time.Time      `json:"lastChanged"`
	SeenCount   int            `json:"seenCount"`
	Label       string         `json:"label,omitempty"`
	Meta        map[string]any `json:"meta,omitempty"`
}

// MemoryFact is a compact, timestamped fact the engine knows about the current
// desktop session (installed programs, last opened app, last created folder,
// last found files, detected DE, etc.).
type MemoryFact struct {
	Key        string    `json:"key"`
	ConceptID  string    `json:"conceptId,omitempty"`
	Value      any       `json:"value"`
	Confidence float64   `json:"confidence"`
	Source     string    `json:"source"` // observe | probe | action | user
	UpdatedAt  time.Time `json:"updatedAt"`
	ExpiresAt  time.Time `json:"expiresAt,omitempty"`
}

// WorldEvent is a structured, causally-linked entry in the cross-episode world
// timeline (concept appeared/moved/disappeared, action taken, fact learned).
type WorldEvent struct {
	Seq         int64     `json:"seq"`
	At          time.Time `json:"at"`
	Kind        string    `json:"kind"` // appeared | disappeared | moved | resized | action | fact | goal-met | goal-missed | task-start | task-end
	ConceptID   string    `json:"conceptId,omitempty"`
	ConceptName string    `json:"conceptName,omitempty"`
	EntityID    string    `json:"entityId,omitempty"`
	Rect        *Rect     `json:"rect,omitempty"`
	Summary     string    `json:"summary"`
	CauseSeq    int64     `json:"causeSeq,omitempty"`
	DurationMs  int64     `json:"durationMs,omitempty"`
}

// MemoryView is the compact JSON snapshot of working memory and world timeline
// exposed to the UI and API.
type MemoryView struct {
	Entities []TrackedConcept  `json:"entities"`
	Facts    []MemoryFact      `json:"facts"`
	Timeline []WorldEvent      `json:"timeline"`
	Goals    []Goal            `json:"goals,omitempty"`
	Elements []SemanticElement `json:"elements,omitempty"`
}

// ConceptMemory holds the engine's live working memory of concepts, facts, and
// the structured world timeline across observations and tasks.
type ConceptMemory struct {
	mu            sync.RWMutex
	entities      map[string]*TrackedConcept
	facts         map[string]MemoryFact
	factDirty     map[string]bool // durable facts to write on the next Flush
	factRemoved   map[string]bool // durable facts dropped since the last Flush
	timeline      []WorldEvent
	nextEntityID  int64
	nextEventSeq  int64
	lastActionSeq int64
	lastActionAt  time.Time
	maxEntities   int
	maxTimeline   int

	// Version ledger shared with the space: every fact and tracked entity
	// keeps its history here (bounded in memory, persisted on flush).
	revs *RevisionLog

	// Semantic memory: what the user asked to keep (goals, preferences,
	// constraints, names, answers) and the goal tree, ranked by importance.
	elements       map[string]*SemanticElement
	elementDirty   map[string]bool
	elementRemoved map[string]bool
	goals          map[string]*Goal
	goalDirty      map[string]bool
	goalRemoved    map[string]bool
	nextGoalID     int64
}

// NewConceptMemory creates a bounded working memory for a Space.
func NewConceptMemory() *ConceptMemory {
	return &ConceptMemory{
		entities:       map[string]*TrackedConcept{},
		facts:          map[string]MemoryFact{},
		factDirty:      map[string]bool{},
		factRemoved:    map[string]bool{},
		elements:       map[string]*SemanticElement{},
		elementDirty:   map[string]bool{},
		elementRemoved: map[string]bool{},
		goals:          map[string]*Goal{},
		goalDirty:      map[string]bool{},
		goalRemoved:    map[string]bool{},
		maxEntities:    64,
		maxTimeline:    4000, // the whole session's world timeline; the UI shows a window of it
		revs:           NewRevisionLog(),
	}
}

// SetRevisionLog shares a revision ledger with the space. The ledger is set
// once at construction time, before the memory is used concurrently.
func (m *ConceptMemory) SetRevisionLog(l *RevisionLog) {
	if m == nil || l == nil {
		return
	}
	m.revs = l
}

// Revisions returns the revision ledger of the working memory.
func (m *ConceptMemory) Revisions() *RevisionLog {
	if m == nil {
		return nil
	}
	return m.revs
}

// SyncObservation updates tracked concept entities from a full observation's
// identified instances, emitting structured appeared/moved/resized/disappeared
// events on the world timeline.
func (m *ConceptMemory) SyncObservation(at time.Time, instances []*Instance, g *Graph) {
	if m == nil {
		return
	}
	if at.IsZero() {
		at = time.Now()
	}
	m.mu.Lock()
	defer m.mu.Unlock()

	cause := m.recentActionCauseLocked(at)
	matched := map[string]bool{}

	for _, inst := range instances {
		if inst == nil || !inst.Identified {
			continue
		}
		var best *TrackedConcept
		bestScore := 0.0
		for _, ent := range m.entities {
			if matched[ent.ID] || ent.ConceptID != inst.ConceptID {
				continue
			}
			// Prefer matching already-present entities with spatial overlap or proximity.
			iou := ent.Rect.IoU(inst.Rect)
			score := iou
			if ent.State == "present" {
				score += 0.2
			}
			if iou < 0.25 && ent.State == "present" {
				// Allow matching a moved window/element of the same concept if similar size.
				dw := abs64(ent.Rect.W() - inst.Rect.W())
				dh := abs64(ent.Rect.H() - inst.Rect.H())
				if ent.Rect.W() > 0 && ent.Rect.H() > 0 && dw <= ent.Rect.W()/5 && dh <= ent.Rect.H()/5 {
					score = 0.25
				} else {
					continue
				}
			} else if iou < 0.25 {
				continue
			}
			if score > bestScore {
				bestScore = score
				best = ent
			}
		}

		if best != nil {
			matched[best.ID] = true
			wasGone := best.State != "present"
			dx := abs64(best.Rect.X0 - inst.Rect.X0)
			dy := abs64(best.Rect.Y0 - inst.Rect.Y0)
			dw := abs64(best.Rect.W() - inst.Rect.W())
			dh := abs64(best.Rect.H() - inst.Rect.H())
			moved := dx > 18 || dy > 18
			resized := dw > 24 || dh > 24

			prevRect := best.Rect
			best.PrevRect = best.Rect
			best.Rect = inst.Rect
			best.Posterior = round(inst.Posterior, 3)
			best.State = "present"
			best.LastSeen = at
			best.SeenCount++
			if wasGone {
				best.LastChanged = at
				rc := inst.Rect
				m.appendEventLocked(WorldEvent{
					At: at, Kind: "appeared", ConceptID: best.ConceptID, ConceptName: best.ConceptName,
					EntityID: best.ID, Rect: &rc, CauseSeq: cause,
					Summary: fmt.Sprintf("%s reappeared at (%d,%d)", best.ConceptName, rc.X0, rc.Y0),
				})
				m.recordEntityRevisionLocked(best, at, RevState, []Change{
					{Field: "state", Old: "gone", New: "present"},
					{Field: "rect", Old: prevRect, New: inst.Rect},
				}, 0)
			} else if resized {
				best.LastChanged = at
				rc := inst.Rect
				m.appendEventLocked(WorldEvent{
					At: at, Kind: "resized", ConceptID: best.ConceptID, ConceptName: best.ConceptName,
					EntityID: best.ID, Rect: &rc, CauseSeq: cause,
					Summary: fmt.Sprintf("%s resized to %dx%d", best.ConceptName, rc.W(), rc.H()),
				})
				m.recordEntityRevisionLocked(best, at, RevState, []Change{{Field: "rect", Old: prevRect, New: inst.Rect}}, 750*time.Millisecond)
			} else if moved {
				best.LastChanged = at
				rc := inst.Rect
				m.appendEventLocked(WorldEvent{
					At: at, Kind: "moved", ConceptID: best.ConceptID, ConceptName: best.ConceptName,
					EntityID: best.ID, Rect: &rc, CauseSeq: cause,
					Summary: fmt.Sprintf("%s moved to (%d,%d)", best.ConceptName, rc.X0, rc.Y0),
				})
				m.recordEntityRevisionLocked(best, at, RevState, []Change{{Field: "rect", Old: prevRect, New: inst.Rect}}, 750*time.Millisecond)
			}
			continue
		}

		// New concept entity appeared.
		m.nextEntityID++
		id := fmt.Sprintf("mem-%d", m.nextEntityID)
		ent := &TrackedConcept{
			ID:          id,
			ConceptID:   inst.ConceptID,
			ConceptName: inst.ConceptName,
			Rect:        inst.Rect,
			Posterior:   round(inst.Posterior, 3),
			State:       "present",
			FirstSeen:   at,
			LastSeen:    at,
			LastChanged: at,
			SeenCount:   1,
		}
		m.entities[id] = ent
		matched[id] = true
		rc := inst.Rect
		m.appendEventLocked(WorldEvent{
			At: at, Kind: "appeared", ConceptID: ent.ConceptID, ConceptName: ent.ConceptName,
			EntityID: ent.ID, Rect: &rc, CauseSeq: cause,
			Summary: fmt.Sprintf("%s appeared at (%d,%d %dx%d)", ent.ConceptName, rc.X0, rc.Y0, rc.W(), rc.H()),
		})
		m.recordEntityRevisionLocked(ent, at, RevCreated, []Change{
			{Field: "conceptId", New: ent.ConceptID},
			{Field: "rect", New: inst.Rect},
			{Field: "state", New: "present"},
		}, 0)
	}

	// Mark previously present entities not seen in this full observation as gone.
	for _, ent := range m.entities {
		if ent.State == "present" && !matched[ent.ID] {
			ent.State = "gone"
			ent.LastChanged = at
			rc := ent.Rect
			m.appendEventLocked(WorldEvent{
				At: at, Kind: "disappeared", ConceptID: ent.ConceptID, ConceptName: ent.ConceptName,
				EntityID: ent.ID, Rect: &rc, CauseSeq: cause,
				Summary: fmt.Sprintf("%s gone (was at %d,%d)", ent.ConceptName, rc.X0, rc.Y0),
			})
			m.recordEntityRevisionLocked(ent, at, RevState, []Change{{Field: "state", Old: "present", New: "gone"}}, 0)
		}
	}
	m.pruneEntitiesLocked()
}

// RecordAction logs an action on the world timeline and marks it as the active
// causal anchor for subsequent screen transitions.
func (m *ConceptMemory) RecordAction(conceptID, conceptName, summary string) int64 {
	if m == nil {
		return 0
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	now := time.Now()
	seq := m.appendEventLocked(WorldEvent{
		At: now, Kind: "action", ConceptID: conceptID, ConceptName: conceptName, Summary: summary,
	})
	m.lastActionSeq = seq
	m.lastActionAt = now
	return seq
}

// RecordEvent logs a structured event (task-start, task-end, goal-met, goal-missed).
func (m *ConceptMemory) RecordEvent(kind, conceptID, conceptName, summary string, durMs int64) int64 {
	if m == nil {
		return 0
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	now := time.Now()
	cause := int64(0)
	if kind == "goal-met" || kind == "goal-missed" {
		cause = m.recentActionCauseLocked(now)
	}
	return m.appendEventLocked(WorldEvent{
		At: now, Kind: kind, ConceptID: conceptID, ConceptName: conceptName,
		Summary: summary, CauseSeq: cause, DurationMs: durMs,
	})
}

// SetFact stores or updates a lightweight symbolic fact in working memory.
// A changed value creates a new revision of the fact (old → new, when, why).
func (m *ConceptMemory) SetFact(key, conceptID string, value any, conf float64, source string, ttl time.Duration) {
	m.SetFactMeta(key, conceptID, value, conf, source, ttl, RevisionMeta{})
}

// SetFactMeta is SetFact with revision metadata: the cause, source, reason
// and any extra data recorded with the new version of the fact.
func (m *ConceptMemory) SetFactMeta(key, conceptID string, value any, conf float64, source string, ttl time.Duration, meta RevisionMeta) {
	if m == nil || key == "" {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	now := time.Now()
	var exp time.Time
	if ttl > 0 {
		exp = now.Add(ttl)
	}
	prev, existed := m.facts[key]
	if existed && prev.ExpiresAt.IsZero() && !exp.IsZero() {
		// A durable fact is replaced by a short-lived one: forget the stored copy.
		m.factRemoved[key] = true
	}
	fact := MemoryFact{
		Key: key, ConceptID: conceptID, Value: value,
		Confidence: round(conf, 3), Source: source, UpdatedAt: now, ExpiresAt: exp,
	}
	m.facts[key] = fact
	if exp.IsZero() {
		m.factDirty[key] = true
		delete(m.factRemoved, key)
	}
	changed := !existed || !valuesEqual(prev.Value, value)
	if changed {
		m.appendEventLocked(WorldEvent{
			At: now, Kind: "fact", ConceptID: conceptID,
			Summary: fmt.Sprintf("%s = %v", key, value),
		})
	}
	m.recordFactRevisionLocked(prev, existed, fact, ttl, meta)
	if len(m.facts) > 128 {
		// Drop oldest fact.
		var oldKey string
		var oldAt time.Time
		for k, f := range m.facts {
			if oldKey == "" || f.UpdatedAt.Before(oldAt) {
				oldKey, oldAt = k, f.UpdatedAt
			}
		}
		m.deleteFactLocked(oldKey)
	}
}

// recordFactRevisionLocked appends a revision when a fact appears or its
// value/concept changes. Unchanged re-writes (the common case on hot paths
// like focused.rect or installed:…) cost a comparison and nothing else.
func (m *ConceptMemory) recordFactRevisionLocked(prev MemoryFact, existed bool, fact MemoryFact, ttl time.Duration, meta RevisionMeta) {
	if m.revs == nil {
		return
	}
	conceptChanged := existed && prev.ConceptID != fact.ConceptID
	if existed && valuesEqual(prev.Value, fact.Value) && !conceptChanged {
		return
	}
	data := cloneAnyMap(meta.Data)
	if data == nil {
		data = map[string]any{}
	}
	data["conceptId"] = fact.ConceptID
	data["source"] = fact.Source
	data["confidence"] = fact.Confidence
	if ttl > 0 {
		data["ttlMs"] = ttl.Milliseconds()
	}
	if seq := m.recentActionCauseLocked(fact.UpdatedAt); seq > 0 {
		data["actionSeq"] = seq
	}
	m2 := meta
	if m2.Cause == "" {
		m2.Cause = fact.Source
	}
	if m2.Source == "" {
		m2.Source = fact.Source
	}
	if m2.Confidence == 0 {
		m2.Confidence = fact.Confidence
	}
	if !existed {
		m2.Data = data
		m.revs.Record(m2.toRevision(RevScopeFact, fact.Key, RevCreated, []Change{{Field: "value", New: fact.Value}}))
		return
	}
	data["previousSource"] = prev.Source
	data["previousConfidence"] = prev.Confidence
	m2.Data = data
	var changes []Change
	if !valuesEqual(prev.Value, fact.Value) {
		changes = append(changes, Change{Field: "value", Old: prev.Value, New: fact.Value})
	}
	if conceptChanged {
		changes = append(changes, Change{Field: "conceptId", Old: prev.ConceptID, New: fact.ConceptID})
	}
	m.revs.Record(m2.toRevision(RevScopeFact, fact.Key, RevValue, changes))
}

// recordEntityRevisionLocked versions a tracked entity when it appears, moves,
// resizes or disappears. Rapid moves are coalesced into one revision.
func (m *ConceptMemory) recordEntityRevisionLocked(ent *TrackedConcept, at time.Time, kind string, changes []Change, coalesce time.Duration) {
	if m.revs == nil || ent == nil || len(changes) == 0 {
		return
	}
	rev := Revision{
		Scope: RevScopeEntity, Entity: ent.ID, Kind: kind, At: at,
		Cause: "observation", Source: "screen", Confidence: 0.9,
		Changes: changes,
		Data: map[string]any{
			"conceptId": ent.ConceptID, "name": ent.ConceptName,
		},
	}
	if coalesce > 0 {
		m.revs.RecordCoalesced(rev, coalesce)
	} else {
		m.revs.Record(rev)
	}
}

// deleteFactLocked drops a fact and, when it was durable, schedules its
// stored copy for removal too.
func (m *ConceptMemory) deleteFactLocked(key string) {
	if f, ok := m.facts[key]; ok && f.ExpiresAt.IsZero() {
		m.factRemoved[key] = true
	}
	delete(m.facts, key)
	delete(m.factDirty, key)
}

// DrainDirty returns the durable facts changed since the last call (to
// upsert, and to delete) and forgets them, so each is written once.
func (m *ConceptMemory) DrainDirty() (upserts []MemoryFact, removed []string) {
	if m == nil {
		return nil, nil
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	for key := range m.factDirty {
		if f, ok := m.facts[key]; ok && f.ExpiresAt.IsZero() {
			upserts = append(upserts, f)
		}
	}
	for key := range m.factRemoved {
		removed = append(removed, key)
	}
	m.factDirty = map[string]bool{}
	m.factRemoved = map[string]bool{}
	return upserts, removed
}

// Restore loads durable facts back into working memory after a restart or
// an environment change. The durable set is what the store holds, so it
// replaces the durable facts in memory wholesale; short-lived facts are left
// to expire on their own. Restored knowledge is history, not news: nothing
// is appended to the timeline.
func (m *ConceptMemory) Restore(facts []MemoryFact) {
	if m == nil {
		return
	}
	m.mu.Lock()
	defer m.mu.Unlock()
	for k, f := range m.facts {
		if f.ExpiresAt.IsZero() {
			delete(m.facts, k)
		}
	}
	now := time.Now()
	for _, f := range facts {
		if f.Key == "" || (!f.ExpiresAt.IsZero() && now.After(f.ExpiresAt)) {
			continue
		}
		m.facts[f.Key] = f
	}
}

// GetFact returns a non-expired fact from working memory.
func (m *ConceptMemory) GetFact(key string) (MemoryFact, bool) {
	if m == nil || key == "" {
		return MemoryFact{}, false
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	f, ok := m.facts[key]
	if !ok {
		return MemoryFact{}, false
	}
	if !f.ExpiresAt.IsZero() && time.Now().After(f.ExpiresAt) {
		return MemoryFact{}, false
	}
	return f, true
}

// Present returns currently present tracked entities matching conceptID (or IsA).
func (m *ConceptMemory) Present(conceptID string, g *Graph) []TrackedConcept {
	if m == nil {
		return nil
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	var out []TrackedConcept
	for _, ent := range m.entities {
		if ent.State != "present" {
			continue
		}
		if ent.ConceptID == conceptID || (g != nil && g.IsA(ent.ConceptID, conceptID)) {
			out = append(out, *ent)
		}
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i].LastSeen.After(out[j].LastSeen) })
	return out
}

// Remembered returns the most recently seen tracked entity for conceptID.
func (m *ConceptMemory) Remembered(conceptID string, g *Graph) *TrackedConcept {
	if m == nil {
		return nil
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	var best *TrackedConcept
	for _, ent := range m.entities {
		if ent.ConceptID != conceptID && (g == nil || !g.IsA(ent.ConceptID, conceptID)) {
			continue
		}
		if best == nil || (ent.State == "present" && best.State != "present") ||
			(ent.State == best.State && ent.LastSeen.After(best.LastSeen)) {
			cp := *ent
			best = &cp
		}
	}
	return best
}

// Snapshot returns a compact copy of working memory for API/UI inspection.
func (m *ConceptMemory) Snapshot() *MemoryView {
	if m == nil {
		return nil
	}
	m.mu.RLock()
	defer m.mu.RUnlock()
	now := time.Now()
	ents := make([]TrackedConcept, 0, len(m.entities))
	for _, e := range m.entities {
		ents = append(ents, *e)
	}
	sort.SliceStable(ents, func(i, j int) bool {
		if (ents[i].State == "present") != (ents[j].State == "present") {
			return ents[i].State == "present"
		}
		return ents[i].LastSeen.After(ents[j].LastSeen)
	})
	if len(ents) > 32 {
		ents = ents[:32]
	}
	facts := make([]MemoryFact, 0, len(m.facts))
	for _, f := range m.facts {
		if !f.ExpiresAt.IsZero() && now.After(f.ExpiresAt) {
			continue
		}
		facts = append(facts, f)
	}
	sort.SliceStable(facts, func(i, j int) bool { return facts[i].UpdatedAt.After(facts[j].UpdatedAt) })
	if len(facts) > 32 {
		facts = facts[:32]
	}
	tl := m.timeline
	if len(tl) > 600 {
		tl = tl[len(tl)-600:]
	}
	tlCopy := make([]WorldEvent, len(tl))
	copy(tlCopy, tl)

	goals := make([]Goal, 0, len(m.goals))
	for _, g := range m.goals {
		if !g.ExpiresAt.IsZero() && now.After(g.ExpiresAt) && g.Kind != GoalLongTerm {
			continue
		}
		goals = append(goals, *g)
	}
	sort.SliceStable(goals, func(i, j int) bool {
		if ri, rj := goalRank(goals[i].Status), goalRank(goals[j].Status); ri != rj {
			return ri < rj
		}
		if goals[i].Importance != goals[j].Importance {
			return goals[i].Importance > goals[j].Importance
		}
		return goals[i].UpdatedAt.After(goals[j].UpdatedAt)
	})
	if len(goals) > 32 {
		goals = goals[:32]
	}
	elems := make([]SemanticElement, 0, len(m.elements))
	for _, el := range m.elements {
		if !el.ExpiresAt.IsZero() && now.After(el.ExpiresAt) {
			continue
		}
		elems = append(elems, *el)
	}
	sort.SliceStable(elems, func(i, j int) bool {
		if elems[i].Importance != elems[j].Importance {
			return elems[i].Importance > elems[j].Importance
		}
		return elems[i].LastSeen.After(elems[j].LastSeen)
	})
	if len(elems) > 32 {
		elems = elems[:32]
	}
	return &MemoryView{Entities: ents, Facts: facts, Timeline: tlCopy, Goals: goals, Elements: elems}
}

func (m *ConceptMemory) recentActionCauseLocked(at time.Time) int64 {
	if m.lastActionSeq > 0 && !m.lastActionAt.IsZero() && at.Sub(m.lastActionAt) <= 8*time.Second {
		return m.lastActionSeq
	}
	return 0
}

func (m *ConceptMemory) appendEventLocked(ev WorldEvent) int64 {
	m.nextEventSeq++
	ev.Seq = m.nextEventSeq
	m.timeline = append(m.timeline, ev)
	if len(m.timeline) > m.maxTimeline {
		m.timeline = m.timeline[len(m.timeline)-m.maxTimeline:]
	}
	return ev.Seq
}

func (m *ConceptMemory) pruneEntitiesLocked() {
	if len(m.entities) <= m.maxEntities {
		return
	}
	type pair struct {
		id string
		at time.Time
		on bool
	}
	list := make([]pair, 0, len(m.entities))
	for id, e := range m.entities {
		list = append(list, pair{id: id, at: e.LastSeen, on: e.State == "present"})
	}
	sort.Slice(list, func(i, j int) bool {
		if list[i].on != list[j].on {
			return !list[i].on // drop gone entities first
		}
		return list[i].at.Before(list[j].at)
	})
	for i := 0; i < len(list)-m.maxEntities; i++ {
		delete(m.entities, list[i].id)
	}
}
