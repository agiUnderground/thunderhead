package conceptspace

import (
	"database/sql"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	// The driver is the pure-Go SQLite already used by the host.
	_ "modernc.org/sqlite"
)

// SQLiteStore is a Store backed by a single SQLite database file. SQLite is
// the embedded graph database of the concept space: concepts and edges are
// rows, learned weights and statistics live next to them, and the whole
// database stays inspectable with the sqlite3 CLI.
type SQLiteStore struct {
	db *sql.DB
}

// OpenSQLiteStore opens (or creates) the store at path (":memory:" allowed).
func OpenSQLiteStore(path string) (*SQLiteStore, error) {
	if path != ":memory:" {
		if dir := filepath.Dir(path); dir != "" && dir != "." {
			if err := os.MkdirAll(dir, 0o755); err != nil {
				return nil, fmt.Errorf("create concept space db dir: %w", err)
			}
		}
	}
	db, err := sql.Open("sqlite", path)
	if err != nil {
		return nil, fmt.Errorf("open concept space db: %w", err)
	}
	db.SetMaxOpenConns(1)
	for _, p := range []string{"PRAGMA journal_mode = WAL;", "PRAGMA busy_timeout = 5000;"} {
		if _, err := db.Exec(p); err != nil {
			_ = db.Close()
			return nil, fmt.Errorf("exec pragma %q: %w", p, err)
		}
	}
	s := &SQLiteStore{db: db}
	if err := s.migrate(); err != nil {
		_ = db.Close()
		return nil, err
	}
	return s, nil
}

func (s *SQLiteStore) migrate() error {
	schema := `
CREATE TABLE IF NOT EXISTS concepts (
	id TEXT PRIMARY KEY,
	name TEXT NOT NULL,
	description TEXT NOT NULL,
	kind TEXT NOT NULL,
	prior REAL NOT NULL,
	false_positive REAL NOT NULL,
	json TEXT NOT NULL,
	seeded_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS edges (
	id TEXT PRIMARY KEY,
	from_concept TEXT NOT NULL,
	to_concept TEXT NOT NULL,
	relation TEXT NOT NULL,
	p REAL NOT NULL,
	optional INTEGER NOT NULL,
	meta TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS edges_from_idx ON edges(from_concept);
CREATE INDEX IF NOT EXISTS edges_to_idx ON edges(to_concept);
CREATE TABLE IF NOT EXISTS learned (
	env TEXT NOT NULL,
	key TEXT NOT NULL,
	successes REAL NOT NULL,
	failures REAL NOT NULL,
	updated_at INTEGER NOT NULL,
	PRIMARY KEY (env, key)
);
CREATE TABLE IF NOT EXISTS env_stats (
	env TEXT NOT NULL,
	key TEXT NOT NULL,
	value REAL NOT NULL,
	updated_at INTEGER NOT NULL,
	PRIMARY KEY (env, key)
);
CREATE TABLE IF NOT EXISTS facts (
	env TEXT NOT NULL,
	key TEXT NOT NULL,
	fact TEXT NOT NULL,
	updated_at INTEGER NOT NULL,
	PRIMARY KEY (env, key)
);
CREATE TABLE IF NOT EXISTS prober_scores (
	prober_id TEXT NOT NULL,
	concept_id TEXT NOT NULL,
	source TEXT NOT NULL,
	tp INTEGER NOT NULL DEFAULT 0,
	fp INTEGER NOT NULL DEFAULT 0,
	fn INTEGER NOT NULL DEFAULT 0,
	runs INTEGER NOT NULL DEFAULT 0,
	total_latency_ns INTEGER NOT NULL DEFAULT 0,
	samples INTEGER NOT NULL DEFAULT 0,
	updated_at INTEGER NOT NULL,
	PRIMARY KEY (prober_id, concept_id, source)
);
CREATE TABLE IF NOT EXISTS episodes (
	id TEXT PRIMARY KEY,
	task_id TEXT NOT NULL,
	target TEXT NOT NULL,
	action TEXT NOT NULL,
	status TEXT NOT NULL,
	attempts INTEGER NOT NULL,
	started_at INTEGER NOT NULL,
	ended_at INTEGER NOT NULL,
	duration_ns INTEGER NOT NULL,
	detail TEXT
);
CREATE INDEX IF NOT EXISTS episodes_started_idx ON episodes(started_at);
CREATE TABLE IF NOT EXISTS prototypes (
	env TEXT NOT NULL,
	concept_id TEXT NOT NULL,
	prober_id TEXT NOT NULL,
	data TEXT NOT NULL,
	hits INTEGER NOT NULL DEFAULT 0,
	misses INTEGER NOT NULL DEFAULT 0,
	created_at INTEGER NOT NULL,
	PRIMARY KEY (env, concept_id, created_at)
);
CREATE TABLE IF NOT EXISTS goals (
	id TEXT PRIMARY KEY,
	kind TEXT NOT NULL,
	status TEXT NOT NULL,
	updated_at INTEGER NOT NULL,
	json TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS goals_status_idx ON goals(status);
CREATE TABLE IF NOT EXISTS semantic_elements (
	key TEXT PRIMARY KEY,
	kind TEXT NOT NULL,
	tier TEXT NOT NULL,
	importance REAL NOT NULL,
	updated_at INTEGER NOT NULL,
	json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS revisions (
	seq INTEGER NOT NULL,
	scope TEXT NOT NULL,
	entity TEXT NOT NULL,
	version INTEGER NOT NULL,
	at INTEGER NOT NULL,
	kind TEXT NOT NULL,
	cause TEXT NOT NULL DEFAULT '',
	source TEXT NOT NULL DEFAULT '',
	anomaly REAL NOT NULL DEFAULT 0,
	confidence REAL NOT NULL DEFAULT 0,
	json TEXT NOT NULL,
	PRIMARY KEY (scope, entity, version)
);
CREATE INDEX IF NOT EXISTS revisions_seq_idx ON revisions(seq);
CREATE INDEX IF NOT EXISTS revisions_at_idx ON revisions(at);
CREATE INDEX IF NOT EXISTS revisions_anomaly_idx ON revisions(anomaly);
`
	if _, err := s.db.Exec(schema); err != nil {
		return fmt.Errorf("migrate concept space db: %w", err)
	}
	return nil
}

