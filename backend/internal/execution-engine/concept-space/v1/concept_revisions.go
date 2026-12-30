package conceptspace

import (
	"fmt"
	"math"
	"reflect"
	"sort"
	"strings"
	"time"
)

// RevisionMeta says why a concept or working-memory element changed and how
// sure the engine is. Cause is what kind of event changed it ("learned",
// "observed", "action", "user", "llm", "reverted"); Source is where it came
// from ("website", "screen", "command", "probe"); Reason is a short
// explanation; Data is free-form metadata kept on the revision (a version
// label, the expected elements, the observed page, …).
type RevisionMeta struct {
	Cause      string
	Source     string
	Reason     string
	Confidence float64
	Anomaly    float64
	Data       map[string]any
}

func (m RevisionMeta) normalized() RevisionMeta {
	if m.Cause == "" {
		m.Cause = "learned"
	}
	if m.Source == "" {
		m.Source = m.Cause
	}
	if m.Confidence == 0 {
		m.Confidence = 0.8
	}
	m.Confidence = clamp01(m.Confidence)
	m.Anomaly = clamp01(m.Anomaly)
	return m
}

func (m RevisionMeta) toRevision(scope, entity, kind string, changes []Change) Revision {
	m = m.normalized()
	return Revision{
		Scope: scope, Entity: entity, Kind: kind,
		Cause: m.Cause, Source: m.Source, Reason: m.Reason,
		Confidence: m.Confidence, Anomaly: m.Anomaly,
		Changes: changes, Data: cloneAnyMap(m.Data),
	}
}

// Revisions returns the revision ledger of the space (concepts and working
// memory share it).
func (s *Space) Revisions() *RevisionLog {
	if s == nil {
		return nil
	}
	return s.revisions
}

// RevisionsFor returns the full history of one entity, oldest first. When the
// entity is not in memory yet, or older revisions were trimmed from the
// in-memory window, the complete history is loaded from the store and merged
// with any newer unflushed revisions.
func (s *Space) RevisionsFor(scope, entity string) []Revision {
	if s == nil || s.revisions == nil {
		return nil
	}
	if s.revisions.Count(scope, entity) > 0 && !s.revisions.Trimmed(scope, entity) {
		return s.revisions.List(scope, entity)
	}
	mem := s.revisions.List(scope, entity)
	if s.store != nil {
		if stored, err := s.store.LoadRevisions(scope, entity, 0); err == nil && len(stored) > 0 {
			if len(mem) == 0 {
				s.revisions.Restore(stored)
				return stored
			}
			byVer := make(map[int64]Revision, len(stored)+len(mem))
			for _, r := range stored {
				byVer[r.Version] = r
			}
			for _, r := range mem {
				byVer[r.Version] = r
			}
			out := make([]Revision, 0, len(byVer))
			for _, r := range byVer {
				out = append(out, r)
			}
			sort.Slice(out, func(i, j int) bool { return out[i].Version < out[j].Version })
			return out
		}
	}
	return mem
}

// ConceptHistory returns every recorded revision of a concept (its attributes
// and its outgoing structure), oldest first.
func (s *Space) ConceptHistory(conceptID string) []Revision {
	return s.RevisionsFor(RevScopeConcept, conceptID)
}

// FactHistory returns every recorded revision of a working-memory fact.
func (s *Space) FactHistory(key string) []Revision {
	return s.RevisionsFor(RevScopeFact, key)
}

// RevisionAt returns the latest revision of an entity at or before t.
func (s *Space) RevisionAt(scope, entity string, t time.Time) (Revision, bool) {
	if s == nil || s.revisions == nil {
		return Revision{}, false
	}
	if s.revisions.Count(scope, entity) == 0 && s.store != nil {
		_ = s.RevisionsFor(scope, entity)
	}
	// When older revisions were trimmed from memory, the newest in-memory
	// revision at or before t may not be the true one: ask the store.
	if s.revisions.Trimmed(scope, entity) {
		if stored := s.storedRevisions(scope, entity); len(stored) > 0 {
			for i := len(stored) - 1; i >= 0; i-- {
				if !stored[i].At.After(t) {
					return stored[i], true
				}
			}
			return Revision{}, false
		}
	}
	if rev, ok := s.revisions.At(scope, entity, t); ok {
		return rev, true
	}
	if stored := s.storedRevisions(scope, entity); len(stored) > 0 {
		for i := len(stored) - 1; i >= 0; i-- {
			if !stored[i].At.After(t) {
				return stored[i], true
			}
		}
	}
	return Revision{}, false
}

// RevisionVersion returns a specific version of an entity.
func (s *Space) RevisionVersion(scope, entity string, version int64) (Revision, bool) {
	if s == nil || s.revisions == nil {
		return Revision{}, false
	}
	if s.revisions.Count(scope, entity) == 0 && s.store != nil {
		_ = s.RevisionsFor(scope, entity)
	}
	if rev, ok := s.revisions.AtVersion(scope, entity, version); ok {
		return rev, true
	}
	for _, r := range s.storedRevisions(scope, entity) {
		if r.Version == version {
			return r, true
		}
	}
	return Revision{}, false
}

// storedRevisions loads one entity's full persisted history (oldest first).
func (s *Space) storedRevisions(scope, entity string) []Revision {
	if s == nil || s.store == nil {
		return nil
	}
	revs, err := s.store.LoadRevisions(scope, entity, 0)
	if err != nil {
		return nil
	}
	return revs
}

