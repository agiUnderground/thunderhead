package conceptspace

import (
	"fmt"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
)

// What kind of thing a revision belongs to. A concept's history covers the
// concept itself and its elements (attributes and outgoing relations); working
// memory keeps the history of its facts, tracked entities and semantic
// elements.
const (
	RevScopeConcept = "concept"
	RevScopeFact    = "fact"
	RevScopeEntity  = "entity"
	RevScopeElement = "element"
	RevScopeEnv     = "env"
)

// Revision kinds.
const (
	RevBaseline    = "baseline"    // first recorded state of an entity (before its first change)
	RevCreated     = "created"     // the entity came into existence
	RevUpdated     = "updated"     // a generic update
	RevAttribute   = "attribute"   // an attribute of a concept changed
	RevStructural  = "structural"  // an edge / part of a concept was added or removed
	RevProbability = "probability" // the probability of an edge changed (learned)
	RevAnomaly     = "anomaly"     // an observed structure contradicted what was expected
	RevValue       = "value"       // a fact / element value changed
	RevState       = "state"       // a tracked entity changed position or state
	RevReverted    = "reverted"    // the entity was restored to an earlier version
	RevRemoved     = "removed"     // the entity was dropped
)

// Change is one field-level difference between two revisions. Old is nil when
// the field did not exist before, New is nil when it was removed.
type Change struct {
	Field string `json:"field"`
	Old   any    `json:"old,omitempty"`
	New   any    `json:"new,omitempty"`
}

// Revision is an immutable, numbered version of one concept or concept
// element. Versions of one entity start at 1 and increase monotonically, so
// the latest state is always the highest version and the history can be
// traversed by version or by time.
type Revision struct {
	Seq        int64          `json:"seq"`              // globally increasing order
	Scope      string         `json:"scope"`            // concept | fact | entity | element | env
	Entity     string         `json:"entity"`           // concept id, fact key, element key, entity id…
	Version    int64          `json:"version"`          // per-entity version, 1, 2, 3…
	At         time.Time      `json:"at"`               // when the change was learned
	Kind       string         `json:"kind"`             // baseline | created | updated | attribute | structural | probability | anomaly | value | state | reverted | removed
	Cause      string         `json:"cause,omitempty"`  // learned | observed | action | user | llm | reverted…
	Source     string         `json:"source,omitempty"` // website | screen | command | probe | graph…
	Reason     string         `json:"reason,omitempty"` // short explanation
	Confidence float64        `json:"confidence,omitempty"`
	Anomaly    float64        `json:"anomaly,omitempty"`  // 0..1: how surprising this change was
	Changes    []Change       `json:"changes,omitempty"`  // field-level delta (compact)
	Snapshot   map[string]any `json:"snapshot,omitempty"` // full state (baseline / periodic checkpoint)
	Data       map[string]any `json:"data,omitempty"`     // extra metadata (version label, expected elements, …)
}

// Summary renders the revision in one line, for logs, answers and the UI.
func (r Revision) Summary() string {
	var b strings.Builder
	b.WriteString(r.Scope)
	b.WriteByte(' ')
	b.WriteString(r.Entity)
	if r.Kind != "" {
		fmt.Fprintf(&b, " [%s v%d]", r.Kind, r.Version)
	}
	if len(r.Changes) > 0 {
		b.WriteString(": ")
		for i, c := range r.Changes {
			if i > 0 {
				b.WriteString("; ")
			}
			switch {
			case c.Old == nil && c.New != nil:
				fmt.Fprintf(&b, "%s=%s", c.Field, shortValue(c.New))
			case c.Old != nil && c.New == nil:
				fmt.Fprintf(&b, "%s: %s → (removed)", c.Field, shortValue(c.Old))
			default:
				fmt.Fprintf(&b, "%s: %s → %s", c.Field, shortValue(c.Old), shortValue(c.New))
			}
		}
	}
	if r.Anomaly > 0 {
		fmt.Fprintf(&b, " (anomaly %.2f)", r.Anomaly)
	}
	if r.Cause != "" {
		fmt.Fprintf(&b, " [%s", r.Cause)
		if r.Source != "" && r.Source != r.Cause {
			fmt.Fprintf(&b, " via %s", r.Source)
		}
		b.WriteByte(']')
	}
	return b.String()
}

