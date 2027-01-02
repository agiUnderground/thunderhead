//! Port of `backend/internal/execution-engine/concept-space/v1/store_sqlite.go`.
//!
//! `SQLiteStore` is a [`Store`] backed by a single SQLite database file.
//! SQLite is the embedded graph database of the concept space: concepts and
//! edges are rows, learned weights and statistics live next to them, and the
//! whole database stays inspectable with the sqlite3 CLI. The schema and every
//! query are identical to the Go implementation, so the same database file is
//! interchangeable between the two builds.

use crate::*;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::{DateTime, Utc};
use rusqlite::types::Value as SqlValue;
use rusqlite::Connection;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// The schema of the concept-space database (identical to the Go store).
const SCHEMA: &str = r#"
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
"#;

fn now_secs() -> i64 {
    Utc::now().timestamp()
}

fn now_nanos() -> i64 {
    Utc::now().timestamp_nanos_opt().unwrap_or(0)
}

fn unix_nanos(t: DateTime<Utc>) -> i64 {
    t.timestamp_nanos_opt().unwrap_or(0)
}

fn from_unix_secs(ts: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(ts, 0).unwrap_or_else(zero_time)
}

fn from_unix_nanos(ts: i64) -> DateTime<Utc> {
    let secs = ts.div_euclid(1_000_000_000);
    let nanos = ts.rem_euclid(1_000_000_000) as u32;
    DateTime::from_timestamp(secs, nanos).unwrap_or_else(zero_time)
}

fn duration_from_nanos(ts: i64) -> Duration {
    Duration::from_nanos(ts.max(0) as u64)
}

fn to_json<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

fn parse_json<T: DeserializeOwned>(raw: &str) -> Option<T> {
    serde_json::from_str(raw).ok()
}

/// A [`Store`] backed by a single SQLite database file.
pub struct SQLiteStore {
    db: Mutex<Option<Connection>>,
}

impl std::fmt::Debug for SQLiteStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SQLiteStore").finish()
    }
}

impl SQLiteStore {
    /// Open (or create) the store at `path` (`":memory:"` allowed).
    pub fn open(path: &str) -> anyhow::Result<SQLiteStore> {
        if path != ":memory:" {
            if let Some(dir) = std::path::Path::new(path).parent()
                && !dir.as_os_str().is_empty()
                && dir != std::path::Path::new(".")
            {
                std::fs::create_dir_all(dir)
                    .map_err(|e| anyhow::anyhow!("create concept space db dir: {e}"))?;
            }
        }
        let conn = Connection::open(path)
            .map_err(|e| anyhow::anyhow!("open concept space db: {e}"))?;
        for pragma in [
            "PRAGMA journal_mode = WAL;",
            "PRAGMA busy_timeout = 5000;",
            // After a checkpoint the WAL is truncated instead of keeping its
            // high-water mark (it grew to hundreds of MB without this).
            "PRAGMA journal_size_limit = 16777216;",
            "PRAGMA wal_autocheckpoint = 1000;",
        ] {
            conn.execute_batch(pragma)
                .map_err(|e| anyhow::anyhow!("exec pragma {pragma:?}: {e}"))?;
        }
        conn.execute_batch(SCHEMA)
            .map_err(|e| anyhow::anyhow!("migrate concept space db: {e}"))?;
        // Truncate the WAL left behind by a previous run (best effort: a file
        // still open elsewhere just keeps it).
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        Ok(SQLiteStore { db: Mutex::new(Some(conn)) })
    }

    fn lock(&self) -> MutexGuard<'_, Option<Connection>> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn with_conn<T>(&self, f: impl FnOnce(&mut Connection) -> anyhow::Result<T>) -> anyhow::Result<T> {
        let mut guard = self.lock();
        let conn = guard.as_mut().ok_or_else(|| anyhow::anyhow!("concept space store is closed"))?;
        f(conn)
    }

    /// The transaction-free helper behind `load_revisions*`: run `q` with
    /// `args` and decode the `json` column of each row, skipping rows that no
    /// longer parse.
    fn revisions_query(
        conn: &Connection,
        q: &str,
        args: Vec<SqlValue>,
    ) -> anyhow::Result<Vec<Revision>> {
        let mut stmt = conn.prepare(q)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let raw: String = row.get(0)?;
            if let Some(rev) = parse_json::<Revision>(&raw) {
                out.push(rev);
            }
        }
        Ok(out)
    }
}