// stateAtFromRevisions replays revisions in version order up to the version
// (version > 0) or to time t (version == 0), returning the reconstructed state.
func stateAtFromRevisions(revs []Revision, version int64, t time.Time) (map[string]any, bool) {
	state := map[string]any{}
	found := false
	for _, r := range revs {
		if version > 0 {
			if r.Version > version {
				break
			}
		} else if !t.IsZero() && r.At.After(t) {
			continue
		}
		found = true
		if r.Snapshot != nil {
			state = cloneAnyMap(r.Snapshot)
		}
		for _, c := range r.Changes {
			if c.New == nil {
				delete(state, c.Field)
			} else {
				state[c.Field] = c.New
			}
		}
	}
	return state, found
}

// RevisionStateAt reconstructs the state of an entity at time t. For a
// concept it is the flat map of its core fields, attributes (as
// "attributes.<key>") and outgoing edges (as "edges.<edge id>"). The zero time
// returns the current state.
func (s *Space) RevisionStateAt(scope, entity string, t time.Time) map[string]any {
	if s == nil || s.revisions == nil {
		return nil
	}
	if scope == RevScopeConcept {
		return s.ConceptStateAt(entity, t)
	}
	if t.IsZero() {
		if s.revisions.Trimmed(scope, entity) {
			if stored := s.storedRevisions(scope, entity); len(stored) > 0 {
				if st, ok := stateAtFromRevisions(stored, stored[len(stored)-1].Version, time.Time{}); ok {
					return st
				}
			}
		}
		rev, ok := s.revisions.Latest(scope, entity)
		if !ok {
			return nil
		}
		if st, ok := s.revisions.StateAtVersion(scope, entity, rev.Version); ok {
			return st
		}
		if stored := s.storedRevisions(scope, entity); len(stored) > 0 {
			if st, ok := stateAtFromRevisions(stored, rev.Version, time.Time{}); ok {
				return st
			}
		}
		return nil
	}
	if st, ok := s.revisions.StateAt(scope, entity, t); ok {
		return st
	}
	if stored := s.storedRevisions(scope, entity); len(stored) > 0 {
		if st, ok := stateAtFromRevisions(stored, 0, t); ok {
			return st
		}
	}
	return nil
}

// ensureConceptBaselineLocked records the concept's current full state as its
// baseline revision when it has no history yet. Skip the snapshot work when a
// baseline already exists: the concept graph has hubs with many edges and the
// common path (changing one attribute) must stay cheap.
func (s *Space) ensureConceptBaselineLocked(c *Concept) {
	if c == nil || s.revisions == nil {
		return
	}
	if s.revisions.Count(RevScopeConcept, c.ID) > 0 {
		return
	}
	s.revisions.EnsureSnapshot(RevScopeConcept, c.ID, s.conceptSnapshotLocked(c), RevBaseline)
}

// ConceptStateAt reconstructs a concept's state at time t: its core fields,
// attributes (keys "attributes.<name>") and outgoing edges (keys
// "edges.<edge id>"). The zero time returns the current state.
func (s *Space) ConceptStateAt(conceptID string, t time.Time) map[string]any {
	if s == nil {
		return nil
	}
	if !t.IsZero() && s.revisions != nil {
		if s.revisions.Count(RevScopeConcept, conceptID) == 0 && s.store != nil {
			_ = s.RevisionsFor(RevScopeConcept, conceptID)
		}
		if s.revisions.Trimmed(RevScopeConcept, conceptID) {
			if stored := s.storedRevisions(RevScopeConcept, conceptID); len(stored) > 0 {
				if st, ok := stateAtFromRevisions(stored, 0, t); ok {
					return st
				}
			}
		}
		if st, ok := s.revisions.StateAt(RevScopeConcept, conceptID, t); ok {
			return st
		}
		if stored := s.storedRevisions(RevScopeConcept, conceptID); len(stored) > 0 {
			if st, ok := stateAtFromRevisions(stored, 0, t); ok {
				return st
			}
		}
	}
	s.mu.RLock()
	defer s.mu.RUnlock()
	c, ok := s.graph.Get(conceptID)
	if !ok {
		return nil
	}
	return s.conceptSnapshotLocked(c)
}

// ConceptStateAtVersion reconstructs a concept's state at one of its versions.
func (s *Space) ConceptStateAtVersion(conceptID string, version int64) map[string]any {
	if s == nil || s.revisions == nil {
		return nil
	}
	if s.revisions.Count(RevScopeConcept, conceptID) == 0 && s.store != nil {
		_ = s.RevisionsFor(RevScopeConcept, conceptID)
	}
	if st, ok := s.revisions.StateAtVersion(RevScopeConcept, conceptID, version); ok {
		return st
	}
	if stored := s.storedRevisions(RevScopeConcept, conceptID); len(stored) > 0 {
		if st, ok := stateAtFromRevisions(stored, version, time.Time{}); ok {
			return st
		}
	}
	return nil
}

// ConceptAttributeAt returns the value of a concept attribute at time t, using
// the revision history (falling back to the current value when the attribute
// never changed).
func (s *Space) ConceptAttributeAt(conceptID, key string, t time.Time) (any, bool) {
	st := s.ConceptStateAt(conceptID, t)
	if st == nil {
		return nil, false
	}
	v, ok := st["attributes."+key]
	return v, ok
}