// DescribeRevision renders a revision with the time it was recorded, for
// answers that traverse history ("what changed?").
func DescribeRevision(r Revision) string {
	if r.At.IsZero() {
		return r.Summary()
	}
	return r.Summary() + " at " + r.At.Format("15:04:05")
}

func shortValue(v any) string {
	if v == nil {
		return "nil"
	}
	s := fmt.Sprint(v)
	if len(s) > 72 {
		s = s[:69] + "…"
	}
	return s
}

// RevisionQuery filters a revision search. Zero fields match everything.
type RevisionQuery struct {
	Scope        string
	Entity       string
	EntityPrefix string
	Kind         string
	Cause        string
	Source       string
	Since        time.Time
	Until        time.Time
	MinAnomaly   float64
	Contains     string // case-insensitive substring over entity/reason/changes/data
	Limit        int    // 0 = all
	Desc         bool   // newest first
}

// RevisionStats is a compact summary of the revision log.
type RevisionStats struct {
	Entities  int   `json:"entities"`
	Revisions int64 `json:"revisions"`
	InMemory  int   `json:"inMemory"`
	Anomalies int   `json:"anomalies"`
	Unflushed int   `json:"unflushed"`
}

// entityHistory is the in-memory history of one entity. Revisions are kept
// ascending by Version. When the entity grows past the cap the oldest
// non-baseline revisions are dropped from memory (they stay in the store);
// the baseline snapshot is always kept so state can be reconstructed.
type entityHistory struct {
	scope    string
	entity   string
	revs     []*Revision
	total    int64 // highest version ever assigned (may exceed len(revs))
	lastHash uint64
	loaded   bool // history was loaded from the store (or no store is attached)
}

func (h *entityHistory) latest() *Revision {
	if len(h.revs) == 0 {
		return nil
	}
	return h.revs[len(h.revs)-1]
}

// RevisionLog is the append-only version ledger shared by the concept graph
// and the working memory. Recording is O(1) (one lock, one append, a small
// fingerprint); the latest revision of an entity is O(1); lookups by version
// are O(log n); lookups by time and full state replay are O(n) over the
// (bounded) in-memory window.
//
// Identical consecutive revisions are dropped, and RecordCoalesced merges
// rapid updates of the same kind (a window being dragged, a noisy statistic)
// into one revision instead of flooding the history.
type RevisionLog struct {
	mu            sync.RWMutex
	clock         func() time.Time
	histories     map[string]*entityHistory
	recent        []*Revision // ring of the most recent revisions (all entities)
	recentNext    int
	seq           int64
	flushedSeq    int64
	maxPerEntity  int
	recentCap     int
	snapshotEvery int64
	dirty         []*Revision
}

// NewRevisionLog creates an empty revision log with bounded memory.
func NewRevisionLog() *RevisionLog {
	return &RevisionLog{
		clock:         time.Now,
		histories:     map[string]*entityHistory{},
		maxPerEntity:  96,
		recentCap:     4096,
		snapshotEvery: 24,
	}
}

// SetClock overrides the time source (tests).
func (l *RevisionLog) SetClock(fn func() time.Time) {
	if l == nil || fn == nil {
		return
	}
	l.mu.Lock()
	l.clock = fn
	l.mu.Unlock()
}

// SetLimits bounds the per-entity history and the recent-revision ring.
func (l *RevisionLog) SetLimits(maxPerEntity, recentCap int) {
	if l == nil {
		return
	}
	l.mu.Lock()
	if maxPerEntity > 0 {
		l.maxPerEntity = maxPerEntity
	}
	if recentCap > 0 {
		l.recentCap = recentCap
	}
	l.mu.Unlock()
}

func (l *RevisionLog) now() time.Time {
	if l.clock != nil {
		return l.clock()
	}
	return time.Now()
}

func historyKey(scope, entity string) string { return scope + "\x00" + entity }