impl Store for SQLiteStore {
    fn close(&self) -> anyhow::Result<()> {
        let conn = self.lock().take();
        match conn {
            Some(c) => c.close().map_err(|(_, e)| anyhow::anyhow!("close concept space db: {e}")),
            None => Ok(()),
        }
    }

    /// Upsert concepts and edges, skipping the write when the persisted
    /// catalog already matches the graph size.
    fn save_catalog(&self, g: &Graph) -> anyhow::Result<()> {
        self.with_conn(|conn| {
            let c_count: i64 = conn.query_row("SELECT COUNT(*) FROM concepts", [], |r| r.get(0)).unwrap_or(-1);
            let e_count: i64 = conn.query_row("SELECT COUNT(*) FROM edges", [], |r| r.get(0)).unwrap_or(-1);
            if c_count >= 0
                && e_count >= 0
                && c_count as usize == g.concept_count()
                && e_count as usize == g.edges().len()
                && c_count > 0
            {
                return Ok(());
            }
            let tx = conn.transaction()?;
            let now = now_secs();
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO concepts(id,name,description,kind,prior,false_positive,json,seeded_at) VALUES(?,?,?,?,?,?,?,?)
		ON CONFLICT(id) DO UPDATE SET name=excluded.name, description=excluded.description, kind=excluded.kind, prior=excluded.prior, false_positive=excluded.false_positive, json=excluded.json, seeded_at=excluded.seeded_at",
                )?;
                for c in g.concepts() {
                    let raw = to_json(&*c);
                    stmt.execute(rusqlite::params![
                        c.id,
                        c.name,
                        c.description,
                        c.kind,
                        c.prior,
                        c.false_positive,
                        raw,
                        now,
                    ])?;
                }
            }
            tx.execute("DELETE FROM edges", [])?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO edges(id,from_concept,to_concept,relation,p,optional,meta) VALUES(?,?,?,?,?,?,?)",
                )?;
                for e in g.edges() {
                    // Go marshals a nil map to "null".
                    let meta = if e.meta.is_empty() { "null".to_string() } else { to_json(&e.meta) };
                    let optional = if e.optional { 1 } else { 0 };
                    stmt.execute(rusqlite::params![
                        e.id,
                        e.from,
                        e.to,
                        e.relation,
                        e.p,
                        optional,
                        meta,
                    ])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    fn load_learned(&self, env: &str) -> anyhow::Result<HashMap<String, Learned>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT key, successes, failures, updated_at FROM learned WHERE env=?")?;
            let mut rows = stmt.query(rusqlite::params![env])?;
            let mut out: HashMap<String, Learned> = HashMap::new();
            while let Some(row) = rows.next()? {
                let key: String = row.get(0)?;
                let successes: f64 = row.get(1)?;
                let failures: f64 = row.get(2)?;
                let ts: i64 = row.get(3)?;
                let l = Learned { successes, failures, updated_at: from_unix_secs(ts) };
                // Only ways and commands carry learned weights; recognition is
                // not trained (older stores may still hold such rows).
                if key.contains("|means>") || key.contains("|done-by>") {
                    out.insert(key, l);
                }
            }
            Ok(out)
        })
    }

    fn save_learned(&self, env: &str, key: &str, l: Learned) -> anyhow::Result<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO learned(env,key,successes,failures,updated_at) VALUES(?,?,?,?,?)
		ON CONFLICT(env,key) DO UPDATE SET successes=excluded.successes, failures=excluded.failures, updated_at=excluded.updated_at",
                rusqlite::params![env, key, l.successes, l.failures, now_secs()],
            )?;
            Ok(())
        })
    }

    fn load_env_stats(&self, env: &str) -> anyhow::Result<HashMap<String, f64>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT key, value FROM env_stats WHERE env=?")?;
            let mut rows = stmt.query(rusqlite::params![env])?;
            let mut out: HashMap<String, f64> = HashMap::new();
            while let Some(row) = rows.next()? {
                let key: String = row.get(0)?;
                let v: f64 = row.get(1)?;
                out.insert(key, v);
            }
            Ok(out)
        })
    }

    fn save_env_stat(&self, env: &str, key: &str, value: f64) -> anyhow::Result<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO env_stats(env,key,value,updated_at) VALUES(?,?,?,?)
		ON CONFLICT(env,key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
                rusqlite::params![env, key, value, now_secs()],
            )?;
            Ok(())
        })
    }

    /// The durable (non-expired) working-memory facts of an environment. A row
    /// that no longer parses is skipped rather than failing the whole open:
    /// one bad fact must not keep the engine from starting.
    fn load_facts(&self, env: &str) -> anyhow::Result<Vec<MemoryFact>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT fact FROM facts WHERE env=?")?;
            let mut rows = stmt.query(rusqlite::params![env])?;
            let mut out: Vec<MemoryFact> = Vec::new();
            let now = Utc::now();
            while let Some(row) = rows.next()? {
                let raw: String = row.get(0)?;
                let Some(f) = parse_json::<MemoryFact>(&raw) else {
                    continue;
                };
                if !f.key.is_empty() && (is_zero_time(&f.expires_at) || now < f.expires_at) {
                    out.push(f);
                }
            }
            Ok(out)
        })
    }

    fn save_fact(&self, env: &str, fact: &MemoryFact) -> anyhow::Result<()> {
        self.with_conn(|conn| {
            let raw = to_json(fact);
            conn.execute(
                "INSERT INTO facts(env,key,fact,updated_at) VALUES(?,?,?,?)
		ON CONFLICT(env,key) DO UPDATE SET fact=excluded.fact, updated_at=excluded.updated_at",
                rusqlite::params![env, fact.key, raw, now_secs()],
            )?;
            Ok(())
        })
    }

    fn delete_fact(&self, env: &str, key: &str) -> anyhow::Result<()> {
        self.with_conn(|conn| {
            conn.execute("DELETE FROM facts WHERE env=? AND key=?", rusqlite::params![env, key])?;
            Ok(())
        })
    }

    fn load_scores(&self) -> anyhow::Result<Vec<ProberScore>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT prober_id, concept_id, source, tp, fp, fn, runs, total_latency_ns, samples, updated_at FROM prober_scores",
            )?;
            let mut rows = stmt.query([])?;
            let mut out: Vec<ProberScore> = Vec::new();
            while let Some(row) = rows.next()? {
                let latency: i64 = row.get(7)?;
                let ts: i64 = row.get(9)?;
                out.push(ProberScore {
                    prober_id: row.get(0)?,
                    concept_id: row.get(1)?,
                    source: row.get(2)?,
                    tp: row.get(3)?,
                    fp: row.get(4)?,
                    fn_count: row.get(5)?,
                    runs: row.get(6)?,
                    total_latency: duration_from_nanos(latency),
                    samples: row.get(8)?,
                    updated_at: from_unix_secs(ts),
                });
            }
            Ok(out)
        })
    }

    fn save_score(&self, sc: &ProberScore) -> anyhow::Result<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO prober_scores(prober_id,concept_id,source,tp,fp,fn,runs,total_latency_ns,samples,updated_at) VALUES(?,?,?,?,?,?,?,?,?,?)
		ON CONFLICT(prober_id,concept_id,source) DO UPDATE SET tp=excluded.tp, fp=excluded.fp, fn=excluded.fn, runs=excluded.runs, total_latency_ns=excluded.total_latency_ns, samples=excluded.samples, updated_at=excluded.updated_at",
                rusqlite::params![
                    sc.prober_id,
                    sc.concept_id,
                    sc.source,
                    sc.tp,
                    sc.fp,
                    sc.fn_count,
                    sc.runs,
                    sc.total_latency.as_nanos().min(i64::MAX as u128) as i64,
                    sc.samples,
                    now_secs(),
                ],
            )?;
            Ok(())
        })
    }

    fn append_episode(&self, ep: &EpisodeRecord) -> anyhow::Result<()> {
        self.with_conn(|conn| {
            let detail = match &ep.detail {
                Some(d) => to_json(d),
                None => String::new(),
            };
            conn.execute(
                "INSERT INTO episodes(id,task_id,target,action,status,attempts,started_at,ended_at,duration_ns,detail) VALUES(?,?,?,?,?,?,?,?,?,?)",
                rusqlite::params![
                    ep.id,
                    ep.task_id,
                    ep.target,
                    ep.action,
                    ep.status,
                    ep.attempts,
                    unix_nanos(ep.started_at),
                    unix_nanos(ep.ended_at),
                    ep.duration.as_nanos().min(i64::MAX as u128) as i64,
                    detail,
                ],
            )?;
            Ok(())
        })
    }

    fn list_episodes(&self, limit: i32) -> anyhow::Result<Vec<EpisodeRecord>> {
        let limit = if limit <= 0 { 50 } else { limit };
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id,task_id,target,action,status,attempts,started_at,ended_at,duration_ns,detail FROM episodes ORDER BY started_at DESC LIMIT ?",
            )?;
            let mut rows = stmt.query(rusqlite::params![limit])?;
            let mut out: Vec<EpisodeRecord> = Vec::new();
            while let Some(row) = rows.next()? {
                let started: i64 = row.get(6)?;
                let ended: i64 = row.get(7)?;
                let dur: i64 = row.get(8)?;
                let detail: Option<String> = row.get(9)?;
                let detail = detail.filter(|s| !s.is_empty()).and_then(|s| parse_json(&s));
                out.push(EpisodeRecord {
                    id: row.get(0)?,
                    task_id: row.get(1)?,
                    target: row.get(2)?,
                    action: row.get(3)?,
                    status: row.get(4)?,
                    attempts: row.get(5)?,
                    started_at: from_unix_nanos(started),
                    ended_at: from_unix_nanos(ended),
                    duration: duration_from_nanos(dur),
                    detail,
                });
            }
            Ok(out)
        })
    }

    fn save_prototype(&self, env: &str, pt: &Prototype) -> anyhow::Result<()> {
        self.with_conn(|conn| {
            let data: Vec<String> = pt.data.iter().map(|v| v.to_string()).collect();
            conn.execute(
                "INSERT OR REPLACE INTO prototypes(env, concept_id, prober_id, data, hits, misses, created_at) VALUES(?,?,?,?,?,?,?)",
                rusqlite::params![
                    env,
                    pt.concept_id,
                    pt.prober_id,
                    data.join(","),
                    pt.hits,
                    pt.misses,
                    unix_nanos(pt.created_at),
                ],
            )?;
            Ok(())
        })
    }

    fn load_prototypes(&self, env: &str) -> anyhow::Result<Vec<Prototype>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT concept_id, prober_id, data, hits, misses, created_at FROM prototypes WHERE env=? ORDER BY created_at",
            )?;
            let mut rows = stmt.query(rusqlite::params![env])?;
            let mut out: Vec<Prototype> = Vec::new();
            while let Some(row) = rows.next()? {
                let data: String = row.get(2)?;
                let ts: i64 = row.get(5)?;
                let mut pt = Prototype {
                    concept_id: row.get(0)?,
                    prober_id: row.get(1)?,
                    data: Vec::new(),
                    created_at: from_unix_nanos(ts),
                    hits: row.get(3)?,
                    misses: row.get(4)?,
                };
                for v in data.split(',') {
                    if let Ok(f) = v.trim().parse::<f64>() {
                        pt.data.push(f as f32);
                    }
                }
                out.push(pt);
            }
            Ok(out)
        })
    }

    fn append_revisions(&self, revs: &[Revision]) -> anyhow::Result<()> {
        if revs.is_empty() {
            return Ok(());
        }
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            {
                let mut stmt = tx.prepare(
                    "INSERT OR REPLACE INTO revisions(seq,scope,entity,version,at,kind,cause,source,anomaly,confidence,json) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                )?;
                for rev in revs {
                    let raw = to_json(rev);
                    stmt.execute(rusqlite::params![
                        rev.seq,
                        rev.scope,
                        rev.entity,
                        rev.version,
                        unix_nanos(rev.at),
                        rev.kind,
                        rev.cause,
                        rev.source,
                        rev.anomaly,
                        rev.confidence,
                        raw,
                    ])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// The history of one entity, oldest first. With `limit > 0` only the
    /// newest `limit` revisions are returned (still oldest first).
    fn load_revisions(&self, scope: &str, entity: &str, limit: i32) -> anyhow::Result<Vec<Revision>> {
        let mut q = "SELECT json FROM revisions WHERE scope=? AND entity=? ORDER BY version DESC".to_string();
        let mut args = vec![
            SqlValue::Text(scope.to_string()),
            SqlValue::Text(entity.to_string()),
        ];
        if limit > 0 {
            q.push_str(" LIMIT ?");
            args.push(SqlValue::Integer(limit as i64));
        }
        self.with_conn(|conn| {
            let mut out = Self::revisions_query(conn, &q, args)?;
            out.reverse();
            Ok(out)
        })
    }

    /// Every entity's history within one scope, oldest first (for concepts:
    /// used at startup to replay learned knowledge onto the freshly seeded
    /// graph).
    fn load_revisions_by_scope(&self, scope: &str, limit: i32) -> anyhow::Result<Vec<Revision>> {
        let mut q = "SELECT json FROM revisions WHERE scope=? ORDER BY seq ASC".to_string();
        let mut args = vec![SqlValue::Text(scope.to_string())];
        if limit > 0 {
            q = "SELECT json FROM (SELECT seq, json FROM revisions WHERE scope=? ORDER BY seq DESC LIMIT ?) ORDER BY seq ASC"
                .to_string();
            args.push(SqlValue::Integer(limit as i64));
        }
        self.with_conn(|conn| Self::revisions_query(conn, &q, args))
    }

    /// The newest revisions across all entities whose timestamp is at or after
    /// `since` (zero = any), oldest first, up to `limit`.
    fn load_recent_revisions(
        &self,
        since: DateTime<Utc>,
        limit: i32,
    ) -> anyhow::Result<Vec<Revision>> {
        let mut q = "SELECT json FROM revisions".to_string();
        let mut args: Vec<SqlValue> = Vec::new();
        if !is_zero_time(&since) {
            q.push_str(" WHERE at >= ?");
            args.push(SqlValue::Integer(unix_nanos(since)));
        }
        q.push_str(" ORDER BY seq DESC");
        if limit > 0 {
            q.push_str(" LIMIT ?");
            args.push(SqlValue::Integer(limit as i64));
        }
        self.with_conn(|conn| {
            let mut out = Self::revisions_query(conn, &q, args)?;
            out.reverse();
            Ok(out)
        })
    }

    /// Every stored goal. A row that no longer parses is skipped: one bad goal
    /// must not keep the memory from loading.
    fn load_goals(&self) -> anyhow::Result<Vec<Goal>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT json FROM goals ORDER BY updated_at DESC")?;
            let mut rows = stmt.query([])?;
            let mut out: Vec<Goal> = Vec::new();
            while let Some(row) = rows.next()? {
                let raw: String = row.get(0)?;
                if let Some(g) = parse_json::<Goal>(&raw)
                    && !g.id.is_empty()
                {
                    out.push(g);
                }
            }
            Ok(out)
        })
    }

    fn save_goal(&self, g: &Goal) -> anyhow::Result<()> {
        self.with_conn(|conn| {
            let raw = to_json(g);
            conn.execute(
                "INSERT INTO goals(id,kind,status,updated_at,json) VALUES(?,?,?,?,?)
		ON CONFLICT(id) DO UPDATE SET kind=excluded.kind, status=excluded.status, updated_at=excluded.updated_at, json=excluded.json",
                rusqlite::params![g.id, g.kind, g.status, unix_nanos(g.updated_at), raw],
            )?;
            Ok(())
        })
    }

    fn delete_goal(&self, id: &str) -> anyhow::Result<()> {
        self.with_conn(|conn| {
            conn.execute("DELETE FROM goals WHERE id=?", rusqlite::params![id])?;
            Ok(())
        })
    }

    /// Every stored semantic element.
    fn load_semantic_elements(&self) -> anyhow::Result<Vec<SemanticElement>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT json FROM semantic_elements ORDER BY updated_at DESC")?;
            let mut rows = stmt.query([])?;
            let mut out: Vec<SemanticElement> = Vec::new();
            while let Some(row) = rows.next()? {
                let raw: String = row.get(0)?;
                if let Some(el) = parse_json::<SemanticElement>(&raw)
                    && !el.key.is_empty()
                {
                    out.push(el);
                }
            }
            Ok(out)
        })
    }

    fn save_semantic_element(&self, el: &SemanticElement) -> anyhow::Result<()> {
        self.with_conn(|conn| {
            let raw = to_json(el);
            conn.execute(
                "INSERT INTO semantic_elements(key,kind,tier,importance,updated_at,json) VALUES(?,?,?,?,?,?)
		ON CONFLICT(key) DO UPDATE SET kind=excluded.kind, tier=excluded.tier, importance=excluded.importance, updated_at=excluded.updated_at, json=excluded.json",
                rusqlite::params![el.key, el.kind, el.tier, el.importance, unix_nanos(el.updated_at), raw],
            )?;
            Ok(())
        })
    }

    fn delete_semantic_element(&self, key: &str) -> anyhow::Result<()> {
        self.with_conn(|conn| {
            conn.execute("DELETE FROM semantic_elements WHERE key=?", rusqlite::params![key])?;
            Ok(())
        })
    }
}