// DiffRevisions returns the field-level difference between two versions of an
// entity.
func (s *Space) DiffRevisions(scope, entity string, v1, v2 int64) []Change {
	if s == nil || s.revisions == nil {
		return nil
	}
	if s.revisions.Count(scope, entity) == 0 && s.store != nil {
		_ = s.RevisionsFor(scope, entity)
	}
	if d := s.revisions.DiffVersions(scope, entity, v1, v2); d != nil {
		return d
	}
	if stored := s.storedRevisions(scope, entity); len(stored) > 0 {
		a, ok1 := stateAtFromRevisions(stored, v1, time.Time{})
		b, ok2 := stateAtFromRevisions(stored, v2, time.Time{})
		if ok1 && ok2 {
			return diffStates(a, b)
		}
	}
	return nil
}

// FactValueAt returns the value of a working-memory fact at time t.
func (s *Space) FactValueAt(key string, t time.Time) (any, bool) {
	if s == nil || s.revisions == nil {
		return nil, false
	}
	if s.revisions.Count(RevScopeFact, key) == 0 && s.store != nil {
		_ = s.RevisionsFor(RevScopeFact, key)
	}
	var st map[string]any
	var ok bool
	if s.revisions.Trimmed(RevScopeFact, key) {
		if stored := s.storedRevisions(RevScopeFact, key); len(stored) > 0 {
			if t.IsZero() {
				st, ok = stateAtFromRevisions(stored, stored[len(stored)-1].Version, time.Time{})
			} else {
				st, ok = stateAtFromRevisions(stored, 0, t)
			}
		}
	}
	if !ok {
		if t.IsZero() {
			rev, has := s.revisions.Latest(RevScopeFact, key)
			if !has {
				return nil, false
			}
			st, ok = s.revisions.StateAtVersion(RevScopeFact, key, rev.Version)
		} else {
			st, ok = s.revisions.StateAt(RevScopeFact, key, t)
		}
	}
	if !ok {
		if stored := s.storedRevisions(RevScopeFact, key); len(stored) > 0 {
			if st, has := stateAtFromRevisions(stored, 0, t); has {
				v, exists := st["value"]
				return v, exists
			}
		}
		return nil, false
	}
	v, has := st["value"]
	return v, has
}

// RecentRevisions returns the newest revisions across all entities at or after
// since (zero = all), oldest first, up to limit. Persisted history is merged
// in when the in-memory window does not reach far enough.
func (s *Space) RecentRevisions(since time.Time, limit int) []Revision {
	if s == nil || s.revisions == nil {
		return nil
	}
	if limit <= 0 {
		limit = 50
	}
	revs := s.revisions.Recent(since, 0)
	if s.store != nil && len(revs) < limit {
		if stored, err := s.store.LoadRecentRevisions(since, limit); err == nil && len(stored) > 0 {
			seen := make(map[string]bool, len(revs))
			for _, r := range revs {
				seen[revisionKey(r)] = true
			}
			for _, r := range stored {
				if !seen[revisionKey(r)] {
					revs = append(revs, r)
					seen[revisionKey(r)] = true
				}
			}
		}
	}
	sort.SliceStable(revs, func(i, j int) bool { return revs[i].Seq < revs[j].Seq })
	if len(revs) > limit {
		revs = revs[len(revs)-limit:]
	}
	return revs
}

func revisionKey(r Revision) string {
	return fmt.Sprintf("%s\x00%s\x00%d", r.Scope, r.Entity, r.Version)
}

// SearchRevisions filters revisions. A query naming both a scope and an entity
// searches that entity's full history (loading it from the store if needed);
// a broader query searches the recent window plus persisted recent history.
func (s *Space) SearchRevisions(q RevisionQuery) []Revision {
	if s == nil || s.revisions == nil {
		return nil
	}
	if q.Scope != "" && q.Entity != "" {
		if s.revisions.Count(q.Scope, q.Entity) == 0 && s.store != nil {
			_ = s.RevisionsFor(q.Scope, q.Entity)
		}
		if s.revisions.Trimmed(q.Scope, q.Entity) {
			// Older revisions are in the store: filter the complete history.
			return filterRevisions(s.RevisionsFor(q.Scope, q.Entity), q)
		}
		return s.revisions.Search(q)
	}
	if q.Scope == "" && q.Entity != "" && s.store != nil {
		// An entity query without a scope: make sure each scope's history for
		// this entity has been loaded from the store.
		for _, sc := range []string{RevScopeConcept, RevScopeFact, RevScopeEntity, RevScopeElement, RevScopeEnv} {
			if s.revisions.Count(sc, q.Entity) == 0 {
				_ = s.RevisionsFor(sc, q.Entity)
			}
		}
	}
	revs := s.revisions.Search(q)
	if s.store != nil && (q.Limit <= 0 || len(revs) < q.Limit) {
		// Merge persisted revisions (older than the in-memory window) that
		// match the query.
		if stored, err := s.store.LoadRecentRevisions(q.Since, 512); err == nil && len(stored) > 0 {
			seen := make(map[string]bool, len(revs))
			for _, r := range revs {
				seen[revisionKey(r)] = true
			}
			for _, r := range stored {
				if seen[revisionKey(r)] {
					continue
				}
				if revisionMatchesQuery(r, q) {
					revs = append(revs, r)
					seen[revisionKey(r)] = true
				}
			}
			sort.SliceStable(revs, func(i, j int) bool { return revs[i].Seq < revs[j].Seq })
			if q.Desc {
				for i, j := 0, len(revs)-1; i < j; i, j = i+1, j-1 {
					revs[i], revs[j] = revs[j], revs[i]
				}
			}
			if q.Limit > 0 && len(revs) > q.Limit {
				if q.Desc {
					revs = revs[:q.Limit]
				} else {
					revs = revs[len(revs)-q.Limit:]
				}
			}
		}
	}
	return revs
}