// Close closes the database.
func (s *SQLiteStore) Close() error { return s.db.Close() }

// SaveCatalog upserts concepts and edges using prepared statements, skipping
// the write when the persisted catalog already matches the graph size.
func (s *SQLiteStore) SaveCatalog(g *Graph) error {
	var cCount, eCount int
	if err := s.db.QueryRow(`SELECT COUNT(*) FROM concepts`).Scan(&cCount); err == nil {
		if err2 := s.db.QueryRow(`SELECT COUNT(*) FROM edges`).Scan(&eCount); err2 == nil {
			if cCount == g.ConceptCount() && eCount == len(g.Edges()) && cCount > 0 {
				return nil
			}
		}
	}
	tx, err := s.db.Begin()
	if err != nil {
		return err
	}
	defer tx.Rollback()
	now := time.Now().Unix()
	cStmt, err := tx.Prepare(`INSERT INTO concepts(id,name,description,kind,prior,false_positive,json,seeded_at) VALUES(?,?,?,?,?,?,?,?)
		ON CONFLICT(id) DO UPDATE SET name=excluded.name, description=excluded.description, kind=excluded.kind, prior=excluded.prior, false_positive=excluded.false_positive, json=excluded.json, seeded_at=excluded.seeded_at`)
	if err != nil {
		return err
	}
	defer cStmt.Close()
	for _, c := range g.Concepts() {
		raw, _ := json.Marshal(c)
		if _, err := cStmt.Exec(c.ID, c.Name, c.Description, c.Kind, c.Prior, c.FalsePositive, string(raw), now); err != nil {
			return err
		}
	}
	if _, err := tx.Exec(`DELETE FROM edges`); err != nil {
		return err
	}
	eStmt, err := tx.Prepare(`INSERT INTO edges(id,from_concept,to_concept,relation,p,optional,meta) VALUES(?,?,?,?,?,?,?)`)
	if err != nil {
		return err
	}
	defer eStmt.Close()
	for _, e := range g.Edges() {
		meta, _ := json.Marshal(e.Meta)
		optional := 0
		if e.Optional {
			optional = 1
		}
		if _, err := eStmt.Exec(e.ID, e.From, e.To, e.Relation, e.P, optional, string(meta)); err != nil {
			return err
		}
	}
	return tx.Commit()
}