/// Open (or create) a SQLite-backed store at `path` (`":memory:"` allowed).
pub fn open_sqlite_store(path: &str) -> anyhow::Result<SQLiteStore> {
    SQLiteStore::open(path)
}

/// A shared store handle (the engine owns its store as `Arc<dyn Store>`).
pub fn open_sqlite_store_shared(path: &str) -> anyhow::Result<Arc<dyn Store>> {
    Ok(Arc::new(SQLiteStore::open(path)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> SQLiteStore {
        SQLiteStore::open(":memory:").expect("open memory store")
    }

    #[test]
    fn save_catalog_roundtrip_and_skip() {
        let s = store();
        let g = Graph::new();
        g.add_concept(Concept {
            id: "a".into(),
            name: "A".into(),
            description: "first".into(),
            kind: KIND_ROOT.into(),
            prior: 0.9,
            false_positive: 0.4,
            ..Default::default()
        });
        g.add_concept(Concept { id: "b".into(), name: "B".into(), ..Default::default() });
        g.add_edge("a", "b", REL_IS_A, 0.9, HashMap::new());
        s.save_catalog(&g).expect("save");

        let (n_concepts, n_edges, name, prior, fp, json): (i64, i64, String, f64, f64, String) =
            s.with_conn(|conn| {
                let n_concepts: i64 =
                    conn.query_row("SELECT COUNT(*) FROM concepts", [], |r| r.get(0))?;
                let n_edges: i64 = conn.query_row("SELECT COUNT(*) FROM edges", [], |r| r.get(0))?;
                let (name, prior, fp, json): (String, f64, f64, String) = conn.query_row(
                    "SELECT name, prior, false_positive, json FROM concepts WHERE id='a'",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?;
                Ok((n_concepts, n_edges, name, prior, fp, json))
            })
            .expect("read back");
        assert_eq!(n_concepts, 2);
        assert_eq!(n_edges, 1);
        assert_eq!(name, "A");
        assert_eq!(prior, 0.9);
        assert_eq!(fp, 0.4);
        let c: Concept = serde_json::from_str(&json).expect("json");
        assert_eq!(c.id, "a");
        assert_eq!(c.kind, KIND_ROOT);

        let (from, to, rel, optional, meta): (String, String, String, i64, String) =
            s.with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT from_concept, to_concept, relation, optional, meta FROM edges",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )?)
            })
            .expect("edge row");
        assert_eq!((from.as_str(), to.as_str(), rel.as_str()), ("a", "b", REL_IS_A));
        assert_eq!(optional, 0);
        assert_eq!(meta, "null");

        // Saving again with the same counts skips the rewrite.
        s.save_catalog(&g).expect("save again");
        // A changed graph replaces edges.
        g.remove_edge("a", "b", REL_IS_A);
        s.save_catalog(&g).expect("save changed");
        let n_edges: i64 = s
            .with_conn(|conn| Ok(conn.query_row("SELECT COUNT(*) FROM edges", [], |r| r.get(0))?))
            .expect("count");
        assert_eq!(n_edges, 0);
    }

    #[test]
    fn learned_only_keeps_ways_and_commands() {
        let s = store();
        let l = Learned { successes: 3.0, failures: 1.0, ..Default::default() };
        s.save_learned("1920x1080", "act.open|means>act.click", l).expect("save");
        s.save_learned("1920x1080", "act.close|done-by>act.key:q", l).expect("save");
        s.save_learned("1920x1080", "desktop.window|probed-by>pixel", l).expect("save");
        s.save_learned("other", "act.open|means>act.click", l).expect("save");
        let map = s.load_learned("1920x1080").expect("load");
        assert_eq!(map.len(), 2);
        assert!(map.contains_key("act.open|means>act.click"));
        assert!(map.contains_key("act.close|done-by>act.key:q"));
        let got = map.get("act.open|means>act.click").expect("row");
        assert_eq!(got.successes, 3.0);
        assert_eq!(got.failures, 1.0);
        assert!(got.updated_at.timestamp() > 0);
        // Upsert replaces.
        s.save_learned("1920x1080", "act.open|means>act.click", Learned { successes: 5.0, failures: 2.0, ..Default::default() })
            .expect("upsert");
        let map = s.load_learned("1920x1080").expect("load");
        assert_eq!(map["act.open|means>act.click"].successes, 5.0);
    }

    #[test]
    fn env_stats_roundtrip() {
        let s = store();
        assert!(s.load_env_stats("e1").expect("load").is_empty());
        s.save_env_stat("e1", "desktop.color", 255.0).expect("save");
        s.save_env_stat("e1", "desktop.color", 300.0).expect("upsert");
        let stats = s.load_env_stats("e1").expect("load");
        assert_eq!(stats.get("desktop.color"), Some(&300.0));
        assert!(s.load_env_stats("e2").expect("load").is_empty());
    }

    #[test]
    fn facts_roundtrip_skip_expired_and_unparsable() {
        let s = store();
        let f = MemoryFact {
            key: "de".into(),
            concept_id: "kde".into(),
            value: serde_json::json!("kde"),
            confidence: 0.9,
            source: "observe".into(),
            updated_at: Utc::now(),
            expires_at: zero_time(),
        };
        s.save_fact("env", &f).expect("save");
        let expired = MemoryFact {
            key: "old".into(),
            expires_at: Utc::now() - chrono::Duration::hours(1),
            ..f.clone()
        };
        s.save_fact("env", &expired).expect("save");
        // An unparsable row is skipped, not an error.
        s.with_conn(|conn| {
            conn.execute(
                "INSERT INTO facts(env,key,fact,updated_at) VALUES(?,?,?,?)",
                rusqlite::params!["env", "broken", "{not json", 0],
            )?;
            Ok(())
        })
        .expect("insert");
        let facts = s.load_facts("env").expect("load");
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].key, "de");
        assert_eq!(facts[0].value, serde_json::json!("kde"));
        s.delete_fact("env", "de").expect("delete");
        assert!(s.load_facts("env").expect("load").is_empty());
    }

    #[test]
    fn scores_roundtrip() {
        let s = store();
        let score = ProberScore {
            prober_id: "pixel.regions".into(),
            concept_id: "desktop.window".into(),
            source: "runtime".into(),
            tp: 4,
            fp: 1,
            fn_count: 2,
            runs: 3,
            total_latency: Duration::from_millis(30),
            samples: 7,
            updated_at: Utc::now(),
        };
        s.save_score(&score).expect("save");
        let list = s.load_scores().expect("load");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].prober_id, "pixel.regions");
        assert_eq!(list[0].fn_count, 2);
        assert_eq!(list[0].total_latency, Duration::from_millis(30));
        assert_eq!(list[0].samples, 7);
        // Upsert on the primary key.
        let mut changed = score.clone();
        changed.tp = 9;
        s.save_score(&changed).expect("upsert");
        let list = s.load_scores().expect("load");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].tp, 9);
    }

    #[test]
    fn episodes_roundtrip_newest_first() {
        let s = store();
        let base = Utc::now();
        for (i, name) in ["one", "two", "three"].iter().enumerate() {
            let ep = EpisodeRecord {
                id: format!("ep-{i}"),
                task_id: "t".into(),
                target: "desktop.window".into(),
                action: "act.open".into(),
                status: (*name).to_string(),
                attempts: i as i32,
                started_at: base + chrono::Duration::seconds(i as i64),
                ended_at: base + chrono::Duration::seconds(i as i64 + 1),
                duration: Duration::from_millis(10),
                detail: if i == 0 { Some(serde_json::json!({"note": "x"})) } else { None },
            };
            s.append_episode(&ep).expect("append");
        }
        let list = s.list_episodes(0).expect("list");
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].id, "ep-2", "newest first");
        assert_eq!(list[2].id, "ep-0");
        assert_eq!(list[2].detail, Some(serde_json::json!({"note": "x"})));
        assert_eq!(list[0].detail, None);
        assert_eq!(list[0].duration, Duration::from_millis(10));
        assert_eq!(s.list_episodes(1).expect("list").len(), 1);
    }

    #[test]
    fn prototypes_roundtrip() {
        let s = store();
        let pt = Prototype {
            concept_id: "desktop.window".into(),
            prober_id: "pixel.icons".into(),
            data: vec![0.5, 0.25, 1.0],
            created_at: Utc::now(),
            hits: 3,
            misses: 1,
        };
        s.save_prototype("env", &pt).expect("save");
        let list = s.load_prototypes("env").expect("load");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].concept_id, "desktop.window");
        assert_eq!(list[0].data, vec![0.5f32, 0.25, 1.0]);
        assert_eq!(list[0].hits, 3);
        assert_eq!(list[0].misses, 1);
        assert!(s.load_prototypes("other").expect("load").is_empty());
    }

    fn rev(seq: i64, scope: &str, entity: &str, version: i64, at: DateTime<Utc>) -> Revision {
        Revision {
            seq,
            scope: scope.into(),
            entity: entity.into(),
            version,
            at,
            kind: REV_UPDATED.into(),
            ..Default::default()
        }
    }

    #[test]
    fn revisions_roundtrip_and_order() {
        let s = store();
        s.append_revisions(&[]).expect("empty");
        let t0 = Utc::now() - chrono::Duration::seconds(10);
        let revs = vec![
            rev(1, REV_SCOPE_CONCEPT, "c1", 1, t0),
            rev(2, REV_SCOPE_CONCEPT, "c1", 2, t0 + chrono::Duration::seconds(1)),
            rev(3, REV_SCOPE_CONCEPT, "c2", 1, t0 + chrono::Duration::seconds(2)),
        ];
        s.append_revisions(&revs).expect("append");
        // Idempotent re-append.
        s.append_revisions(&revs).expect("re-append");

        let c1 = s.load_revisions(REV_SCOPE_CONCEPT, "c1", 0).expect("load");
        assert_eq!(c1.len(), 2);
        assert_eq!(c1[0].version, 1, "oldest first");
        assert_eq!(c1[1].version, 2);
        let newest = s.load_revisions(REV_SCOPE_CONCEPT, "c1", 1).expect("load");
        assert_eq!(newest.len(), 1);
        assert_eq!(newest[0].version, 2);
        assert!(s.load_revisions(REV_SCOPE_CONCEPT, "missing", 0).expect("load").is_empty());

        let all = s.load_revisions_by_scope(REV_SCOPE_CONCEPT, 0).expect("load");
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].seq, 1);
        assert_eq!(all[2].seq, 3);
        let limited = s.load_revisions_by_scope(REV_SCOPE_CONCEPT, 2).expect("load");
        assert_eq!(limited.len(), 2);
        assert_eq!(limited[0].seq, 2, "the newest two, oldest first");
        assert_eq!(limited[1].seq, 3);
        assert!(s.load_revisions_by_scope("other", 0).expect("load").is_empty());

        let recent = s.load_recent_revisions(zero_time(), 0).expect("load");
        assert_eq!(recent.len(), 3);
        assert_eq!(recent[0].seq, 1, "oldest first");
        let since = t0 + chrono::Duration::seconds(2);
        let recent = s.load_recent_revisions(since, 0).expect("load");
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].seq, 3);
        let recent = s.load_recent_revisions(zero_time(), 2).expect("load");
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].seq, 2);
        assert_eq!(recent[1].seq, 3);
    }

    #[test]
    fn goals_and_semantic_elements_roundtrip() {
        let s = store();
        assert!(s.load_goals().expect("load").is_empty());
        let g = Goal {
            id: "goal-1".into(),
            kind: GOAL_LONG_TERM.into(),
            status: GOAL_ACTIVE.into(),
            title: "organize my files".into(),
            updated_at: Utc::now(),
            ..Default::default()
        };
        s.save_goal(&g).expect("save");
        let list = s.load_goals().expect("load");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "organize my files");
        assert_eq!(list[0].kind, GOAL_LONG_TERM);
        s.delete_goal("goal-1").expect("delete");
        assert!(s.load_goals().expect("load").is_empty());

        assert!(s.load_semantic_elements().expect("load").is_empty());
        let el = SemanticElement {
            key: "pref:dark".into(),
            kind: "preference".into(),
            text: "dark theme".into(),
            importance: 0.8,
            tier: "long-term".into(),
            updated_at: Utc::now(),
            ..Default::default()
        };
        s.save_semantic_element(&el).expect("save");
        let list = s.load_semantic_elements().expect("load");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].key, "pref:dark");
        s.delete_semantic_element("pref:dark").expect("delete");
        assert!(s.load_semantic_elements().expect("load").is_empty());
    }

    #[test]
    fn closed_store_reports_an_error() {
        let s = store();
        s.close().expect("close");
        assert!(s.load_learned("env").is_err());
        assert!(s.close().is_ok(), "closing twice is harmless");
    }

    #[test]
    fn open_creates_parent_directory() {
        let dir = std::env::temp_dir().join(format!("th-store-test-{}", std::process::id()));
        let path = dir.join("nested").join("concept-space.db");
        let _ = std::fs::remove_dir_all(&dir);
        let s = SQLiteStore::open(path.to_str().expect("utf8")).expect("open");
        s.save_env_stat("e", "k", 1.0).expect("save");
        s.close().expect("close");
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