// filterRevisions applies a query to a list of revisions (oldest first).
func filterRevisions(revs []Revision, q RevisionQuery) []Revision {
	out := make([]Revision, 0, len(revs))
	for _, r := range revs {
		if revisionMatchesQuery(r, q) {
			out = append(out, r)
		}
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i].Seq < out[j].Seq })
	if q.Desc {
		for i, j := 0, len(out)-1; i < j; i, j = i+1, j-1 {
			out[i], out[j] = out[j], out[i]
		}
	}
	if q.Limit > 0 && len(out) > q.Limit {
		if q.Desc {
			out = out[:q.Limit]
		} else {
			out = out[len(out)-q.Limit:]
		}
	}
	return out
}

func revisionMatchesQuery(r Revision, q RevisionQuery) bool {
	if q.Scope != "" && r.Scope != q.Scope {
		return false
	}
	if q.Entity != "" && r.Entity != q.Entity {
		return false
	}
	if q.EntityPrefix != "" && !strings.HasPrefix(r.Entity, q.EntityPrefix) {
		return false
	}
	if q.Kind != "" && r.Kind != q.Kind {
		return false
	}
	if q.Cause != "" && r.Cause != q.Cause {
		return false
	}
	if q.Source != "" && r.Source != q.Source {
		return false
	}
	if !q.Since.IsZero() && r.At.Before(q.Since) {
		return false
	}
	if !q.Until.IsZero() && r.At.After(q.Until) {
		return false
	}
	if q.MinAnomaly > 0 && r.Anomaly < q.MinAnomaly {
		return false
	}
	if c := strings.ToLower(strings.TrimSpace(q.Contains)); c != "" && !revisionContains(&r, c) {
		return false
	}
	return true
}

// Anomalies returns the revisions whose anomaly (surprise) score is at least
// minScore, newest first.
func (s *Space) Anomalies(since time.Time, minScore float64, limit int) []Revision {
	if limit <= 0 {
		limit = 20
	}
	return s.SearchRevisions(RevisionQuery{Since: since, MinAnomaly: minScore, Desc: true, Limit: limit})
}

// ChangesSince summarizes what changed in the space since t, newest first:
// the revisions themselves plus a one-line description each.
func (s *Space) ChangesSince(t time.Time, limit int) []Revision {
	return s.RecentRevisions(t, limit)
}

// ---- Concept mutations with revisions --------------------------------------