// Record appends a new version of an entity. It returns nil when the
// revision carries no change or is identical to the entity's latest revision.
func (l *RevisionLog) Record(rev Revision) *Revision {
	return l.record(rev, 0)
}

// RecordCoalesced is Record, except that an update of the same entity and
// kind younger than window is merged into the latest (not yet persisted)
// revision. A dragged window or a statistic converging produces one revision,
// not hundreds.
func (l *RevisionLog) RecordCoalesced(rev Revision, window time.Duration) *Revision {
	return l.record(rev, window)
}

func (l *RevisionLog) record(rev Revision, coalesce time.Duration) *Revision {
	if l == nil || rev.Scope == "" || rev.Entity == "" {
		return nil
	}
	if len(rev.Changes) == 0 && len(rev.Snapshot) == 0 && len(rev.Data) == 0 && rev.Anomaly == 0 && rev.Reason == "" {
		return nil
	}
	if rev.Kind == "" {
		rev.Kind = RevUpdated
	}
	rev.Confidence = clamp01(rev.Confidence)
	if rev.Anomaly < 0 {
		rev.Anomaly = 0
	} else if rev.Anomaly > 1 {
		rev.Anomaly = 1
	}
	if rev.At.IsZero() {
		rev.At = l.now()
	}
	fp := revisionFingerprint(rev)
	key := historyKey(rev.Scope, rev.Entity)

	l.mu.Lock()
	defer l.mu.Unlock()
	h := l.histories[key]
	if h == nil {
		h = &entityHistory{scope: rev.Scope, entity: rev.Entity}
		l.histories[key] = h
	}
	if h.total > 0 {
		last := h.latest()
		if coalesce > 0 && last.Kind == rev.Kind && last.Seq > l.flushedSeq &&
			!rev.At.Before(last.At) && rev.At.Sub(last.At) <= coalesce {
			mergeRevision(last, rev)
			h.lastHash = revisionFingerprint(*last)
			cp := cloneRevision(*last)
			return &cp
		}
		if h.lastHash == fp {
			return nil
		}
	}
	l.seq++
	rev.Seq = l.seq
	h.total++
	rev.Version = h.total
	rp := &rev
	h.revs = append(h.revs, rp)
	h.lastHash = fp
	l.trimEntityLocked(h)
	l.appendRecentLocked(rp)
	l.dirty = append(l.dirty, rp)
	cp := cloneRevision(*rp)
	return &cp
}

// EnsureSnapshot records the full state of an entity as its baseline when it
// has no revision yet, so later changes can be replayed and compared.
func (l *RevisionLog) EnsureSnapshot(scope, entity string, snapshot map[string]any, kind string) *Revision {
	if l == nil || len(snapshot) == 0 || scope == "" || entity == "" {
		return nil
	}
	l.mu.RLock()
	h := l.histories[historyKey(scope, entity)]
	has := h != nil && h.total > 0
	l.mu.RUnlock()
	if has {
		return nil
	}
	if kind == "" {
		kind = RevBaseline
	}
	return l.Record(Revision{
		Scope: scope, Entity: entity, Kind: kind,
		Cause: "baseline", Source: "state", Confidence: 1,
		Snapshot: cloneAnyMap(snapshot),
	})
}

func (l *RevisionLog) appendRecentLocked(rp *Revision) {
	if l.recentCap <= 0 {
		return
	}
	if len(l.recent) < l.recentCap {
		l.recent = append(l.recent, rp)
		return
	}
	l.recent[l.recentNext] = rp
	l.recentNext = (l.recentNext + 1) % l.recentCap
}

func (l *RevisionLog) eachRecentLocked(fn func(*Revision)) {
	if len(l.recent) < l.recentCap {
		for _, r := range l.recent {
			if r != nil {
				fn(r)
			}
		}
		return
	}
	for i := 0; i < l.recentCap; i++ {
		if r := l.recent[(l.recentNext+i)%l.recentCap]; r != nil {
			fn(r)
		}
	}
}