// LoadLearned loads the learned weights of an environment.
func (s *SQLiteStore) LoadLearned(env string) (map[string]Learned, error) {
	rows, err := s.db.Query(`SELECT key, successes, failures, updated_at FROM learned WHERE env=?`, env)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := map[string]Learned{}
	for rows.Next() {
		var key string
		var l Learned
		var ts int64
		if err := rows.Scan(&key, &l.Successes, &l.Failures, &ts); err != nil {
			return nil, err
		}
		l.UpdatedAt = time.Unix(ts, 0)
		// Only ways and commands carry learned weights; recognition is not
		// trained (older stores may still hold such rows).
		if strings.Contains(key, "|means>") || strings.Contains(key, "|done-by>") {
			out[key] = l
		}
	}
	return out, rows.Err()
}

// SaveLearned stores one learned weight.
func (s *SQLiteStore) SaveLearned(env, key string, l Learned) error {
	_, err := s.db.Exec(`INSERT INTO learned(env,key,successes,failures,updated_at) VALUES(?,?,?,?,?)
		ON CONFLICT(env,key) DO UPDATE SET successes=excluded.successes, failures=excluded.failures, updated_at=excluded.updated_at`,
		env, key, l.Successes, l.Failures, time.Now().Unix())
	return err
}

// LoadEnvStats loads the observed frequencies of an environment.
func (s *SQLiteStore) LoadEnvStats(env string) (map[string]float64, error) {
	rows, err := s.db.Query(`SELECT key, value FROM env_stats WHERE env=?`, env)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	out := map[string]float64{}
	for rows.Next() {
		var key string
		var v float64
		if err := rows.Scan(&key, &v); err != nil {
			return nil, err
		}
		out[key] = v
	}
	return out, rows.Err()
}

// SaveEnvStat stores one observed frequency.
func (s *SQLiteStore) SaveEnvStat(env, key string, value float64) error {
	_, err := s.db.Exec(`INSERT INTO env_stats(env,key,value,updated_at) VALUES(?,?,?,?)
		ON CONFLICT(env,key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at`,
		env, key, value, time.Now().Unix())
	return err
}

// LoadFacts returns the durable (non-expired) working-memory facts of an
// environment. A row that no longer parses is skipped rather than failing
// the whole open: one bad fact must not keep the engine from starting.
func (s *SQLiteStore) LoadFacts(env string) ([]MemoryFact, error) {
	rows, err := s.db.Query(`SELECT fact FROM facts WHERE env=?`, env)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []MemoryFact
	for rows.Next() {
		var raw string
		if err := rows.Scan(&raw); err != nil {
			return nil, err
		}
		var f MemoryFact
		if err := json.Unmarshal([]byte(raw), &f); err != nil {
			continue
		}
		if f.Key != "" && (f.ExpiresAt.IsZero() || time.Now().Before(f.ExpiresAt)) {
			out = append(out, f)
		}
	}
	return out, rows.Err()
}

// SaveFact upserts one durable fact.
func (s *SQLiteStore) SaveFact(env string, f MemoryFact) error {
	raw, err := json.Marshal(f)
	if err != nil {
		return err
	}
	_, err = s.db.Exec(`INSERT INTO facts(env,key,fact,updated_at) VALUES(?,?,?,?)
		ON CONFLICT(env,key) DO UPDATE SET fact=excluded.fact, updated_at=excluded.updated_at`,
		env, f.Key, string(raw), time.Now().Unix())
	return err
}

// DeleteFact forgets one durable fact.
func (s *SQLiteStore) DeleteFact(env, key string) error {
	_, err := s.db.Exec(`DELETE FROM facts WHERE env=? AND key=?`, env, key)
	return err
}