// AddConcept inserts a new concept (or replaces an existing one) and records
// the creation / change as a revision. It is the versioned counterpart of
// Graph.AddConcept for runtime knowledge (the LLM path uses it).
func (s *Space) AddConcept(c *Concept, meta RevisionMeta) (*Concept, *Revision) {
	if s == nil || c == nil || c.ID == "" {
		return c, nil
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	old, existed := s.graph.Get(c.ID)
	var before map[string]any
	if existed {
		before = s.conceptSnapshotLocked(old)
	}
	added := s.graph.AddConcept(c)
	after := s.conceptSnapshotLocked(added)
	if !existed {
		r := meta.normalized()
		rev := s.revisions.Record(Revision{
			Scope: RevScopeConcept, Entity: added.ID, Kind: RevCreated,
			Cause: r.Cause, Source: r.Source, Reason: r.Reason, Confidence: r.Confidence,
			Snapshot: after, Data: cloneAnyMap(r.Data),
		})
		return added, rev
	}
	changes := diffStates(before, after)
	if len(changes) == 0 {
		return added, nil
	}
	if s.revisions.Count(RevScopeConcept, added.ID) == 0 {
		s.revisions.EnsureSnapshot(RevScopeConcept, added.ID, before, RevBaseline)
	}
	return added, s.revisions.Record(meta.toRevision(RevScopeConcept, added.ID, RevUpdated, changes))
}

// SetConceptAttribute sets (or, with value nil, removes) an attribute of a
// concept and records a revision with the old and new value. The concept is
// updated immediately, so the engine reasons with the new knowledge at once.
func (s *Space) SetConceptAttribute(conceptID, key string, value any, meta RevisionMeta) (*Revision, error) {
	if s == nil || s.graph == nil {
		return nil, fmt.Errorf("no concept space")
	}
	if key == "" {
		return nil, fmt.Errorf("empty attribute key")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	c, ok := s.graph.Get(conceptID)
	if !ok {
		return nil, fmt.Errorf("concept %q not found", conceptID)
	}
	old, existed := c.Attributes[key]
	if existed && value != nil && valuesEqual(old, value) {
		return nil, nil
	}
	if !existed && value == nil {
		return nil, nil
	}
	s.ensureConceptBaselineLocked(c)
	changes := []Change{{Field: "attributes." + key, New: value}}
	if existed {
		changes[0].Old = old
	}
	if c.Attributes == nil {
		c.Attributes = map[string]any{}
	}
	if value == nil {
		delete(c.Attributes, key)
	} else {
		c.Attributes[key] = value
	}
	return s.revisions.Record(meta.toRevision(RevScopeConcept, conceptID, RevAttribute, changes)), nil
}

// SetConceptField changes one core field of a concept ("name", "description",
// "kind", "prior", "falsePositive", "aliases", "probers", "salient",
// "taskable", "passive", "hidden") and records the change.
func (s *Space) SetConceptField(conceptID, field string, value any, meta RevisionMeta) (*Revision, error) {
	if s == nil || s.graph == nil {
		return nil, fmt.Errorf("no concept space")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	c, ok := s.graph.Get(conceptID)
	if !ok {
		return nil, fmt.Errorf("concept %q not found", conceptID)
	}
	var old any
	var apply func()
	switch field {
	case "name":
		v, ok := value.(string)
		if !ok {
			return nil, fmt.Errorf("name must be a string")
		}
		old = c.Name
		apply = func() { c.Name = v }
	case "description":
		v, ok := value.(string)
		if !ok {
			return nil, fmt.Errorf("description must be a string")
		}
		old = c.Description
		apply = func() { c.Description = v }
	case "kind":
		v, ok := value.(string)
		if !ok {
			return nil, fmt.Errorf("kind must be a string")
		}
		old = c.Kind
		apply = func() { c.Kind = v }
	case "prior":
		v, ok := toFloat(value)
		if !ok {
			return nil, fmt.Errorf("prior must be a number")
		}
		old = c.Prior
		apply = func() { c.Prior = v }
	case "falsePositive":
		v, ok := toFloat(value)
		if !ok {
			return nil, fmt.Errorf("falsePositive must be a number")
		}
		old = c.FalsePositive
		apply = func() { c.FalsePositive = v }
	case "aliases":
		v, ok := toStrings(value)
		if !ok {
			return nil, fmt.Errorf("aliases must be a list of strings")
		}
		old = append([]string(nil), c.Aliases...)
		apply = func() { c.Aliases = v }
	case "probers":
		v, ok := toStrings(value)
		if !ok {
			return nil, fmt.Errorf("probers must be a list of strings")
		}
		old = append([]string(nil), c.Probers...)
		apply = func() { c.Probers = v }
	case "salient":
		v, ok := value.(bool)
		if !ok {
			return nil, fmt.Errorf("salient must be a bool")
		}
		old = c.Salient
		apply = func() { c.Salient = v }
	case "taskable":
		v, ok := value.(bool)
		if !ok {
			return nil, fmt.Errorf("taskable must be a bool")
		}
		old = c.Taskable
		apply = func() { c.Taskable = v }
	case "passive":
		v, ok := value.(bool)
		if !ok {
			return nil, fmt.Errorf("passive must be a bool")
		}
		old = c.Passive
		apply = func() { c.Passive = v }
	case "hidden":
		v, ok := value.(bool)
		if !ok {
			return nil, fmt.Errorf("hidden must be a bool")
		}
		old = c.Hidden
		apply = func() { c.Hidden = v }
	default:
		return nil, fmt.Errorf("unknown concept field %q", field)
	}
	if valuesEqual(old, value) {
		return nil, nil
	}
	s.ensureConceptBaselineLocked(c)
	apply()
	changes := []Change{{Field: field, Old: old, New: value}}
	return s.revisions.Record(meta.toRevision(RevScopeConcept, conceptID, RevAttribute, changes)), nil
}

// SetEdgeProbability changes the probability of an edge and records a new
// revision of the source concept, with the reason/source metadata. The edge
// state stored in the change is the effective probability (including learned
// outcomes).
func (s *Space) SetEdgeProbability(edgeID string, p float64, meta RevisionMeta) (*Revision, error) {
	if s == nil || s.graph == nil {
		return nil, fmt.Errorf("no concept space")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	e, ok := s.graph.EdgeByID(edgeID)
	if !ok {
		return nil, fmt.Errorf("edge %q not found", edgeID)
	}
	oldP := s.edgeProb(e)
	newP := clamp01(p)
	if math.Abs(oldP-newP) < 1e-6 {
		return nil, nil
	}
	from, hasFrom := s.graph.Get(e.From)
	if hasFrom {
		s.ensureConceptBaselineLocked(from)
	}
	oldState := edgeStateValue(e, oldP)
	e.P = newP
	newState := edgeStateValue(e, s.edgeProb(e))
	changes := []Change{{Field: "edges." + e.ID, Old: oldState, New: newState}}
	return s.revisions.Record(meta.toRevision(RevScopeConcept, e.From, RevProbability, changes)), nil
}

// AddEdge adds a relation to the graph, recording it as a structural revision
// of the source concept. An edge that already exists is returned unchanged
// (with a nil revision).
func (s *Space) AddEdge(from, to, relation string, p float64, edgeMeta map[string]any, meta RevisionMeta) (*Edge, *Revision, error) {
	if s == nil || s.graph == nil {
		return nil, nil, fmt.Errorf("no concept space")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if _, ok := s.graph.Get(from); !ok {
		return nil, nil, fmt.Errorf("concept %q not found", from)
	}
	id := edgeIDFor(from, to, relation, edgeMeta)
	if existing, ok := s.graph.EdgeByID(id); ok {
		return existing, nil, nil
	}
	fromC, _ := s.graph.Get(from)
	s.ensureConceptBaselineLocked(fromC)
	e := s.graph.AddEdge(from, to, relation, p, edgeMeta)
	changes := []Change{{Field: "edges." + e.ID, New: edgeStateValue(e, s.edgeProb(e))}}
	return e, s.revisions.Record(meta.toRevision(RevScopeConcept, from, RevStructural, changes)), nil
}

// RemoveEdge removes the edges from→to of a relation (all scope variants) and
// records their removal as a structural revision of the source concept.
func (s *Space) RemoveEdge(from, to, relation string, meta RevisionMeta) (int, *Revision, error) {
	if s == nil || s.graph == nil {
		return 0, nil, fmt.Errorf("no concept space")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	fromC, ok := s.graph.Get(from)
	if !ok {
		return 0, nil, fmt.Errorf("concept %q not found", from)
	}
	var removed []*Edge
	for _, e := range s.graph.out[from] {
		if e.To == to && e.Relation == relation {
			removed = append(removed, e)
		}
	}
	if len(removed) == 0 {
		return 0, nil, nil
	}
	s.ensureConceptBaselineLocked(fromC)
	changes := make([]Change, 0, len(removed))
	for _, e := range removed {
		changes = append(changes, Change{Field: "edges." + e.ID, Old: edgeStateValue(e, s.edgeProb(e)), New: nil})
	}
	s.graph.RemoveEdge(from, to, relation)
	return len(removed), s.revisions.Record(meta.toRevision(RevScopeConcept, from, RevStructural, changes)), nil
}

// LearnConceptStructure compares the elements actually observed on a concept
// instance (the ids of its parts, e.g. the buttons seen on a calculator's
// number pad) with the elements the concept space expects. Every expected
// element that is missing loses probability, and its expected probability
// becomes the anomaly score of the new revision: a calculator that ships
// without its 5 key, which had probability 0.9, produces a revision with
// anomaly 0.9 and metadata naming the missing part and its expected
// probability. A structure that matches expectations records nothing.
func (s *Space) LearnConceptStructure(conceptID string, observed []string, meta RevisionMeta) (*Revision, error) {
	if s == nil || s.graph == nil {
		return nil, fmt.Errorf("no concept space")
	}
	if len(observed) == 0 {
		return nil, nil
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	c, ok := s.graph.Get(conceptID)
	if !ok {
		return nil, fmt.Errorf("concept %q not found", conceptID)
	}
	seen := make(map[string]bool, len(observed))
	for _, id := range observed {
		seen[id] = true
	}
	expectedRel := map[string]bool{RelHasPart: true, RelRequires: true, RelIsA: true}
	type expected struct {
		edge *Edge
		p    float64
	}
	var missing []expected
	for _, e := range s.graph.out[conceptID] {
		if !expectedRel[e.Relation] || !s.graph.applies(e) {
			continue
		}
		p := s.edgeProb(e)
		if p < 0.5 || seen[e.To] {
			continue
		}
		missing = append(missing, expected{edge: e, p: p})
	}
	if len(missing) == 0 {
		return nil, nil
	}
	// The baseline must hold the state before this structural change.
	s.ensureConceptBaselineLocked(c)
	changes := make([]Change, 0, len(missing))
	missingIDs := make([]string, 0, len(missing))
	expectedP := make(map[string]float64, len(missing))
	anomaly := 0.0
	for _, m := range missing {
		oldState := edgeStateValue(m.edge, m.p)
		// A new version that lacks an expected part: its probability drops
		// sharply (the part is still possible in other versions, so not zero).
		newP := round(clamp(m.p*0.35, 0.05, 0.95), 3)
		m.edge.P = newP
		newState := edgeStateValue(m.edge, newP)
		changes = append(changes, Change{Field: "edges." + m.edge.ID, Old: oldState, New: newState})
		missingIDs = append(missingIDs, m.edge.To)
		expectedP[m.edge.To] = m.p
		anomaly = 1 - (1-anomaly)*(1-m.p)
	}
	meta = meta.normalized()
	if meta.Anomaly > anomaly {
		anomaly = meta.Anomaly
	}
	data := cloneAnyMap(meta.Data)
	if data == nil {
		data = map[string]any{}
	}
	data["observed"] = append([]string(nil), observed...)
	data["missing"] = missingIDs
	data["expectedProbabilities"] = expectedP
	if _, ok := data["version"]; !ok && meta.Reason != "" {
		data["note"] = meta.Reason
	}
	rev := Revision{
		Scope: RevScopeConcept, Entity: conceptID, Kind: RevAnomaly,
		Cause: meta.Cause, Source: meta.Source, Reason: meta.Reason,
		Confidence: meta.Confidence, Anomaly: clamp01(anomaly),
		Changes: changes, Data: data,
	}
	return s.revisions.Record(rev), nil
}

// RevertConcept restores a concept's attributes and outgoing edges to the
// state it had at the given version. The revert is itself recorded as a new
// revision (kind "reverted"), so no history is lost: the engine can always go
// forward again or inspect what it rolled back.
func (s *Space) RevertConcept(conceptID string, version int64, meta RevisionMeta) (*Revision, error) {
	if s == nil || s.graph == nil {
		return nil, fmt.Errorf("no concept space")
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.revisions.Count(RevScopeConcept, conceptID) == 0 && s.store != nil {
		if revs, err := s.store.LoadRevisions(RevScopeConcept, conceptID, 0); err == nil && len(revs) > 0 {
			s.revisions.Restore(revs)
		}
	}
	target, ok := s.revisions.StateAtVersion(RevScopeConcept, conceptID, version)
	if !ok {
		return nil, fmt.Errorf("concept %q has no version %d", conceptID, version)
	}
	c, ok := s.graph.Get(conceptID)
	if !ok {
		return nil, fmt.Errorf("concept %q not found", conceptID)
	}
	before := s.conceptSnapshotLocked(c)
	s.ensureConceptBaselineLocked(c)
	applyConceptStateLocked(s.graph, c, target)
	after := s.conceptSnapshotLocked(c)
	changes := diffStates(before, after)
	if len(changes) == 0 {
		return nil, nil
	}
	m := meta.normalized()
	data := cloneAnyMap(m.Data)
	if data == nil {
		data = map[string]any{}
	}
	data["revertedToVersion"] = version
	rev := Revision{
		Scope: RevScopeConcept, Entity: conceptID, Kind: RevReverted,
		Cause: m.Cause, Source: m.Source, Reason: m.Reason,
		Confidence: m.Confidence, Anomaly: m.Anomaly,
		Changes: changes, Data: data,
	}
	return s.revisions.Record(rev), nil
}

// applyConceptStateLocked applies a replayed concept state map (core fields,
// "attributes.*" and "edges.*") back onto the live concept and graph.
func applyConceptStateLocked(g *Graph, c *Concept, state map[string]any) {
	if v, ok := state["name"].(string); ok {
		c.Name = v
	}
	if v, ok := state["description"].(string); ok {
		c.Description = v
	}
	if v, ok := state["kind"].(string); ok {
		c.Kind = v
	}
	if v, ok := toFloat(state["prior"]); ok {
		c.Prior = v
	}
	if v, ok := toFloat(state["falsePositive"]); ok {
		c.FalsePositive = v
	}
	if v, ok := toStrings(state["aliases"]); ok {
		c.Aliases = v
	}
	if v, ok := toStrings(state["probers"]); ok {
		c.Probers = v
	}
	if v, ok := state["salient"].(bool); ok {
		c.Salient = v
	}
	if v, ok := state["taskable"].(bool); ok {
		c.Taskable = v
	}
	if v, ok := state["passive"].(bool); ok {
		c.Passive = v
	}
	if v, ok := state["hidden"].(bool); ok {
		c.Hidden = v
	}
	// Attributes: the target state lists them as "attributes.<key>".
	attrs := map[string]any{}
	for k, v := range state {
		if strings.HasPrefix(k, "attributes.") {
			attrs[strings.TrimPrefix(k, "attributes.")] = v
		}
	}
	if len(attrs) == 0 {
		c.Attributes = nil
	} else {
		c.Attributes = attrs
	}
	// Outgoing edges: update existing ones, re-add ones that were removed and
	// drop ones added after the target version.
	current := map[string]*Edge{}
	for _, e := range g.out[c.ID] {
		current[e.ID] = e
	}
	for key, raw := range state {
		if !strings.HasPrefix(key, "edges.") {
			continue
		}
		id := strings.TrimPrefix(key, "edges.")
		em, ok := raw.(map[string]any)
		if !ok {
			continue
		}
		to, _ := em["to"].(string)
		relation, _ := em["relation"].(string)
		p, _ := toFloat(em["p"])
		optional, _ := em["optional"].(bool)
		meta, _ := em["meta"].(map[string]any)
		if e, ok := current[id]; ok {
			e.P = p
			e.Optional = optional
			e.Meta = meta
			delete(current, id)
			continue
		}
		e := g.AddEdge(c.ID, to, relation, p, meta)
		e.Optional = optional
		delete(current, id)
	}
	for _, e := range current {
		g.removeEdgeByID(e.ID)
	}
}

// applyConceptRevisionsOnLoad replays the persisted revisions of concepts onto
// the freshly seeded graph, so knowledge learned in an earlier run (attributes,
// probability changes, added/removed relations, concepts added by the LLM) is
// back after a restart while newly seeded relations from the code are kept.
func (s *Space) applyConceptRevisionsOnLoad() {
	if s == nil || s.revisions == nil {
		return
	}
	s.mu.Lock()
	defer s.mu.Unlock()
	for _, id := range s.revisions.Entities(RevScopeConcept) {
		revs := s.revisions.List(RevScopeConcept, id)
		if len(revs) == 0 {
			continue
		}
		c, exists := s.graph.Get(id)
		if !exists {
			// A concept learned in an earlier run (not seeded by code): rebuild
			// it from its replayed state.
			last := revs[len(revs)-1]
			state, ok := s.revisions.StateAtVersion(RevScopeConcept, id, last.Version)
			if !ok || len(state) == 0 {
				continue
			}
			c = &Concept{ID: id}
			s.graph.AddConcept(c)
			applyConceptStateLocked(s.graph, c, state)
			continue
		}
		for _, r := range revs {
			if r.Kind == RevBaseline || (r.Kind == RevCreated && r.Version == 1) {
				continue // the freshly seeded concept already is the baseline
			}
			for _, ch := range r.Changes {
				applyConceptChangeLocked(s.graph, c, ch)
			}
		}
	}
}

// applyConceptChangeLocked applies one recorded field change to a live
// concept (attributes, core fields and outgoing edges).
func applyConceptChangeLocked(g *Graph, c *Concept, ch Change) {
	switch ch.Field {
	case "name":
		if v, ok := ch.New.(string); ok {
			c.Name = v
		}
	case "description":
		if v, ok := ch.New.(string); ok {
			c.Description = v
		}
	case "kind":
		if v, ok := ch.New.(string); ok {
			c.Kind = v
		}
	case "prior":
		if v, ok := toFloat(ch.New); ok {
			c.Prior = v
		}
	case "falsePositive":
		if v, ok := toFloat(ch.New); ok {
			c.FalsePositive = v
		}
	case "aliases":
		if v, ok := toStrings(ch.New); ok {
			c.Aliases = v
		}
	case "probers":
		if v, ok := toStrings(ch.New); ok {
			c.Probers = v
		}
	case "salient":
		if v, ok := ch.New.(bool); ok {
			c.Salient = v
		}
	case "taskable":
		if v, ok := ch.New.(bool); ok {
			c.Taskable = v
		}
	case "passive":
		if v, ok := ch.New.(bool); ok {
			c.Passive = v
		}
	case "hidden":
		if v, ok := ch.New.(bool); ok {
			c.Hidden = v
		}
	default:
		if strings.HasPrefix(ch.Field, "attributes.") {
			key := strings.TrimPrefix(ch.Field, "attributes.")
			if ch.New == nil {
				delete(c.Attributes, key)
			} else {
				if c.Attributes == nil {
					c.Attributes = map[string]any{}
				}
				c.Attributes[key] = ch.New
			}
			return
		}
		if strings.HasPrefix(ch.Field, "edges.") {
			id := strings.TrimPrefix(ch.Field, "edges.")
			if ch.New == nil {
				g.removeEdgeByID(id)
				return
			}
			em, ok := ch.New.(map[string]any)
			if !ok {
				return
			}
			to, _ := em["to"].(string)
			rel, _ := em["relation"].(string)
			p, _ := toFloat(em["p"])
			optional, _ := em["optional"].(bool)
			meta, _ := em["meta"].(map[string]any)
			if e, ok := g.EdgeByID(id); ok {
				e.P = p
				e.Optional = optional
				e.Meta = meta
				return
			}
			e := g.AddEdge(c.ID, to, rel, p, meta)
			e.Optional = optional
		}
	}
}

// ---- snapshots and helpers --------------------------------------------------

// edgeStateValue is the compact representation of an edge in a concept's
// state and in structural revisions.
func edgeStateValue(e *Edge, p float64) map[string]any {
	m := map[string]any{
		"from": e.From, "to": e.To, "relation": e.Relation,
		"p": round(p, 6), "optional": e.Optional,
	}
	if len(e.Meta) > 0 {
		m["meta"] = cloneAnyMap(e.Meta)
	}
	return m
}

// conceptSnapshotLocked returns the flat state of a concept: core fields,
// attributes as "attributes.<key>" and outgoing edges as "edges.<edge id>".
func (s *Space) conceptSnapshotLocked(c *Concept) map[string]any {
	if c == nil {
		return nil
	}
	m := map[string]any{
		"name": c.Name, "description": c.Description, "kind": c.Kind,
		"prior": c.Prior, "falsePositive": c.FalsePositive,
		"salient": c.Salient, "taskable": c.Taskable, "passive": c.Passive, "hidden": c.Hidden,
	}
	if len(c.Aliases) > 0 {
		m["aliases"] = append([]string(nil), c.Aliases...)
	}
	if len(c.Probers) > 0 {
		m["probers"] = append([]string(nil), c.Probers...)
	}
	for k, v := range c.Attributes {
		m["attributes."+k] = v
	}
	for _, e := range s.graph.out[c.ID] {
		m["edges."+e.ID] = edgeStateValue(e, s.edgeProb(e))
	}
	return m
}

func toFloat(v any) (float64, bool) {
	switch n := v.(type) {
	case float64:
		return n, true
	case float32:
		return float64(n), true
	case int:
		return float64(n), true
	case int8:
		return float64(n), true
	case int16:
		return float64(n), true
	case int32:
		return float64(n), true
	case int64:
		return float64(n), true
	case uint:
		return float64(n), true
	case uint8:
		return float64(n), true
	case uint16:
		return float64(n), true
	case uint32:
		return float64(n), true
	case uint64:
		return float64(n), true
	}
	return 0, false
}

func toStrings(v any) ([]string, bool) {
	switch x := v.(type) {
	case []string:
		return append([]string(nil), x...), true
	case []any:
		out := make([]string, 0, len(x))
		for _, it := range x {
			s, ok := it.(string)
			if !ok {
				return nil, false
			}
			out = append(out, s)
		}
		return out, true
	}
	return nil, false
}

func valuesEqual(a, b any) bool {
	if a == nil || b == nil {
		return a == nil && b == nil
	}
	if fa, ok := toFloat(a); ok {
		if fb, ok := toFloat(b); ok {
			return fa == fb
		}
	}
	return reflect.DeepEqual(a, b)
}