// trimEntityLocked bounds the in-memory history of one entity in place,
// always keeping a baseline snapshot at the front when there is one.
func (l *RevisionLog) trimEntityLocked(h *entityHistory) {
	if l.maxPerEntity <= 0 || len(h.revs) <= l.maxPerEntity {
		return
	}
	first := h.revs[0]
	keepFirst := first.Snapshot != nil || first.Kind == RevBaseline || first.Kind == RevCreated
	keep := l.maxPerEntity
	if keepFirst {
		keep--
	}
	if keep < 1 {
		keep = 1
	}
	start := len(h.revs) - keep
	if keepFirst && l.maxPerEntity == 1 {
		for i := 1; i < len(h.revs); i++ {
			h.revs[i] = nil
		}
		h.revs = h.revs[:1]
		return
	}
	if keepFirst {
		n := copy(h.revs[1:], h.revs[start:])
		for i := n + 1; i < len(h.revs); i++ {
			h.revs[i] = nil
		}
		h.revs = h.revs[:n+1]
		return
	}
	n := copy(h.revs, h.revs[start:])
	for i := n; i < len(h.revs); i++ {
		h.revs[i] = nil
	}
	h.revs = h.revs[:n]
}

// Restore loads persisted revisions into the log without marking them dirty.
func (l *RevisionLog) Restore(revs []Revision) {
	if l == nil || len(revs) == 0 {
		return
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	for i := range revs {
		rev := revs[i]
		if rev.Scope == "" || rev.Entity == "" || rev.Version <= 0 {
			continue
		}
		key := historyKey(rev.Scope, rev.Entity)
		h := l.histories[key]
		if h == nil {
			h = &entityHistory{scope: rev.Scope, entity: rev.Entity, loaded: true}
			l.histories[key] = h
		}
		rp := &rev
		if len(h.revs) == 0 || rev.Version > h.revs[len(h.revs)-1].Version {
			h.revs = append(h.revs, rp)
		} else {
			idx := sort.Search(len(h.revs), func(j int) bool { return h.revs[j].Version >= rev.Version })
			if idx < len(h.revs) && h.revs[idx].Version == rev.Version {
				continue
			}
			h.revs = insertRevision(h.revs, idx, rp)
		}
		if rev.Version > h.total {
			h.total = rev.Version
		}
		h.loaded = true
		if last := h.latest(); last != nil {
			h.lastHash = revisionFingerprint(*last)
		}
		if rev.Seq > l.seq {
			l.seq = rev.Seq
		}
		if rev.Seq > l.flushedSeq {
			l.flushedSeq = rev.Seq
		}
		l.trimEntityLocked(h)
		l.appendRecentLocked(rp)
	}
}

func insertRevision(revs []*Revision, idx int, r *Revision) []*Revision {
	revs = append(revs, nil)
	copy(revs[idx+1:], revs[idx:])
	revs[idx] = r
	return revs
}

// DrainDirty returns the revisions recorded since the last drain (persisted
// by the store on the next flush) and marks them persisted for coalescing.
func (l *RevisionLog) DrainDirty() []Revision {
	if l == nil {
		return nil
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	if len(l.dirty) == 0 {
		return nil
	}
	out := make([]Revision, 0, len(l.dirty))
	for _, rp := range l.dirty {
		out = append(out, cloneRevision(*rp))
		if rp.Seq > l.flushedSeq {
			l.flushedSeq = rp.Seq
		}
	}
	l.dirty = nil
	return out
}

// Pending returns how many revisions are waiting to be persisted.
func (l *RevisionLog) Pending() int {
	if l == nil {
		return 0
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	return len(l.dirty)
}

// Entities lists the entity ids of one scope present in the in-memory log,
// sorted.
func (l *RevisionLog) Entities(scope string) []string {
	if l == nil {
		return nil
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	var out []string
	for _, h := range l.histories {
		if h.scope == scope && len(h.revs) > 0 {
			out = append(out, h.entity)
		}
	}
	sort.Strings(out)
	return out
}

// LatestSnapshots returns, for every entity of a scope, its newest revision
// that carries a full snapshot (used to restore runtime-created concepts).
func (l *RevisionLog) LatestSnapshots(scope string) []Revision {
	if l == nil {
		return nil
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	var out []Revision
	for _, h := range l.histories {
		if h.scope != scope {
			continue
		}
		for i := len(h.revs) - 1; i >= 0; i-- {
			if h.revs[i].Snapshot != nil {
				out = append(out, cloneRevision(*h.revs[i]))
				break
			}
		}
	}
	return out
}

// Count returns the number of versions an entity has (including ones dropped
// from the in-memory window).
func (l *RevisionLog) Count(scope, entity string) int64 {
	if l == nil {
		return 0
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	h := l.histories[historyKey(scope, entity)]
	if h == nil {
		return 0
	}
	return h.total
}

// Trimmed reports whether older revisions of an entity were dropped from the
// in-memory window (they remain in the store and are loaded on demand).
func (l *RevisionLog) Trimmed(scope, entity string) bool {
	if l == nil {
		return false
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	h := l.histories[historyKey(scope, entity)]
	return h != nil && int64(len(h.revs)) < h.total
}

// Latest returns the newest revision of an entity in O(1).
func (l *RevisionLog) Latest(scope, entity string) (Revision, bool) {
	if l == nil {
		return Revision{}, false
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	h := l.histories[historyKey(scope, entity)]
	if h == nil {
		return Revision{}, false
	}
	last := h.latest()
	if last == nil {
		return Revision{}, false
	}
	return cloneRevision(*last), true
}

// List returns all in-memory revisions of an entity, oldest first.
func (l *RevisionLog) List(scope, entity string) []Revision {
	if l == nil {
		return nil
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	h := l.histories[historyKey(scope, entity)]
	if h == nil || len(h.revs) == 0 {
		return nil
	}
	out := make([]Revision, len(h.revs))
	for i, rp := range h.revs {
		out[i] = cloneRevision(*rp)
	}
	return out
}

// ListDesc returns all in-memory revisions of an entity, newest first.
func (l *RevisionLog) ListDesc(scope, entity string) []Revision {
	out := l.List(scope, entity)
	for i, j := 0, len(out)-1; i < j; i, j = i+1, j-1 {
		out[i], out[j] = out[j], out[i]
	}
	return out
}

// AtVersion returns a specific version of an entity.
func (l *RevisionLog) AtVersion(scope, entity string, version int64) (Revision, bool) {
	if l == nil {
		return Revision{}, false
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	h := l.histories[historyKey(scope, entity)]
	if h == nil || len(h.revs) == 0 {
		return Revision{}, false
	}
	idx := sort.Search(len(h.revs), func(i int) bool { return h.revs[i].Version >= version })
	if idx >= len(h.revs) || h.revs[idx].Version != version {
		return Revision{}, false
	}
	return cloneRevision(*h.revs[idx]), true
}

// At returns the latest revision at or before t.
func (l *RevisionLog) At(scope, entity string, t time.Time) (Revision, bool) {
	if l == nil {
		return Revision{}, false
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	h := l.histories[historyKey(scope, entity)]
	if h == nil {
		return Revision{}, false
	}
	rp := revisionAtLocked(h, t)
	if rp == nil {
		return Revision{}, false
	}
	return cloneRevision(*rp), true
}

// revisionAtLocked scans newest-to-oldest: histories are short (bounded),
// and this stays correct even if the clock stepped backwards.
func revisionAtLocked(h *entityHistory, t time.Time) *Revision {
	for i := len(h.revs) - 1; i >= 0; i-- {
		if !h.revs[i].At.After(t) {
			return h.revs[i]
		}
	}
	return nil
}

// Between returns the revisions of an entity in the time range [from, to].
func (l *RevisionLog) Between(scope, entity string, from, to time.Time) []Revision {
	if l == nil {
		return nil
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	h := l.histories[historyKey(scope, entity)]
	if h == nil {
		return nil
	}
	var out []Revision
	for _, rp := range h.revs {
		if (from.IsZero() || !rp.At.Before(from)) && (to.IsZero() || !rp.At.After(to)) {
			out = append(out, cloneRevision(*rp))
		}
	}
	return out
}

// Recent returns revisions (of any entity) at or after since, oldest first,
// capped to the most recent limit (0 = all in the recent window).
func (l *RevisionLog) Recent(since time.Time, limit int) []Revision {
	if l == nil {
		return nil
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	out := make([]Revision, 0, 32)
	l.eachRecentLocked(func(rp *Revision) {
		if since.IsZero() || !rp.At.Before(since) {
			out = append(out, cloneRevision(*rp))
		}
	})
	if limit > 0 && len(out) > limit {
		out = out[len(out)-limit:]
	}
	return out
}

// Search filters revisions. With a specific scope and entity only that
// entity's in-memory history is scanned; otherwise the recent-revision ring
// (all entities) is scanned for the requested time window.
func (l *RevisionLog) Search(q RevisionQuery) []Revision {
	if l == nil {
		return nil
	}
	contains := strings.ToLower(strings.TrimSpace(q.Contains))
	match := func(rp *Revision) bool {
		if q.Scope != "" && rp.Scope != q.Scope {
			return false
		}
		if q.Entity != "" && rp.Entity != q.Entity {
			return false
		}
		if q.EntityPrefix != "" && !strings.HasPrefix(rp.Entity, q.EntityPrefix) {
			return false
		}
		if q.Kind != "" && rp.Kind != q.Kind {
			return false
		}
		if q.Cause != "" && rp.Cause != q.Cause {
			return false
		}
		if q.Source != "" && rp.Source != q.Source {
			return false
		}
		if !q.Since.IsZero() && rp.At.Before(q.Since) {
			return false
		}
		if !q.Until.IsZero() && rp.At.After(q.Until) {
			return false
		}
		if q.MinAnomaly > 0 && rp.Anomaly < q.MinAnomaly {
			return false
		}
		if contains != "" && !revisionContains(rp, contains) {
			return false
		}
		return true
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	var out []Revision
	if q.Scope != "" && q.Entity != "" {
		// One entity: its history is already ordered, so walk it in the
		// requested direction and stop as soon as the limit is reached.
		h := l.histories[historyKey(q.Scope, q.Entity)]
		if h == nil {
			return nil
		}
		if q.Desc {
			for i := len(h.revs) - 1; i >= 0; i-- {
				if match(h.revs[i]) {
					out = append(out, cloneRevision(*h.revs[i]))
					if q.Limit > 0 && len(out) >= q.Limit {
						break
					}
				}
			}
			return out
		}
		for i := 0; i < len(h.revs); i++ {
			if match(h.revs[i]) {
				out = append(out, cloneRevision(*h.revs[i]))
			}
		}
		if q.Limit > 0 && len(out) > q.Limit {
			out = out[len(out)-q.Limit:]
		}
		return out
	}
	switch {
	case q.Scope != "" || q.Entity != "" || q.EntityPrefix != "":
		for _, h := range l.histories {
			for _, rp := range h.revs {
				if match(rp) {
					out = append(out, cloneRevision(*rp))
				}
			}
		}
	default:
		l.eachRecentLocked(func(rp *Revision) {
			if match(rp) {
				out = append(out, cloneRevision(*rp))
			}
		})
	}
	if len(out) > 1 {
		sort.SliceStable(out, func(i, j int) bool { return out[i].Seq < out[j].Seq })
	}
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

func revisionContains(rp *Revision, lower string) bool {
	if strings.Contains(strings.ToLower(rp.Entity), lower) ||
		strings.Contains(strings.ToLower(rp.Reason), lower) ||
		strings.Contains(strings.ToLower(rp.Cause), lower) ||
		strings.Contains(strings.ToLower(rp.Source), lower) {
		return true
	}
	for _, c := range rp.Changes {
		if strings.Contains(strings.ToLower(c.Field), lower) ||
			strings.Contains(strings.ToLower(fmt.Sprint(c.Old)), lower) ||
			strings.Contains(strings.ToLower(fmt.Sprint(c.New)), lower) {
			return true
		}
	}
	for k, v := range rp.Data {
		if strings.Contains(strings.ToLower(k), lower) || strings.Contains(strings.ToLower(fmt.Sprint(v)), lower) {
			return true
		}
	}
	return false
}

// contiguousHistory reports whether the retained window starts at version 1
// and has no gaps up to idx, so replaying it reconstructs the true state. When
// older revisions were trimmed the caller must fall back to the store.
func contiguousHistory(revs []*Revision, idx int) bool {
	return idx >= 0 && idx < len(revs) && revs[0].Version == 1 && revs[idx].Version == int64(idx+1)
}

// StateAtVersion reconstructs the entity's state at the given version by
// replaying the baseline snapshot and every change up to it. It returns false
// when the version is not retained in memory or the window has gaps (the store
// holds the complete history).
func (l *RevisionLog) StateAtVersion(scope, entity string, version int64) (map[string]any, bool) {
	if l == nil {
		return nil, false
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	h := l.histories[historyKey(scope, entity)]
	if h == nil || len(h.revs) == 0 {
		return nil, false
	}
	idx := sort.Search(len(h.revs), func(i int) bool { return h.revs[i].Version >= version })
	if idx >= len(h.revs) || h.revs[idx].Version != version || !contiguousHistory(h.revs, idx) {
		return nil, false
	}
	return replayRevisions(h.revs[:idx+1]), true
}

// StateAt reconstructs the entity's state at time t. It returns false when the
// revision at t is older than the retained window or the window has gaps.
func (l *RevisionLog) StateAt(scope, entity string, t time.Time) (map[string]any, bool) {
	if l == nil {
		return nil, false
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	h := l.histories[historyKey(scope, entity)]
	if h == nil || len(h.revs) == 0 {
		return nil, false
	}
	rp := revisionAtLocked(h, t)
	if rp == nil {
		return nil, false
	}
	idx := sort.Search(len(h.revs), func(i int) bool { return h.revs[i].Version > rp.Version }) - 1
	if !contiguousHistory(h.revs, idx) {
		return nil, false
	}
	return replayRevisions(h.revs[:idx+1]), true
}

func replayRevisions(revs []*Revision) map[string]any {
	state := make(map[string]any, 8)
	for _, rp := range revs {
		if rp.Snapshot != nil {
			state = cloneAnyMap(rp.Snapshot)
		}
		for _, c := range rp.Changes {
			if c.New == nil {
				delete(state, c.Field)
			} else {
				state[c.Field] = c.New
			}
		}
	}
	return state
}

// DiffVersions returns the field changes between two versions of an entity.
func (l *RevisionLog) DiffVersions(scope, entity string, v1, v2 int64) []Change {
	a, ok1 := l.StateAtVersion(scope, entity, v1)
	b, ok2 := l.StateAtVersion(scope, entity, v2)
	if !ok1 || !ok2 {
		return nil
	}
	return diffStates(a, b)
}

// DiffStates returns the field changes from state a to state b.
func diffStates(a, b map[string]any) []Change {
	keys := make(map[string]bool, len(a)+len(b))
	for k := range a {
		keys[k] = true
	}
	for k := range b {
		keys[k] = true
	}
	ordered := make([]string, 0, len(keys))
	for k := range keys {
		ordered = append(ordered, k)
	}
	sort.Strings(ordered)
	var out []Change
	for _, k := range ordered {
		va, oka := a[k]
		vb, okb := b[k]
		if oka == okb && valuesEqual(va, vb) {
			continue
		}
		out = append(out, Change{Field: k, Old: va, New: vb})
	}
	return out
}

// Stats summarizes the log.
func (l *RevisionLog) Stats() RevisionStats {
	if l == nil {
		return RevisionStats{}
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	st := RevisionStats{Entities: len(l.histories), InMemory: len(l.recent), Unflushed: len(l.dirty)}
	for _, h := range l.histories {
		st.Revisions += h.total
		for _, rp := range h.revs {
			if rp.Anomaly > 0 {
				st.Anomalies++
			}
		}
	}
	return st
}

func cloneRevision(r Revision) Revision {
	if r.Changes != nil {
		ch := make([]Change, len(r.Changes))
		copy(ch, r.Changes)
		r.Changes = ch
	}
	if r.Snapshot != nil {
		r.Snapshot = cloneAnyMap(r.Snapshot)
	}
	if r.Data != nil {
		r.Data = cloneAnyMap(r.Data)
	}
	return r
}

func cloneAnyMap(m map[string]any) map[string]any {
	if m == nil {
		return nil
	}
	out := make(map[string]any, len(m))
	for k, v := range m {
		out[k] = v
	}
	return out
}

func mergeRevision(dst *Revision, src Revision) {
	for _, sc := range src.Changes {
		replaced := false
		for i := range dst.Changes {
			if dst.Changes[i].Field == sc.Field {
				dst.Changes[i].New = sc.New
				replaced = true
				break
			}
		}
		if !replaced {
			dst.Changes = append(dst.Changes, sc)
		}
	}
	for k, v := range src.Data {
		if dst.Data == nil {
			dst.Data = map[string]any{}
		}
		dst.Data[k] = v
	}
	if src.At.After(dst.At) {
		dst.At = src.At
	}
	if src.Confidence > dst.Confidence {
		dst.Confidence = src.Confidence
	}
	if src.Anomaly > dst.Anomaly {
		dst.Anomaly = src.Anomaly
	}
	if src.Reason != "" {
		dst.Reason = src.Reason
	}
	if dst.Cause == "" {
		dst.Cause = src.Cause
	}
	if dst.Source == "" {
		dst.Source = src.Source
	}
}

// revHasher is a zero-allocation FNV-1a hasher for revision content.
type revHasher struct{ h uint64 }

func newRevHasher() *revHasher { return &revHasher{h: 14695981039346656037} }

func (r *revHasher) b(c byte) {
	r.h ^= uint64(c)
	r.h *= 1099511628211
}

func (r *revHasher) str(s string) {
	for i := 0; i < len(s); i++ {
		r.b(s[i])
	}
}

func (r *revHasher) i64(v int64) {
	var buf [24]byte
	for _, c := range strconv.AppendInt(buf[:0], v, 10) {
		r.b(c)
	}
}

func (r *revHasher) f64(v float64) {
	var buf [32]byte
	for _, c := range strconv.AppendFloat(buf[:0], v, 'g', -1, 64) {
		r.b(c)
	}
}

func (r *revHasher) val(v any) {
	switch x := v.(type) {
	case nil:
		r.b('n')
	case string:
		r.str(x)
	case bool:
		if x {
			r.b('T')
		} else {
			r.b('F')
		}
	case int:
		r.i64(int64(x))
	case int64:
		r.i64(x)
	case float64:
		r.f64(x)
	default:
		r.str(fmt.Sprintf("%#v", x))
	}
}

func (r *revHasher) anyMap(m map[string]any) {
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, k := range keys {
		r.str(k)
		r.b(4)
		r.val(m[k])
		r.b(5)
	}
}

// revisionFingerprint is a cheap content hash used to drop exact consecutive
// duplicates (the same change recorded twice for the same state). It hashes
// only the changes when there are any: the snapshot is derivable from the
// baseline and the changes, and hashing a whole concept snapshot would
// dominate the cost of recording a one-attribute update.
func revisionFingerprint(rev Revision) uint64 {
	r := newRevHasher()
	r.str(rev.Kind)
	r.b(0)
	r.str(rev.Reason)
	r.b(0)
	for _, c := range rev.Changes {
		r.str(c.Field)
		r.b(1)
		r.val(c.Old)
		r.b(2)
		r.val(c.New)
		r.b(3)
	}
	if len(rev.Changes) == 0 {
		if len(rev.Snapshot) > 0 {
			r.anyMap(rev.Snapshot)
		}
		if len(rev.Data) > 0 {
			r.anyMap(rev.Data)
		}
	}
	r.b('|')
	r.f64(rev.Anomaly)
	r.b('|')
	r.f64(rev.Confidence)
	return r.h
}