// LoadScores returns all prober scores.
func (s *SQLiteStore) LoadScores() ([]ProberScore, error) {
	rows, err := s.db.Query(`SELECT prober_id, concept_id, source, tp, fp, fn, runs, total_latency_ns, samples, updated_at FROM prober_scores`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []ProberScore
	for rows.Next() {
		var sc ProberScore
		var latency, ts int64
		if err := rows.Scan(&sc.ProberID, &sc.ConceptID, &sc.Source, &sc.TP, &sc.FP, &sc.FN, &sc.Runs, &latency, &sc.Samples, &ts); err != nil {
			return nil, err
		}
		sc.TotalLatency = time.Duration(latency)
		sc.UpdatedAt = time.Unix(ts, 0)
		out = append(out, sc)
	}
	return out, rows.Err()
}

// SaveScore upserts a prober score.
func (s *SQLiteStore) SaveScore(sc ProberScore) error {
	_, err := s.db.Exec(`INSERT INTO prober_scores(prober_id,concept_id,source,tp,fp,fn,runs,total_latency_ns,samples,updated_at) VALUES(?,?,?,?,?,?,?,?,?,?)
		ON CONFLICT(prober_id,concept_id,source) DO UPDATE SET tp=excluded.tp, fp=excluded.fp, fn=excluded.fn, runs=excluded.runs, total_latency_ns=excluded.total_latency_ns, samples=excluded.samples, updated_at=excluded.updated_at`,
		sc.ProberID, sc.ConceptID, sc.Source, sc.TP, sc.FP, sc.FN, sc.Runs, int64(sc.TotalLatency), sc.Samples, time.Now().Unix())
	return err
}

// AppendEpisode records an episode.
func (s *SQLiteStore) AppendEpisode(ep EpisodeRecord) error {
	_, err := s.db.Exec(`INSERT INTO episodes(id,task_id,target,action,status,attempts,started_at,ended_at,duration_ns,detail) VALUES(?,?,?,?,?,?,?,?,?,?)`,
		ep.ID, ep.TaskID, ep.Target, ep.Action, ep.Status, ep.Attempts, ep.StartedAt.UnixNano(), ep.EndedAt.UnixNano(), int64(ep.Duration), string(ep.Detail))
	return err
}

// ListEpisodes returns the most recent episodes, newest first.
func (s *SQLiteStore) ListEpisodes(limit int) ([]EpisodeRecord, error) {
	if limit <= 0 {
		limit = 50
	}
	rows, err := s.db.Query(`SELECT id,task_id,target,action,status,attempts,started_at,ended_at,duration_ns,detail FROM episodes ORDER BY started_at DESC LIMIT ?`, limit)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []EpisodeRecord
	for rows.Next() {
		var ep EpisodeRecord
		var started, ended, dur int64
		var detail sql.NullString
		if err := rows.Scan(&ep.ID, &ep.TaskID, &ep.Target, &ep.Action, &ep.Status, &ep.Attempts, &started, &ended, &dur, &detail); err != nil {
			return nil, err
		}
		ep.StartedAt = time.Unix(0, started)
		ep.EndedAt = time.Unix(0, ended)
		ep.Duration = time.Duration(dur)
		if detail.Valid && detail.String != "" {
			ep.Detail = json.RawMessage(detail.String)
		}
		out = append(out, ep)
	}
	return out, rows.Err()
}

// ErrNotFound is returned for missing rows.
var ErrNotFound = errors.New("not found")

// SavePrototype stores a learned pixel prototype.
func (s *SQLiteStore) SavePrototype(env string, pt Prototype) error {
	data := make([]string, len(pt.Data))
	for i, v := range pt.Data {
		data[i] = fmt.Sprint(v)
	}
	_, err := s.db.Exec(`INSERT OR REPLACE INTO prototypes(env, concept_id, prober_id, data, hits, misses, created_at) VALUES(?,?,?,?,?,?,?)`,
		env, pt.ConceptID, pt.ProberID, strings.Join(data, ","), pt.Hits, pt.Misses, pt.CreatedAt.UnixNano())
	return err
}

// LoadPrototypes loads the pixel prototypes of an environment.
func (s *SQLiteStore) LoadPrototypes(env string) ([]Prototype, error) {
	rows, err := s.db.Query(`SELECT concept_id, prober_id, data, hits, misses, created_at FROM prototypes WHERE env=? ORDER BY created_at`, env)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []Prototype
	for rows.Next() {
		var pt Prototype
		var data string
		var ts int64
		if err := rows.Scan(&pt.ConceptID, &pt.ProberID, &data, &pt.Hits, &pt.Misses, &ts); err != nil {
			return nil, err
		}
		pt.CreatedAt = time.Unix(0, ts)
		for _, v := range strings.Split(data, ",") {
			var f float64
			if _, err := fmt.Sscan(v, &f); err == nil {
				pt.Data = append(pt.Data, float32(f))
			}
		}
		out = append(out, pt)
	}
	return out, rows.Err()
}

// ---- user-level semantic memory (goals and elements) --------------------------

// LoadGoals returns every stored goal. A row that no longer parses is
// skipped: one bad goal must not keep the memory from loading.
func (s *SQLiteStore) LoadGoals() ([]Goal, error) {
	rows, err := s.db.Query(`SELECT json FROM goals ORDER BY updated_at DESC`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []Goal
	for rows.Next() {
		var raw string
		if err := rows.Scan(&raw); err != nil {
			return nil, err
		}
		var g Goal
		if err := json.Unmarshal([]byte(raw), &g); err != nil || g.ID == "" {
			continue
		}
		out = append(out, g)
	}
	return out, rows.Err()
}

// SaveGoal upserts one goal.
func (s *SQLiteStore) SaveGoal(g Goal) error {
	raw, err := json.Marshal(g)
	if err != nil {
		return err
	}
	_, err = s.db.Exec(`INSERT INTO goals(id,kind,status,updated_at,json) VALUES(?,?,?,?,?)
		ON CONFLICT(id) DO UPDATE SET kind=excluded.kind, status=excluded.status, updated_at=excluded.updated_at, json=excluded.json`,
		g.ID, g.Kind, g.Status, g.UpdatedAt.UnixNano(), string(raw))
	return err
}

// DeleteGoal forgets one goal.
func (s *SQLiteStore) DeleteGoal(id string) error {
	_, err := s.db.Exec(`DELETE FROM goals WHERE id=?`, id)
	return err
}

// LoadSemanticElements returns every stored semantic element.
func (s *SQLiteStore) LoadSemanticElements() ([]SemanticElement, error) {
	rows, err := s.db.Query(`SELECT json FROM semantic_elements ORDER BY updated_at DESC`)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []SemanticElement
	for rows.Next() {
		var raw string
		if err := rows.Scan(&raw); err != nil {
			return nil, err
		}
		var el SemanticElement
		if err := json.Unmarshal([]byte(raw), &el); err != nil || el.Key == "" {
			continue
		}
		out = append(out, el)
	}
	return out, rows.Err()
}

// SaveSemanticElement upserts one semantic element.
func (s *SQLiteStore) SaveSemanticElement(el SemanticElement) error {
	raw, err := json.Marshal(el)
	if err != nil {
		return err
	}
	_, err = s.db.Exec(`INSERT INTO semantic_elements(key,kind,tier,importance,updated_at,json) VALUES(?,?,?,?,?,?)
		ON CONFLICT(key) DO UPDATE SET kind=excluded.kind, tier=excluded.tier, importance=excluded.importance, updated_at=excluded.updated_at, json=excluded.json`,
		el.Key, el.Kind, el.Tier, el.Importance, el.UpdatedAt.UnixNano(), string(raw))
	return err
}

// DeleteSemanticElement forgets one semantic element.
func (s *SQLiteStore) DeleteSemanticElement(key string) error {
	_, err := s.db.Exec(`DELETE FROM semantic_elements WHERE key=?`, key)
	return err
}

// ---- revision history (concepts and working-memory elements) ----------------

// AppendRevisions stores a batch of revisions in one transaction. Revisions
// are immutable; re-appending the same (scope, entity, version) replaces it
// with identical content (idempotent retries after a crash).
func (s *SQLiteStore) AppendRevisions(revs []Revision) error {
	if len(revs) == 0 {
		return nil
	}
	tx, err := s.db.Begin()
	if err != nil {
		return err
	}
	defer tx.Rollback()
	stmt, err := tx.Prepare(`INSERT OR REPLACE INTO revisions(seq,scope,entity,version,at,kind,cause,source,anomaly,confidence,json) VALUES(?,?,?,?,?,?,?,?,?,?,?)`)
	if err != nil {
		return err
	}
	defer stmt.Close()
	for _, rev := range revs {
		raw, err := json.Marshal(rev)
		if err != nil {
			return err
		}
		if _, err := stmt.Exec(rev.Seq, rev.Scope, rev.Entity, rev.Version, rev.At.UnixNano(),
			rev.Kind, rev.Cause, rev.Source, rev.Anomaly, rev.Confidence, string(raw)); err != nil {
			return err
		}
	}
	return tx.Commit()
}

// LoadRevisions returns the history of one entity, oldest first. With limit >
// 0 only the newest limit revisions are returned (still oldest first).
func (s *SQLiteStore) LoadRevisions(scope, entity string, limit int) ([]Revision, error) {
	q := `SELECT json FROM revisions WHERE scope=? AND entity=? ORDER BY version DESC`
	args := []any{scope, entity}
	if limit > 0 {
		q += ` LIMIT ?`
		args = append(args, limit)
	}
	rows, err := s.db.Query(q, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []Revision
	for rows.Next() {
		var raw string
		if err := rows.Scan(&raw); err != nil {
			return nil, err
		}
		var rev Revision
		if err := json.Unmarshal([]byte(raw), &rev); err != nil {
			continue
		}
		out = append(out, rev)
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	reverseRevisions(out)
	return out, nil
}

// LoadRevisionsByScope returns every entity's history within one scope, oldest
// first (for concepts: used at startup to replay learned knowledge onto the
// freshly seeded graph).
func (s *SQLiteStore) LoadRevisionsByScope(scope string, limit int) ([]Revision, error) {
	q := `SELECT json FROM revisions WHERE scope=? ORDER BY seq ASC`
	args := []any{scope}
	if limit > 0 {
		q = `SELECT json FROM (SELECT seq, json FROM revisions WHERE scope=? ORDER BY seq DESC LIMIT ?) ORDER BY seq ASC`
		args = append(args, limit)
	}
	rows, err := s.db.Query(q, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []Revision
	for rows.Next() {
		var raw string
		if err := rows.Scan(&raw); err != nil {
			return nil, err
		}
		var rev Revision
		if err := json.Unmarshal([]byte(raw), &rev); err != nil {
			continue
		}
		out = append(out, rev)
	}
	return out, rows.Err()
}

// LoadRecentRevisions returns the newest revisions across all entities whose
// timestamp is at or after since (zero = any), oldest first, up to limit.
func (s *SQLiteStore) LoadRecentRevisions(since time.Time, limit int) ([]Revision, error) {
	q := `SELECT json FROM revisions`
	var args []any
	if !since.IsZero() {
		q += ` WHERE at >= ?`
		args = append(args, since.UnixNano())
	}
	q += ` ORDER BY seq DESC`
	if limit > 0 {
		q += ` LIMIT ?`
		args = append(args, limit)
	}
	rows, err := s.db.Query(q, args...)
	if err != nil {
		return nil, err
	}
	defer rows.Close()
	var out []Revision
	for rows.Next() {
		var raw string
		if err := rows.Scan(&raw); err != nil {
			return nil, err
		}
		var rev Revision
		if err := json.Unmarshal([]byte(raw), &rev); err != nil {
			continue
		}
		out = append(out, rev)
	}
	if err := rows.Err(); err != nil {
		return nil, err
	}
	reverseRevisions(out)
	return out, nil
}

func reverseRevisions(revs []Revision) {
	for i, j := 0, len(revs)-1; i < j; i, j = i+1, j-1 {
		revs[i], revs[j] = revs[j], revs[i]
	}
}
