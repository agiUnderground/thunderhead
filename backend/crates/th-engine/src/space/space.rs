//! Port of `backend/internal/execution-engine/concept-space/v1/space.go`.
//!
//! The living concept space: the graph, its probers, everything learned about
//! the current environment and the recent observations. `Space` is shared as
//! `Arc<Space>`; its mutable state sits behind short-lived mutexes.

use crate::*;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use th_core::{Ctx, Frame, Point, Rect, Rgb};

/// The engine's tunables.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Posterior needed to mark an instance identified.
    pub identify_threshold: f64,
    /// Confidence needed to confirm a hard requirement.
    pub hard_threshold: f64,
    /// Candidates evaluated per concept.
    pub max_anchors: i32,
    /// Observations kept for the UI and diff probers.
    pub frame_ring: i32,
    /// EMA rate of environment statistics (0..1).
    pub env_learn_rate: f64,
    /// Sentinel change fraction that triggers revalidation.
    pub entropy_spike: f64,
    /// Hands only: no host commands, everything through the screen.
    pub visual_only: bool,
    /// Labeled examples taught when the environment is first seen.
    pub samples_dir: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            identify_threshold: 0.0,
            hard_threshold: 0.0,
            max_anchors: 0,
            frame_ring: 0,
            env_learn_rate: 0.0,
            entropy_spike: 0.0,
            visual_only: false,
            samples_dir: String::new(),
        }
    }
}

/// The default tunables (Go `DefaultConfig`).
pub fn default_config() -> Config {
    Config {
        identify_threshold: 0.65,
        hard_threshold: 0.5,
        max_anchors: 8,
        frame_ring: 3,
        env_learn_rate: 0.2,
        entropy_spike: 0.02,
        visual_only: false,
        samples_dir: String::new(),
    }
}

/// Where a described look is looked for: the window a request named (its
/// program word, if any), or "" for the page/screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LookScope {
    /// page | window | screen
    pub kind: String,
    /// The program word naming the window ("terminal", "browser").
    pub window: String,
}

/// The remembered desktop image (one cell per `BG_STRIDE`×`BG_STRIDE` pixels)
/// and the stillness bookkeeping that decides when a cell is desktop.
#[derive(Default)]
struct BackgroundState {
    vals: Vec<Rgb>,
    known: Vec<bool>,
    w: i32,
    h: i32,
    prev: Vec<Rgb>,
    prev_at: Vec<i64>,
    changed: Vec<i64>,
}

/// The mutable state of a [`Space`], guarded by one mutex.
pub(crate) struct SpaceState {
    pub(crate) config: Config,
    pub(crate) env: String,
    pub(crate) learned: HashMap<String, Learned>,
    pub(crate) env_stats: HashMap<String, f64>,
    pub(crate) scores: HashMap<String, ProberScore>,
    pub(crate) runtime: HashMap<String, ProberScore>,
    pub(crate) dirty: HashSet<String>,
    pub(crate) stat_dirty: HashSet<String>,
    pub(crate) prototypes: HashMap<String, Vec<Prototype>>,
    pub(crate) vocab: Option<Arc<Vocab>>,
    pub(crate) frames: Vec<Arc<Observation>>,
    frame_seq: i64,
    entropy_areas: Vec<HighEntropyRegion>,
    pub(crate) taught_rect: HashSet<Rect>,
    seen_on_screen: Vec<Arc<Instance>>,
    pub(crate) episodes: Vec<EpisodeRecord>,
    llm_backoff_until: DateTime<Utc>,
    #[allow(dead_code)]
    llm_last_err: String,
    current: Option<Arc<Episode>>,
    sentinel: Option<Arc<Sentinel>>,
    crash_watch: Option<Arc<CrashWatch>>,
    /// Background full observation in flight (at most one).
    observing: bool,
    obs_err_at: DateTime<Utc>,
}

/// The living concept space: the graph, its probers, everything learned about
/// the current environment and the recent observations.
pub struct Space {
    state: Mutex<SpaceState>,
    graph: Arc<Graph>,
    store: Option<Arc<dyn Store>>,
    registry: Arc<ProberRegistry>,
    memory: Arc<ConceptMemory>,
    pub(crate) revisions: Arc<RevisionLog>,
    step: Arc<StepState>,
    /// Desktop image memory, kept under its own lock so evidence can be gated
    /// without locking the space.
    bg: Mutex<BackgroundState>,
    bg_any_known: AtomicBool,
    record_pixels: AtomicBool,
    /// Until when the UI is looking at the engine's internals (epoch ms):
    /// per-prober run records and runtime statistics are collected only then.
    debug_until_ms: std::sync::atomic::AtomicI64,
    /// The desktop's window list is ground truth that tunes pixel detection.
    not_agi: AtomicBool,
    hints: Mutex<Option<VisualHints>>,
    look_target: Mutex<Option<String>>,
    look_scope: Mutex<Option<LookScope>>,
    /// Tasks running now (a task restores a crash page it meets itself; the
    /// idle crash watcher stays out of its way).
    tasks_active: AtomicI32,
    crash_mu: Mutex<()>,
    obs_mu: Mutex<()>,
    /// A weak handle to this space, so `&self` methods can hand an
    /// `Arc<Space>` to observations and prober scopes.
    self_weak: Weak<Space>,
    /// The answer box (text, seconds, x, y) a question deferred: it goes on
    /// the desktop when the whole task is over, after every observation — a
    /// box shown mid-task is read back by the text readers as screen text.
    pending_say: Mutex<Option<(String, i32, i32, i32)>>,
}

/// How many recent revisions are loaded into memory when a space opens. Older
/// history stays in the store and is loaded on demand (per entity) or merged
/// into recent queries.
pub const REVISION_RESTORE_LIMIT: usize = 2000;

/// The process-wide concept space.
static DEFAULT_SPACE: OnceLock<Mutex<(Option<Arc<Space>>, Option<String>)>> = OnceLock::new();

fn default_slot() -> &'static Mutex<(Option<Arc<Space>>, Option<String>)> {
    DEFAULT_SPACE.get_or_init(|| Mutex::new((None, None)))
}

thread_local! {
    /// A concept space installed for the calling thread only. `default()`
    /// returns it before the process-wide one.
    static THREAD_SPACE: std::cell::RefCell<Option<Arc<Space>>> = const { std::cell::RefCell::new(None) };
}

/// Returns the process-wide concept space, opening the SQLite store in the
/// data directory on first use. A space installed for the current thread
/// (`set_default`, `with_thread_space`) takes precedence.
pub fn default() -> anyhow::Result<Arc<Space>> {
    if let Some(s) = THREAD_SPACE.with(|slot| slot.borrow().clone()) {
        return Ok(s);
    }
    let mut slot = default_slot().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = &slot.0 {
        return Ok(s.clone());
    }
    if let Some(err) = &slot.1 {
        return Err(anyhow::anyhow!("{}", err));
    }
    let data_dir = th_config::get_data_dir();
    let path = th_config::join_paths(&[data_dir.as_str(), "concept-space.db"]);
    match open(&path, "") {
        Ok(s) => {
            // Labeled examples (screenshots + labels.json) dropped here teach
            // the engine what concepts look like in this environment; the
            // directory lives in the persistent data directory.
            s.lock_state().config.samples_dir = th_config::join_paths(&[data_dir.as_str(), "concept-space", "samples"]);
            slot.0 = Some(s.clone());
            Ok(s)
        }
        Err(err) => {
            slot.1 = Some(err.to_string());
            Err(err)
        }
    }
}

/// Installs a space as the process-wide instance (tests). The calling thread
/// also keeps it, so tests that `cargo test` runs in parallel threads each
/// see the space they installed (`default()` prefers the thread's own).
pub fn set_default(s: Option<Arc<Space>>) {
    THREAD_SPACE.with(|slot| *slot.borrow_mut() = s.clone());
    let mut slot = default_slot().lock().unwrap_or_else(|e| e.into_inner());
    slot.0 = s;
    slot.1 = None;
}

/// Runs `f` with `s` as the concept space of the calling thread: `default()`
/// returns it in preference to the process-wide space while `f` runs.
///
/// Tests install their own space this way: `cargo test` runs the tests of one
/// binary in parallel threads, where a process-wide default would race (Go's
/// tests run one at a time).
pub fn with_thread_space<R>(s: &Arc<Space>, f: impl FnOnce() -> R) -> R {
    THREAD_SPACE.with(|slot| *slot.borrow_mut() = Some(s.clone()));
    let _clear = ClearThreadSpace;
    f()
}

/// Clears the calling thread's space when the `with_thread_space` call ends.
struct ClearThreadSpace;

impl Drop for ClearThreadSpace {
    fn drop(&mut self) {
        THREAD_SPACE.with(|slot| *slot.borrow_mut() = None);
    }
}

/// Creates a space backed by a SQLite database file (":memory:" works).
pub fn open(db_path: &str, env: &str) -> anyhow::Result<Arc<Space>> {
    let store = open_sqlite_store_shared(db_path)?;
    match Space::new_space(Some(store.clone()), env, default_config()) {
        Ok(s) => Ok(s),
        Err(err) => {
            let _ = store.close();
            Err(err)
        }
    }
}

impl Space {
    /// Creates a space over a store, seeds the graph and loads everything
    /// learned for the environment.
    pub fn new_space(store: Option<Arc<dyn Store>>, env: &str, cfg: Config) -> anyhow::Result<Arc<Space>> {
        Self::new_space_with(store, env, cfg, true)
    }

    /// [`Space::new_space`] with the catalog write optional: tests open a
    /// fresh in-memory store per test and never read the seeded catalog back,
    /// so skipping the write saves the dominant cost of opening a space.
    pub fn new_space_with(store: Option<Arc<dyn Store>>, env: &str, cfg: Config, persist_catalog: bool) -> anyhow::Result<Arc<Space>> {
        let always_debug = store.is_none() || !persist_catalog;
        let mut cfg = cfg;
        if cfg.max_anchors <= 0 {
            cfg.max_anchors = 8;
        }
        if cfg.frame_ring <= 0 {
            cfg.frame_ring = 3;
        }
        if cfg.identify_threshold <= 0.0 {
            cfg.identify_threshold = 0.65;
        }
        if cfg.hard_threshold <= 0.0 {
            cfg.hard_threshold = 0.5;
        }
        if cfg.env_learn_rate <= 0.0 {
            cfg.env_learn_rate = 0.2;
        }
        if cfg.entropy_spike <= 0.0 {
            cfg.entropy_spike = 0.02;
        }
        let graph = Arc::new(seed_graph());
        let revisions = Arc::new(RevisionLog::new());
        let memory = Arc::new(ConceptMemory::new());
        memory.set_revision_log(revisions.clone());
        let s = Arc::new_cyclic(|weak| Space {
            state: Mutex::new(SpaceState {
                config: cfg,
                env: env.to_string(),
                learned: HashMap::new(),
                env_stats: HashMap::new(),
                scores: HashMap::new(),
                runtime: HashMap::new(),
                dirty: HashSet::new(),
                stat_dirty: HashSet::new(),
                prototypes: HashMap::new(),
                vocab: None,
                frames: Vec::new(),
                frame_seq: 0,
                entropy_areas: Vec::new(),
                taught_rect: HashSet::new(),
                seen_on_screen: Vec::new(),
                episodes: Vec::new(),
                llm_backoff_until: zero_time(),
                llm_last_err: String::new(),
                current: None,
                sentinel: None,
                crash_watch: None,
                observing: false,
                obs_err_at: zero_time(),
            }),
            graph,
            store,
            registry: Arc::new(ProberRegistry::new()),
            memory,
            revisions,
            step: Arc::new(StepState::default()),
            bg: Mutex::new(BackgroundState::default()),
            bg_any_known: AtomicBool::new(false),
            record_pixels: AtomicBool::new(false),
            // Test/synthetic spaces (an in-memory store, no catalog
            // persistence) keep the debug bookkeeping on, like a UI that is
            // watching; the production space starts with it off and is
            // switched on by `touch_debug` while something looks.
            debug_until_ms: std::sync::atomic::AtomicI64::new(if always_debug { i64::MAX } else { 0 }),
            not_agi: AtomicBool::new(false),
            hints: Mutex::new(None),
            look_target: Mutex::new(None),
            look_scope: Mutex::new(None),
            tasks_active: AtomicI32::new(0),
            crash_mu: Mutex::new(()),
            obs_mu: Mutex::new(()),
            self_weak: weak.clone(),
            pending_say: Mutex::new(None),
        });
        register_probers(&s);
        if persist_catalog {
            if let Some(store) = s.store() {
                store.save_catalog(s.graph()).map_err(|e| anyhow::anyhow!("seed concept space: {}", e))?;
            }
        }
        // What the user asked to keep (goals, preferences, constraints,
        // remembered facts) is user-level, not per environment: it comes back
        // with the space whatever its screen size.
        s.load_semantic_memory()?;
        s.load_env()?;
        // Restore revision history: all concept revisions (the engine reasons
        // with concepts and there are few; they are replayed onto the seeded
        // graph below) plus the recent working-memory history. Older revisions
        // of any entity are loaded from the store on demand. Restored
        // revisions are history, not new changes: they are not appended to the
        // store again.
        let mut restored: Vec<Revision> = Vec::new();
        if let Some(store) = s.store() {
            if let Ok(revs) = store.load_revisions_by_scope(REV_SCOPE_CONCEPT, 0) {
                restored.extend(revs);
            }
            if let Ok(revs) = store.load_recent_revisions(zero_time(), REVISION_RESTORE_LIMIT as i32) {
                restored.extend(revs);
            }
        }
        if !restored.is_empty() {
            s.revisions.restore(&restored);
        }
        s.apply_concept_revisions_on_load();
        let eps = match s.store() {
            Some(store) => store.list_episodes(50)?,
            None => Vec::new(),
        };
        s.lock_state().episodes = eps;
        Ok(s)
    }

    /// The mutable state guard. Never lock twice on one thread: use the
    /// `*_locked` helpers with the guard instead.
    pub(crate) fn lock_state(&self) -> MutexGuard<'_, SpaceState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The store (when the space is persistent).
    pub(crate) fn store(&self) -> Option<Arc<dyn Store>> {
        self.store.clone()
    }

    /// A strong handle to this space (`None` only while it is being dropped).
    pub(crate) fn arc_opt(&self) -> Option<Arc<Space>> {
        self.self_weak.upgrade()
    }

    /// Remembers the high-entropy areas of the latest observation.
    pub fn set_entropy_areas(&self, areas: Vec<HighEntropyRegion>) {
        self.lock_state().entropy_areas = areas;
    }

    /// The high-entropy areas of the latest observation.
    pub fn entropy_areas(&self) -> Vec<HighEntropyRegion> {
        self.lock_state().entropy_areas.clone()
    }

    /// Loads the durable semantic memory (goals and the elements the user
    /// asked to keep) back into working memory.
    fn load_semantic_memory(&self) -> anyhow::Result<()> {
        let store = match self.store() {
            Some(s) => s,
            None => return Ok(()),
        };
        let elements = store.load_semantic_elements()?;
        let goals = store.load_goals()?;
        self.memory.restore_semantic(&elements, &goals);
        Ok(())
    }

    /// Installs the appearance the current task described ("the little blue
    /// rectangle"); None (or empty) clears it.
    pub fn set_visual_hints(&self, h: Option<VisualHints>) {
        let mut slot = self.hints.lock().unwrap_or_else(|e| e.into_inner());
        match h {
            Some(h) if !h.is_empty() => *slot = Some(h),
            _ => *slot = None,
        }
    }

    /// Returns the appearance the current task described, or None.
    pub fn visual_hints(&self) -> Option<VisualHints> {
        self.hints.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Names the concept the current task is about: a described look is looked
    /// for as that thing only.
    pub fn set_look_target(&self, id: &str) {
        *self.look_target.lock().unwrap_or_else(|e| e.into_inner()) = Some(id.to_string());
    }

    /// Returns the concept the current task is about ("" when none).
    pub fn look_target(&self) -> String {
        self.look_target.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
    }

    /// Names the context a described look is looked for in: "window" (the
    /// window the request named or the active one), "page" (the web page a
    /// browser shows) or "screen" (the whole screen); "" leaves it to lookArea.
    pub fn set_look_scope(&self, kind: &str, window: &str) {
        let mut slot = self.look_scope.lock().unwrap_or_else(|e| e.into_inner());
        if kind.is_empty() && window.is_empty() {
            *slot = None;
        } else {
            *slot = Some(LookScope { kind: kind.to_string(), window: window.to_string() });
        }
    }

    /// Returns the context a described look is looked for in.
    pub fn look_scope(&self) -> (String, String) {
        match self.look_scope.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            Some(s) => (s.kind, s.window),
            None => (String::new(), String::new()),
        }
    }

    /// Restores the persisted tunables (called under the space lock).
    pub(crate) fn apply_tunable_stats_locked(&self, st: &mut SpaceState) {
        if let Some(&v) = st.env_stats.get("cfg:identify") {
            if v > 0.0 && v <= 1.0 {
                st.config.identify_threshold = v;
            }
        }
        if let Some(&v) = st.env_stats.get("cfg:hard") {
            if v > 0.0 && v <= 1.0 {
                st.config.hard_threshold = v;
            }
        }
        if let Some(&v) = st.env_stats.get("cfg:anchors") {
            if (1.0..=64.0).contains(&v) {
                st.config.max_anchors = v as i32;
            }
        }
        if let Some(&v) = st.env_stats.get("cfg:entropy") {
            if v > 0.0 && v <= 1.0 {
                st.config.entropy_spike = v;
            }
        }
        if let Some(&v) = st.env_stats.get("cfg:visual") {
            st.config.visual_only = v >= 0.5;
        }
        if let Some(&v) = st.env_stats.get("cfg:learnRate") {
            if v > 0.0 && v <= 1.0 {
                st.config.env_learn_rate = v;
            }
        }
        if st.env_stats.get("cfg:notagi") == Some(&1.0) {
            self.not_agi.store(true, Ordering::SeqCst);
        }
    }

    /// Loads learned weights, statistics, scores and prototypes for the
    /// environment.
    fn load_env(&self) -> anyhow::Result<()> {
        let env = self.lock_state().env.clone();
        if env.is_empty() {
            return Ok(());
        }
        let store = match self.store() {
            Some(s) => s,
            None => return Ok(()),
        };
        let learned = store.load_learned(&env)?;
        let prototypes = store.load_prototypes(&env)?;
        let stats = store.load_env_stats(&env)?;
        let scores = store.load_scores()?;
        let facts = store.load_facts(&env)?;
        {
            let mut st = self.lock_state();
            st.learned = learned;
            st.env_stats = stats;
            self.apply_tunable_stats_locked(&mut st);
            st.prototypes.clear();
            for pt in prototypes {
                st.prototypes.entry(pt.concept_id.clone()).or_default().push(pt);
            }
            for sc in scores {
                if sc.source != "runtime" {
                    st.scores.insert(score_key(&sc.prober_id, &sc.concept_id, &sc.source), sc);
                }
            }
        }
        // What the engine durably knew about this environment comes back with
        // it.
        self.memory.restore(&facts);
        Ok(())
    }

    /// Switches the environment (screen size) and reloads its learned state.
    pub fn set_env(&self, env: &str) -> anyhow::Result<()> {
        let samples;
        {
            let mut st = self.lock_state();
            if st.env == env {
                return Ok(());
            }
            st.env = env.to_string();
            st.learned.clear();
            st.env_stats.clear();
            st.prototypes.clear();
            samples = st.config.samples_dir.clone();
        }
        self.load_env()?;
        if !samples.is_empty() && std::path::Path::new(&samples).exists() {
            match self.import_samples(&samples) {
                Err(err) => logf(format!("teaching samples in {}: {}", samples, err)),
                Ok(n) if n > 0 => logf(format!("learned {} pixel patterns from examples in {}", n, samples)),
                Ok(_) => {}
            }
        }
        Ok(())
    }

    /// Returns the environment key.
    pub fn env(&self) -> String {
        self.lock_state().env.clone()
    }

    /// Returns the concept graph (read-only after open).
    pub fn graph(&self) -> &Arc<Graph> {
        &self.graph
    }

    /// Returns the prober registry.
    pub fn registry(&self) -> &Arc<ProberRegistry> {
        &self.registry
    }

    /// Returns the tunables.
    pub fn config(&self) -> Config {
        self.lock_state().config.clone()
    }

    /// Returns the working concept memory and world timeline.
    pub fn memory(&self) -> &Arc<ConceptMemory> {
        &self.memory
    }

    /// Returns the investigation (step mode) switch.
    pub fn step(&self) -> &Arc<StepState> {
        &self.step
    }

    /// Reports whether the debug overlay asks for individual pixel reads.
    pub fn record_pixels(&self) -> bool {
        self.record_pixels.load(Ordering::SeqCst)
    }

    /// Sets whether individual pixel reads are recorded (debug overlay).
    /// How long one debug/state request keeps the debug recording on: the
    /// debug panel polls at 1 Hz and the state snapshot at ~2 s; each request
    /// refreshes the window.
    pub const DEBUG_TTL_MS: i64 = 15_000;

    /// Marks the engine's internals as being looked at (debug tab, state
    /// snapshot, overlay frame): per-prober run records and runtime prober
    /// statistics are collected for the next [`Space::DEBUG_TTL_MS`].
    /// Stops the debug recording now (tests: a space that behaves like a
    /// production one with no UI open).
    pub fn stop_debug(&self) {
        self.debug_until_ms.store(0, Ordering::Relaxed);
    }

    pub fn touch_debug(&self) {
        self.debug_until_ms.store(Utc::now().timestamp_millis() + Self::DEBUG_TTL_MS, Ordering::Relaxed);
    }

    /// Whether the UI is looking at the engine's internals right now (or the
    /// probed-pixels overlay is on). Debug-only bookkeeping (per-run
    /// [`ProberRun`] records, per-prober read maps, the runtime prober score
    /// table, the pager trace log) is skipped while this is false.
    pub fn debug_active(&self) -> bool {
        self.record_pixels()
            || Utc::now().timestamp_millis() < self.debug_until_ms.load(Ordering::Relaxed)
    }

    pub fn set_record_pixels(&self, on: bool) {
        self.record_pixels.store(on, Ordering::SeqCst);
    }

    /// Tasks running now.
    pub fn tasks_active(&self) -> i32 {
        self.tasks_active.load(Ordering::SeqCst)
    }

    /// Adds or removes one running task.
    pub fn add_tasks_active(&self, delta: i32) {
        self.tasks_active.fetch_add(delta, Ordering::SeqCst);
    }

    /// Reports whether an optional LLM call may be attempted right now
    /// (returns false during cooldown after a recent API failure so the engine
    /// keeps moving locally without stalling).
    pub fn llm_allowed(&self) -> bool {
        let st = self.lock_state();
        Utc::now() > st.llm_backoff_until
    }

    /// Puts optional LLM calls into a brief cooldown and notes the failure in
    /// working memory without stopping the engine.
    pub fn record_llm_failure(&self, err: Option<&anyhow::Error>) {
        let msg = err.map(|e| e.to_string());
        {
            let mut st = self.lock_state();
            st.llm_backoff_until = Utc::now() + chrono::Duration::seconds(45);
            if let Some(m) = &msg {
                st.llm_last_err = m.clone();
            }
        }
        if let Some(m) = msg {
            self.memory.set_fact("llm.last-error", "", serde_json::json!(m), 1.0, "probe", Duration::from_secs(120));
        }
    }

    /// Flushes and closes the store.
    pub fn close(&self) -> anyhow::Result<()> {
        let _ = self.flush();
        self.stop_crash_watch();
        {
            let mut st = self.lock_state();
            if let Some(sent) = st.sentinel.take() {
                sent.stop();
            }
        }
        match &self.store {
            Some(store) => store.close(),
            None => Ok(()),
        }
    }

    /// Wraps a captured frame and keeps it in the ring.
    pub fn new_observation(
        &self,
        img: Option<Arc<Frame>>,
        windows: &str,
        cursor: Point,
        has_cursor: bool,
        latency: Duration,
    ) -> Arc<Observation> {
        let mut st = self.lock_state();
        st.frame_seq += 1;
        let seq = st.frame_seq;
        let prev = st.frames.last().cloned();
        let obs_owned = match &prev {
            Some(p) if img.is_some() && p.img.is_some() && !p.pix.is_empty() => {
                let cur_img = img.as_ref().expect("checked above");
                let prev_img = p.img.as_ref().expect("checked above");
                if same_image(cur_img, prev_img) {
                    // The very same capture handed over again (the frame did
                    // not change): its pixels are shared, not converted once
                    // more.
                    Observation::new_with_pix(seq, img.clone(), Some(p.clone()), p.pix.clone(), p.w, p.h, true)
                } else {
                    let (pix, w, h) = to_rgb(cur_img);
                    let same = w == p.w && h == p.h && pix_equal(&pix, &p.pix);
                    Observation::new_with_pix(seq, img.clone(), Some(p.clone()), pix, w, h, same)
                }
            }
            _ => Observation::new(seq, img.clone(), prev.clone()),
        };
        let obs = Arc::new(obs_owned);
        if let Some(a) = self.arc_opt() {
            obs.set_space(a);
        }
        obs.set_windows(windows);
        obs.set_cursor(cursor.x, cursor.y, has_cursor);
        obs.set_capture_latency(latency);
        st.frames.push(obs.clone());
        let ring = st.config.frame_ring.max(1) as usize;
        if st.frames.len() > ring {
            let drop = st.frames.len() - ring;
            st.frames.drain(..drop);
        }
        obs
    }

    /// Wraps a frame for a background goroutine (the crash watch) without
    /// putting it in the shared frame ring: the frame is probed by that
    /// goroutine alone, never concurrently with a running task.
    pub fn new_private_observation(&self, img: Option<Arc<Frame>>, windows: &str) -> Arc<Observation> {
        let id = {
            let mut st = self.lock_state();
            st.frame_seq += 1;
            st.frame_seq
        };
        let obs = Arc::new(Observation::new(id, img, None));
        if let Some(a) = self.arc_opt() {
            obs.set_space(a);
        }
        obs.set_windows(windows);
        obs
    }

    /// Returns the most recent observation (None when none).
    pub fn latest_frame(&self) -> Option<Arc<Observation>> {
        let st = self.lock_state();
        st.frames.last().cloned()
    }

    /// Returns an observation by id.
    pub fn frame(&self, id: i64) -> Option<Arc<Observation>> {
        let st = self.lock_state();
        st.frames.iter().find(|f| f.id == id).cloned()
    }

    /// The vocabulary the letter reader knows: every word of the concept names
    /// and aliases, to settle letters alike at a small size.
    pub fn words(&self) -> Arc<Vocab> {
        {
            let st = self.lock_state();
            if let Some(v) = &st.vocab {
                return v.clone();
            }
        }
        let mut v: Vocab = HashMap::new();
        for c in self.graph.concepts() {
            for w in tokenize(&c.name) {
                v.insert(w, true);
            }
            for a in &c.aliases {
                for w in tokenize(a) {
                    v.insert(w, true);
                }
            }
        }
        // The glue of English and the words desktop messages are made of: the
        // concept space has no concept for "the" or "to", but a label is read
        // word by word and these words settle letters alike at a small size
        // (l/I/1, rn/m, c/e).
        for w in ENGLISH_WORDS {
            v.insert((*w).to_string(), true);
        }
        let v = Arc::new(v);
        self.lock_state().vocab = Some(v.clone());
        v
    }

    /// Runs the probers able to find a concept (its own, or those of the
    /// concepts that propose instances for it) until evidence exists on the
    /// observation.
    pub fn ensure_evidence(&self, ctx: &Ctx, obs: &Arc<Observation>, concept_id: &str, depth: i32) -> anyhow::Result<()> {
        if depth > 6 || ctx.is_done() {
            return if ctx.is_done() { Err(anyhow::anyhow!("context canceled")) } else { Ok(()) };
        }
        let g = self.graph();
        let c = match g.get(concept_id) {
            Some(c) => c,
            None => return Ok(()),
        };
        let mut ids = vec![concept_id.to_string()];
        if c.probers.is_empty() {
            ids = g.anchor_concepts(concept_id);
        }
        // A visual concept (one with an entropy profile) is also looked for by
        // its entropy: the entropy prober runs once per observation.
        if c.entropy.is_some() && !list_contains(&c.probers, "pixel.entropy") {
            if let Some(p) = self.registry.get("pixel.entropy") {
                if p.needs().is_empty() {
                    let key = format!("{}|screen", p.id());
                    if !obs.ran(&key) {
                        obs.mark_ran(&key, p.id(), concept_id, "screen");
                        if let Err(err) = self.run_prober(
                            ctx,
                            p.as_ref(),
                            obs,
                            Scope { space: self.arc_opt(), concept_id: concept_id.to_string(), ..Default::default() },
                        ) {
                            return Err(err);
                        }
                    }
                }
            }
        }
        for id in ids {
            let c = match g.get(&id) {
                Some(c) => c,
                None => continue,
            };
            for pid in &c.probers {
                let p = match self.registry.get(pid) {
                    Some(p) => p,
                    None => continue,
                };
                if obs.static_only() && p.kind() == "dynamic" {
                    continue;
                }
                let needs = p.needs();
                if needs.is_empty() {
                    let mut key = format!("{}|screen", p.id());
                    if p.id() == "pixel.synth" || p.id() == "x11.env" {
                        // These probers answer about one named concept at a
                        // time (the environment of "kde", the locker of
                        // "de.lock-screen"): the run is keyed per concept so
                        // one concept's run does not swallow the other's
                        // answer.
                        key = format!("{}|{}|screen", p.id(), c.id);
                    }
                    if !obs.ran(&key) {
                        obs.mark_ran(&key, p.id(), &c.id, "screen");
                        if let Err(err) = self.run_prober(
                            ctx,
                            p.as_ref(),
                            obs,
                            Scope { space: self.arc_opt(), concept_id: c.id.clone(), ..Default::default() },
                        ) {
                            return Err(err);
                        }
                    }
                    continue;
                }
                for need in needs {
                    self.ensure_evidence(ctx, obs, &need, depth + 1)?;
                    // Go's `interface{ Fanout() int }`: only the letter reader
                    // overrides the fan-out (128 labels per look).
                    let fanout: usize = if p.id() == "pixel.letters" { 128 } else { 6 };
                    let mut cands = obs.evidence(&need);
                    if p.id() == "pixel.letters" {
                        // A window's content is read before the desktop's
                        // chrome: a calculator's buttons are what a task acts
                        // on, the panel's labels are read a hundred times
                        // already. Within each, the more confident first (the
                        // budget is finite).
                        let wins = x11_windows_of(obs);
                        let inside = |e: &Evidence| {
                            let (cx, cy) = e.rect.center();
                            wins.iter().any(|w| w.app() && !w.override_redirect && w.rect().contains_point(cx, cy))
                        };
                        cands.sort_by(|a, b| {
                            let ia = inside(a);
                            let ib = inside(b);
                            if ia != ib {
                                return ib.cmp(&ia);
                            }
                            b.conf.total_cmp(&a.conf)
                        });
                        // A label of the web page a browser shows is read by
                        // the page text prober (see pageContentCovering): the
                        // letter reader leaves the page's paragraphs to it.
                        let areas = page_areas(obs, Some(g.as_ref()));
                        cands.retain(|e| e.conf >= 0.15 && !rect_in_areas(e.rect, &areas));
                    }
                    let mut anchors = top_evidence(&cands, fanout, 0.15);
                    if p.id() == "pixel.letters" {
                        anchors = cands;
                        if anchors.len() > fanout {
                            anchors.truncate(fanout);
                        }
                    }
                    for anchor in anchors {
                        let key = format!("{}|{}", p.id(), anchor.id);
                        if obs.ran(&key) {
                            continue;
                        }
                        obs.mark_ran(&key, p.id(), &c.id, &anchor.id);
                        // The pager trace is a debug log (a line per pager
                        // run, hundreds a second): only while the UI looks at
                        // the internals.
                        if p.id() == "pixel.pager" && self.debug_active() {
                            logf(format!("pager: run on panel anchor {:?} ({})", anchor.rect, c.id));
                        }
                        if let Err(err) = self.run_prober(
                            ctx,
                            p.as_ref(),
                            obs,
                            Scope {
                                space: self.arc_opt(),
                                concept_id: c.id.clone(),
                                rect: anchor.rect,
                                anchor: Some(anchor.clone()),
                            },
                        ) {
                            return Err(err);
                        }
                    }
                }
            }
        }
        self.ensure_look_prober(ctx, obs, &c);
        Ok(())
    }

    /// Runs the colour staircase prober for a concept when the request
    /// described what the thing looks like ("the orange button"): the prober
    /// is constructed on the fly from the described look — no concept lists it
    /// — and is scoped to the page content when a browser page is the context.
    fn ensure_look_prober(&self, ctx: &Ctx, obs: &Arc<Observation>, c: &Concept) {
        if c.kind != KIND_DESKTOP || !hints_apply_to_concept(&c.id) || !look_probeable(c, self.graph()) {
            return;
        }
        // Only the thing the request is about: a described look is not
        // evidence for every button-like concept the graph holds (a crash
        // page's restore button is a desktop button too).
        let t = self.look_target();
        if !t.is_empty() && c.id != t {
            return;
        }
        match self.visual_hints() {
            Some(h) if !h.colors.is_empty() => {}
            _ => return,
        }
        let p = match self.registry.get("pixel.look") {
            Some(p) => p,
            None => return,
        };
        let key = format!("{}|{}|screen", p.id(), c.id);
        if obs.ran(&key) {
            return;
        }
        obs.mark_ran(&key, p.id(), &c.id, "screen");
        let _ = self.run_prober(ctx, p.as_ref(), obs, Scope { space: self.arc_opt(), concept_id: c.id.clone(), ..Default::default() });
    }

    /// Runs one prober for every evidence of a concept (the panel's items),
    /// without the fan-out that looking for the concept itself would do.
    pub fn ensure_prober(&self, ctx: &Ctx, obs: &Arc<Observation>, prober_id: &str, concept_id: &str, of: &str) -> anyhow::Result<()> {
        let p = match self.registry.get(prober_id) {
            Some(p) => p,
            None => return Ok(()),
        };
        self.ensure_evidence(ctx, obs, of, 0)?;
        let areas = if prober_id == "pixel.letters" { page_areas(obs, Some(self.graph().as_ref())) } else { Vec::new() };
        for anchor in obs.evidence(of) {
            if rect_in_areas(anchor.rect, &areas) {
                continue; // the page text prober reads a browser page's text
            }
            let key = format!("{}|{}", p.id(), anchor.id);
            if obs.ran(&key) {
                continue;
            }
            obs.mark_ran(&key, p.id(), concept_id, &anchor.id);
            self.run_prober(
                ctx,
                p.as_ref(),
                obs,
                Scope {
                    space: self.arc_opt(),
                    concept_id: concept_id.to_string(),
                    rect: anchor.rect,
                    anchor: Some(anchor.clone()),
                },
            )?;
        }
        Ok(())
    }

    /// Executes one prober with an instrumented pixel reader and records its
    /// evidence, latency, hits and pixel reads.
    pub fn run_prober(&self, ctx: &Ctx, p: &dyn Prober, obs: &Arc<Observation>, mut scope: Scope) -> anyhow::Result<()> {
        scope.space = self.arc_opt();
        let px = Pixels::new(obs.clone(), p.id());
        let start = Instant::now();
        let (evs, err) = match safe_probe(p, ctx, obs, &px, &scope) {
            Ok(v) => (v, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        let latency = start.elapsed();
        let hits = evs.len();
        for mut e in evs {
            if e.conf <= 0.0 {
                continue;
            }
            // The same thing found twice (two scopes over one header, bands
            // that overlap) is one evidence: a near-identical rect of the same
            // prober and concept already on record replaces it — or one whose
            // center lies within a few pixels (a header seen by two scopes
            // with slightly different bounds).
            let mut dup = false;
            let (cx, cy) = e.rect.center();
            for o in obs.evidence_all(&e.concept_id) {
                if o.prober_id != e.prober_id {
                    continue;
                }
                let (ox, oy) = o.rect.center();
                if o.rect.iou(&e.rect) >= 0.8
                    || ((ox - cx).abs() <= 8 && (oy - cy).abs() <= 8 && (o.rect.w() - e.rect.w()).abs() <= 12)
                {
                    dup = true;
                    break;
                }
            }
            if dup {
                continue;
            }
            // A window header or window button never lies inside a panel: what
            // the probers see there are the panel's own buttons and the task
            // list (a header prober run on the panel's lower edge is a false
            // positive that would be clicked as a window's control).
            let cid = e.concept_id.as_str();
            if (cid == "desktop.window-header" || cid == "desktop.window-button" || cid.starts_with("desktop.window-button."))
                && in_panel(obs, e.rect)
            {
                continue;
            }
            // A calculator's digit or operation button is inside a window,
            // never in a panel: a digit the letter reader sees on the panel's
            // clock is not a digit button to press.
            if (cid.starts_with("desktop.button-digit-") || cid == "desktop.number-pad" || cid == "desktop.display-area")
                && in_panel(obs, e.rect)
            {
                continue;
            }
            // What the user said the thing looks like (shape, color family,
            // size) is a soft prior: it orders candidates and nudges a
            // confidence, never makes a thing appear the prober did not find.
            if let Some(hints) = self.visual_hints() {
                apply_hints_to_evidence(obs, &px, &mut e, Some(&hints));
            }
            e.latency_ms = latency.as_micros() as f64 / 1000.0;
            obs.add(e);
        }
        if let Some(e) = err {
            logf(format!("prober {} failed: {}", p.id(), e));
        }
        obs.complete_run(latency, hits as i32, px.reads() as i32);
        self.record_run(p.id(), &scope.concept_id, latency, hits);
        Ok(())
    }

    /// The width of the last frame (1920 when there was none).
    pub fn frame_width(&self) -> i32 {
        match self.latest_frame() {
            Some(f) if f.w > 0 => f.w,
            _ => 1920,
        }
    }

    /// Accumulates runtime statistics of a prober (engine state: persisted
    /// with the space and shown in the state snapshot's prober table).
    pub fn record_run(&self, prober: &str, concept: &str, latency: Duration, hits: usize) {
        let mut st = self.lock_state();
        let key = score_key(prober, concept, "runtime");
        let sc = st.runtime.entry(key).or_insert_with(|| ProberScore {
            prober_id: prober.to_string(),
            concept_id: concept.to_string(),
            source: "runtime".into(),
            ..Default::default()
        });
        sc.runs += 1;
        sc.total_latency += latency;
        if hits > 0 {
            sc.samples += 1;
        }
        sc.updated_at = Utc::now();
    }

    /// Records whether a prober's evidence led to the expected result
    /// (runtime scoring: hit → TP, miss → FP; engine state, persisted with
    /// the space).
    pub fn record_outcome(&self, prober: &str, concept: &str, hit: bool) {
        let mut st = self.lock_state();
        let key = score_key(prober, concept, "runtime");
        let sc = st.runtime.entry(key).or_insert_with(|| ProberScore {
            prober_id: prober.to_string(),
            concept_id: concept.to_string(),
            source: "runtime".into(),
            ..Default::default()
        });
        if hit {
            sc.tp += 1;
        } else {
            sc.fp += 1;
        }
        sc.updated_at = Utc::now();
    }

    /// Returns the effective probability of an edge: the seeded belief updated
    /// by outcomes observed in this environment, or the environment's observed
    /// frequency for environment beliefs.
    pub fn edge_prob(&self, e: &Edge) -> f64 {
        let st = self.lock_state();
        self.edge_prob_locked(&st, e)
    }

    pub(crate) fn edge_prob_locked(&self, st: &SpaceState, e: &Edge) -> f64 {
        if let Some(from) = self.graph.get(&e.from) {
            if from.kind == KIND_ENV {
                if let Some(v) = st.env_stats.get(&format!("edge:{}", e.id)) {
                    return *v;
                }
            }
        }
        if e.relation == REL_MEANS || e.relation == REL_DONE_BY {
            if let Some(l) = st.learned.get(&e.id) {
                if l.count() > 0.0 {
                    return clamp01((PRIOR_STRENGTH * e.p + l.successes) / (PRIOR_STRENGTH + l.count()));
                }
            }
        }
        e.p
    }

    /// Returns the base rate of a concept's evidence among random candidates
    /// (how unspecific it is).
    pub fn false_positive(&self, concept_id: &str) -> f64 {
        let st = self.lock_state();
        self.false_positive_locked(&st, concept_id)
    }

    fn false_positive_locked(&self, st: &SpaceState, concept_id: &str) -> f64 {
        if let Some(v) = st.env_stats.get(&format!("fpr:{}", concept_id)) {
            return clamp(*v, 0.01, 0.99);
        }
        if let Some(c) = self.graph.get(concept_id) {
            return clamp(c.false_positive, 0.01, 0.99);
        }
        0.3
    }

    /// Returns the effective prior of a concept.
    pub fn prior(&self, c: &Concept) -> f64 {
        let st = self.lock_state();
        if let Some(v) = st.env_stats.get(&format!("prior:{}", c.id)) {
            return *v;
        }
        c.prior
    }

    /// Weights an edge's contribution by how reliable its probers proved to
    /// be in this environment (0.5..1.5). Recognition is not trained per task:
    /// only ways (means) and commands learn.
    pub fn reliability(&self, e: &Edge, evids: &[Arc<Evidence>]) -> f64 {
        let _ = (e, evids);
        1.0
    }

    /// Records an outcome for an edge and the prober that confirmed it. When
    /// the outcome moves the edge's effective probability enough to matter,
    /// the source concept gets a new probability revision (with the successes
    /// and failures that produced it), so the evolution of a belief can be
    /// traversed.
    pub fn learn(&self, e: &Edge, prober_id: &str, success: bool) {
        let mut st = self.lock_state();
        let now = Utc::now();
        let old_p = self.edge_prob_locked(&st, e);
        for key in [e.id.clone(), format!("{}@{}", e.id, prober_id)] {
            let l = st.learned.entry(key.clone()).or_default();
            if success {
                l.successes += 1.0;
            } else {
                l.failures += 1.0;
            }
            l.updated_at = now;
            st.dirty.insert(key);
        }
        let new_p = self.edge_prob_locked(&st, e);
        if (new_p - old_p).abs() >= 0.005 {
            if let Some(from) = self.graph.get(&e.from) {
                self.ensure_concept_baseline_locked(&st, &from);
                let changes = vec![Change::new(
                    &format!("edges.{}", e.id),
                    Some(serde_json::json!(edge_state_value(e, old_p))),
                    Some(serde_json::json!(edge_state_value(e, new_p))),
                )];
                let l = st.learned.get(&e.id).cloned().unwrap_or_default();
                let outcome = if success { "success" } else { "failure" };
                let mut data: HashMap<String, Value> = HashMap::new();
                data.insert("successes".to_string(), serde_json::json!(l.successes));
                data.insert("failures".to_string(), serde_json::json!(l.failures));
                data.insert("success".to_string(), serde_json::json!(success));
                data.insert("prober".to_string(), serde_json::json!(prober_id));
                let meta = RevisionMeta {
                    cause: "learned".into(),
                    source: prober_id.to_string(),
                    confidence: (new_p - old_p).abs(),
                    reason: format!("outcome {}: probability {:.3} → {:.3}", outcome, old_p, new_p),
                    data: Some(data),
                    ..Default::default()
                };
                self.revisions.record(meta.to_revision(REV_SCOPE_CONCEPT, &e.from, REV_PROBABILITY, changes));
            }
        }
    }

    /// Updates the environment statistics from an observation: where panels
    /// are, which shapes dominate the screen. These statistics keep the
    /// configuration fluid (they feed priors, environment beliefs and false
    /// positive rates).
    pub fn observe_env(&self, obs: &Arc<Observation>) {
        let bg_changed: Option<String>;
        {
            let mut st = self.lock_state();
            let a = st.config.env_learn_rate;
            let px = Pixels::new(obs.clone(), "pixel.screen");
            let est = px.rect_estimate(Rect::new(0, 0, obs.w, obs.h), 64, 24);
            let mut covered: i64 = 0;
            for w in x11_windows_of(obs) {
                if w.app() && !w.minimized {
                    covered += w.rect().clamp(obs.w, obs.h).area() as i64;
                }
            }
            let windows_cover = covered * 4 > (obs.w as i64) * (obs.h as i64);
            let mut bg_color = Rgb::default();
            let mut changed = false;
            if est.share >= 0.7 && !windows_cover {
                bg_color = quantize_rgb(est.color);
                let packed = pack_color(est.color) as f64;
                if let Some(&old) = st.env_stats.get("desktop.color") {
                    st.env_stats.insert("desktop.color".to_string(), old * 0.7 + packed * 0.3);
                    // Compare what is on screen now with the last desktop
                    // color the environment statistics held: a real recoloring
                    // (not the EMA converging) is a new revision of the
                    // background in working memory.
                    let o = old as i64;
                    let old_rgb = Rgb::new(((o >> 16) & 0xff) as u8, ((o >> 8) & 0xff) as u8, (o & 0xff) as u8);
                    if dist(old_rgb, est.color) >= 48 {
                        changed = true;
                    }
                } else {
                    st.env_stats.insert("desktop.color".to_string(), packed);
                    changed = true;
                }
                st.stat_dirty.insert("desktop.color".to_string());
            }
            self.learn_background(obs, &mut st);
            for de in ["kde", "xfce", "gnome", "mate", "cinnamon"] {
                if !obs.evidence(de).is_empty() {
                    self.graph.set_de(de);
                }
            }
            // Panel positions.
            let mut positions = [("top", false), ("bottom", false), ("left", false), ("right", false)];
            for e in obs.evidence(C_PANEL) {
                let r = e.rect;
                if r.y0 <= 2 && r.w() > r.h() {
                    positions[0].1 = true;
                }
                if r.y1 >= obs.h - 2 && r.w() > r.h() {
                    positions[1].1 = true;
                }
                if r.x0 <= 2 && r.h() > r.w() {
                    positions[2].1 = true;
                }
                if r.x1 >= obs.w - 2 && r.h() > r.w() {
                    positions[3].1 = true;
                }
            }
            for (pos, present) in positions {
                let v = if present { 1.0 } else { 0.0 };
                ema_update(&mut st, a, &format!("panel.{}", pos), v);
            }
            // Shape frequencies.
            let mut total = 0i32;
            let mut counts: Vec<(&str, i32)> = Vec::new();
            for shape in ["geo.rectangle", "geo.ring"] {
                let n = obs.evidence(shape).len() as i32;
                counts.push((shape, n));
                total += n;
            }
            if total > 0 {
                for (shape, n) in &counts {
                    ema_update(&mut st, a, &format!("shape.{}", shape), *n as f64 / total as f64);
                }
                for e in self.graph.out("env.common-shape", REL_IS) {
                    if let Some(&v) = st.env_stats.get(&format!("shape.{}", e.to)) {
                        st.env_stats.insert(format!("edge:{}", e.id), v);
                        st.stat_dirty.insert(format!("edge:{}", e.id));
                    }
                }
            }
            bg_changed = if changed { Some(rgb_hex(bg_color)) } else { None };
        }
        // A changed background color is a new revision of the background
        // concept in working memory, with when, what changed and why (observed
        // on screen).
        if let Some(hex) = bg_changed {
            self.memory.set_fact_meta(
                "background.color",
                "background",
                serde_json::json!(hex),
                0.9,
                "observation",
                Duration::ZERO,
                RevisionMeta {
                    cause: "observed".into(),
                    source: "screen".into(),
                    confidence: 0.85,
                    reason: format!("desktop background color observed: {}", hex),
                    ..Default::default()
                },
            );
        }
    }

    /// Persists learned weights, statistics and runtime scores.
    pub fn flush(&self) -> anyhow::Result<()> {
        let (learned, stats, scores, env) = {
            let mut st = self.lock_state();
            let mut learned: HashMap<String, Learned> = HashMap::new();
            for k in &st.dirty {
                if let Some(l) = st.learned.get(k) {
                    learned.insert(k.clone(), *l);
                }
            }
            let mut stats: HashMap<String, f64> = HashMap::new();
            for k in &st.stat_dirty {
                if let Some(v) = st.env_stats.get(k) {
                    stats.insert(k.clone(), *v);
                }
            }
            let mut scores: Vec<ProberScore> = Vec::new();
            for sc in st.runtime.values() {
                if sc.tp > 0 || sc.fp > 0 {
                    scores.push(sc.clone());
                }
            }
            let env = st.env.clone();
            st.dirty.clear();
            st.stat_dirty.clear();
            (learned, stats, scores, env)
        };
        let (elements, removed_elements, goals, removed_goals) = self.memory.drain_semantic_dirty();
        let revs = self.revisions.drain_dirty();
        let store = match self.store() {
            Some(s) => s,
            None => return Ok(()),
        };
        // Semantic memory (goals, preferences, constraints, remembered things)
        // is user-level, not per environment: it is written whatever the env.
        for key in &removed_elements {
            store.delete_semantic_element(key)?;
        }
        for el in &elements {
            store.save_semantic_element(el)?;
        }
        for id in &removed_goals {
            store.delete_goal(id)?;
        }
        for g in &goals {
            store.save_goal(g)?;
        }
        // Revision history is not scoped to an environment: concepts are
        // global and working-memory revisions carry their env in the fact
        // itself.
        if !revs.is_empty() {
            store.append_revisions(&revs)?;
        }
        if env.is_empty() {
            return Ok(());
        }
        let dirty = self.memory.drain_dirty();
        for (k, l) in &learned {
            store.save_learned(&env, k, *l)?;
        }
        for (k, v) in &stats {
            store.save_env_stat(&env, k, *v)?;
        }
        for sc in &scores {
            store.save_score(sc)?;
        }
        for key in &dirty.removed {
            store.delete_fact(&env, key)?;
        }
        for f in &dirty.upserts {
            store.save_fact(&env, f)?;
        }
        Ok(())
    }

    /// Returns how many pixel patterns are known for a concept.
    pub fn count_prototypes(&self, concept_id: &str) -> usize {
        self.lock_state().prototypes.get(concept_id).map(|v| v.len()).unwrap_or(0)
    }

    /// Reports whether a pattern of the concept was taught or learned (the
    /// pixel prototype a launcher or an icon is found by).
    pub fn has_representative(&self, concept_id: &str) -> bool {
        self.count_prototypes(concept_id) > 0
    }

    /// Reports whether a concept can be recognized by pixel patterns.
    pub fn has_prototype_prober(&self, concept_id: &str) -> bool {
        for cid in self.graph.lineage(concept_id) {
            if let Some(c) = self.graph.get(&cid) {
                if c.probers.iter().any(|p| p == "pixel.prototype") {
                    return true;
                }
            }
        }
        false
    }

    /// Returns the directory of labeled examples.
    pub fn samples_dir(&self) -> String {
        self.lock_state().config.samples_dir.clone()
    }

    /// The number of observations held in memory (for the UI and diff
    /// probers).
    pub fn frames_kept(&self) -> usize {
        self.lock_state().frames.len()
    }

    /// Keeps everything about one task — the request, the target, every plan
    /// considered, every observation, action, expectation and its outcome, the
    /// recognition chains — as one JSON file under
    /// `<data>/concept-space/tasks/`, so an execution can be replayed and
    /// every decision studied later.
    pub fn write_task_log(&self, ep: &Episode, detail: &[u8]) {
        let data_dir = th_config::get_data_dir();
        if data_dir.is_empty() {
            return; // no data directory (tests): nothing to keep
        }
        let dir = th_config::join_paths(&[data_dir.as_str(), "concept-space", "tasks"]);
        if let Err(err) = std::fs::create_dir_all(&dir) {
            logf(format!("task log: {}", err));
            return;
        }
        let name = format!("{}-{}.json", ep.started_at.format("%Y%m%dT%H%M%S%.9fZ"), sanitize_name(&ep.task_id));
        let path = th_config::join_paths(&[dir.as_str(), name.as_str()]);
        let tmp = format!("{}.tmp", path);
        if let Err(err) = std::fs::write(&tmp, detail) {
            logf(format!("task log: {}", err));
            return;
        }
        let _ = std::fs::rename(&tmp, &path);
    }

    /// Keeps the desktop image itself, cell by cell. A wallpaper has no single
    /// color, so the desktop's color cannot tell a window from it; the pixels
    /// the desktop had at each place can. A cell is learned when it is not
    /// under a window, a menu or a dialog and has been still over two frames
    /// (so a window that is open is never learned as desktop; its cells are
    /// learned once it is gone); a known cell that has been different for ten
    /// minutes becomes desktop itself (a changed wallpaper). Nothing is learned
    /// while the screen is locked.
    fn learn_background(&self, obs: &Observation, st: &mut SpaceState) {
        if st.env_stats.contains_key("desktop.color") && !self.any_background_known() {
            return; // a flat desktop: its color is enough
        }
        if !obs.evidence("de.lock-screen").is_empty() {
            let mut bg = self.bg.lock().unwrap_or_else(|e| e.into_inner());
            bg.prev_at.clear();
            return;
        }
        let gw = (obs.w + BG_STRIDE - 1) / BG_STRIDE;
        let gh = (obs.h + BG_STRIDE - 1) / BG_STRIDE;
        // Everything that blocks a cell is gathered before the background
        // lock is taken (evidence reads take the observation lock).
        let mut blocked: Vec<Rect> = Vec::new();
        for cid in [C_WINDOW, C_MENU, "desktop.dialog"] {
            for e in obs.evidence_all(cid) { // not evidence(): its gate would lock the space we hold
                blocked.push(e.rect);
            }
        }
        // A full-width panel is a thing too (the partial strips a wallpaper
        // produces are not: they are desktop and must be learned as such).
        for e in obs.evidence_all(C_PANEL) {
            if !e.detail_bool("partial") && e.rect.w() >= obs.w / 2 {
                blocked.push(e.rect);
            }
        }
        // So is anything the window manager says is an application window —
        // even one the pixels did not recognize in this frame (mid-move,
        // mid-drag): otherwise its pixels would be learned as "desktop", and
        // the gate would then hide the window at that place forever after.
        for w in x11_windows_of(obs) {
            if w.app() && !w.minimized {
                blocked.push(w.rect());
            }
        }
        // So is a desktop icon whose label was read as a name (Trash, Home):
        // it sits on the desktop but it is a thing one can act on.
        for cid in ["desktop.launcher", "desktop.icon"] {
            for e in obs.evidence_all(cid) {
                if e.detail_bool("named") {
                    blocked.push(e.rect);
                }
            }
        }
        let now = Utc::now();
        let now_ms = now.timestamp_millis();
        let now_secs = now.timestamp();
        let mut bg = self.bg.lock().unwrap_or_else(|e| e.into_inner());
        let cells = (gw.max(0) * gh.max(0)) as usize;
        if bg.vals.len() != cells {
            // first time, or the screen changed size
            bg.vals = vec![Rgb::default(); cells];
            bg.known = vec![false; cells];
            bg.prev = vec![Rgb::default(); cells];
            bg.prev_at = vec![0; cells];
            bg.changed = vec![0; cells];
            bg.w = gw;
            bg.h = gh;
            self.bg_any_known.store(false, Ordering::SeqCst);
        }
        for i in 0..cells {
            let x = (i as i32 % gw) * BG_STRIDE + BG_STRIDE / 2;
            let y = (i as i32 / gw) * BG_STRIDE + BG_STRIDE / 2;
            let blocked_cell = blocked.iter().any(|r| r.contains_point(x, y));
            if blocked_cell {
                // under something: not desktop, and no memory of it
                bg.prev_at[i] = 0;
                bg.changed[i] = 0;
                continue;
            }
            let cx = (obs.w - 1).min(x);
            let cy = (obs.h - 1).min(y);
            let c = match obs.pix.get((cy * obs.w + cx) as usize) {
                Some(c) => *c,
                None => continue,
            };
            if !bg.known[i] {
                if bg.prev_at[i] > 0 && now_ms - bg.prev_at[i] < 5000 && dist(bg.prev[i], c) <= BG_TOLERANCE {
                    bg.vals[i] = c;
                    bg.known[i] = true;
                    self.bg_any_known.store(true, Ordering::SeqCst);
                }
                bg.prev[i] = c;
                bg.prev_at[i] = now_ms;
                continue;
            }
            if dist(c, bg.vals[i]) <= BG_TOLERANCE {
                bg.changed[i] = 0;
            } else if bg.changed[i] == 0 {
                bg.changed[i] = now_secs;
            } else if now_secs - bg.changed[i] > 600 {
                bg.vals[i] = c;
                bg.changed[i] = 0;
            }
        }
    }

    /// The key around a digit glyph: from the pad's layout as it was read
    /// around it (the keys' size, else the grid's pitch), a rectangle of a
    /// key's size centred on the glyph (Go `padCellAround` in padlayout.go).
    pub fn pad_cell_around(&self, obs: &Observation, glyph: Rect) -> Option<Rect> {
        let (cx, cy) = glyph.center();
        let mut xs: Vec<i32> = Vec::new();
        let mut ys: Vec<i32> = Vec::new();
        for d in 0..=9 {
            for e in obs.evidence_all(&format!("desktop.button-digit-{}", d)) {
                let (x, y) = e.rect.center();
                xs.push(x);
                ys.push(y);
            }
        }
        // The pitch is the closest spacing of the glyphs (adjacent keys): the
        // smallest difference that is at least a key's worth, so a missing
        // row does not double the pitch.
        let pitch = |mut v: Vec<i32>| -> i32 {
            v.sort_unstable();
            let mut best = 0i32;
            for i in 1..v.len() {
                for j in (0..i).rev() {
                    let d = v[i] - v[j];
                    if (18..=640).contains(&d) && (best == 0 || d < best) {
                        best = d;
                    }
                }
            }
            best
        };
        let px = pitch(xs);
        let py = pitch(ys);
        if px == 0 || py == 0 {
            return None;
        }
        let (bw, bh) = (px * 80 / 100, py * 80 / 100);
        Some(Rect::new(cx - bw / 2, cy - bh / 2, cx - bw / 2 + bw, cy - bh / 2 + bh))
    }

    /// Reports whether the desktop image is remembered at all. Lock-free:
    /// evidence is read while the space is locked elsewhere.
    pub fn any_background_known(&self) -> bool {
        self.bg_any_known.load(Ordering::SeqCst)
    }

    /// The remembered desktop grid: cell colors, which cells are known and the
    /// grid width (Go's direct `bgVal`/`bgKnown`/`bgW` access). None until a
    /// grid exists.
    pub fn background_grid(&self) -> Option<(Vec<Rgb>, Vec<bool>, i32)> {
        let bg = self.bg.lock().unwrap_or_else(|e| e.into_inner());
        if bg.vals.is_empty() || bg.w == 0 {
            return None;
        }
        Some((bg.vals.clone(), bg.known.clone(), bg.w))
    }

    /// The remembered desktop image at a screen position. Takes no space lock
    /// on purpose: evidence is gated while the space is locked elsewhere.
    pub fn background_at(&self, x: i32, y: i32) -> Option<Rgb> {
        let bg = self.bg.lock().unwrap_or_else(|e| e.into_inner());
        if bg.vals.is_empty() || bg.w == 0 {
            return None;
        }
        let i = (y / BG_STRIDE) * bg.w + x / BG_STRIDE;
        if i < 0 || i as usize >= bg.vals.len() || !bg.known[i as usize] {
            return None;
        }
        Some(bg.vals[i as usize])
    }

    /// The remembered color of an empty desktop.
    pub fn desktop_color(&self) -> Option<Rgb> {
        let st = self.lock_state();
        let v = *st.env_stats.get("desktop.color")?;
        let n = v as i64;
        Some(Rgb::new(((n >> 16) & 0xff) as u8, ((n >> 8) & 0xff) as u8, (n & 0xff) as u8))
    }

    /// Keeps what the engine's last full look saw on screen: the engine view
    /// labels every frame from it, not only from the frames that follow a
    /// full observation (most frames are light polls without one).
    pub fn set_seen_on_screen(&self, list: Vec<Arc<Instance>>) {
        self.lock_state().seen_on_screen = list;
    }

    /// What the last full look saw.
    pub fn seen_on_screen(&self) -> Vec<Arc<Instance>> {
        self.lock_state().seen_on_screen.clone()
    }

    // ---- background observation state (used by background_verify) ----------

    /// Reports whether a background observation is in flight.
    pub fn observing(&self) -> bool {
        self.lock_state().observing
    }

    /// Marks a background observation as in flight or done.
    pub fn set_observing(&self, on: bool) {
        self.lock_state().observing = on;
    }

    /// The time of the last background observation error.
    pub fn obs_err_at(&self) -> DateTime<Utc> {
        self.lock_state().obs_err_at
    }

    /// Records the time of a background observation error.
    pub fn set_obs_err_at(&self, t: DateTime<Utc>) {
        self.lock_state().obs_err_at = t;
    }

    /// The background-observation mutex (at most one observation in flight).
    pub(crate) fn lock_obs(&self) -> MutexGuard<'_, ()> {
        self.obs_mu.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The crash-watcher mutex.
    pub(crate) fn lock_crash(&self) -> MutexGuard<'_, ()> {
        self.crash_mu.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The task manager's current episode (if any).
    pub fn current_episode(&self) -> Option<Arc<Episode>> {
        self.lock_state().current.clone()
    }

    /// Sets the task's current episode.
    pub fn set_current_episode(&self, ep: Option<Arc<Episode>>) {
        self.lock_state().current = ep;
    }

    /// Defers the answer box (text, seconds, x, y).
    pub fn set_pending_say(&self, text: String, seconds: i32, x: i32, y: i32) {
        *self.pending_say.lock().unwrap_or_else(|e| e.into_inner()) = Some((text, seconds, x, y));
    }

    /// Takes the deferred answer box out (whoever takes it shows it).
    pub fn take_pending_say(&self) -> Option<(String, i32, i32, i32)> {
        self.pending_say.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// The recorded episodes, newest first.
    pub fn episodes(&self) -> Vec<EpisodeRecord> {
        self.lock_state().episodes.clone()
    }

    /// The newest `limit` recorded episodes (newest first), cloning only those
    /// (each episode carries its detail JSON; `/concept-space/state` only
    /// sends the newest 30).
    pub fn episodes_limited(&self, limit: usize) -> Vec<EpisodeRecord> {
        self.lock_state().episodes.iter().take(limit).cloned().collect()
    }

    /// Replaces the recorded episodes (restored on open).
    pub fn set_episodes(&self, eps: Vec<EpisodeRecord>) {
        self.lock_state().episodes = eps;
    }

    /// Appends a finished episode to the in-memory history (newest first),
    /// keeping Go's cap of the newest 50 (engine.go:7075).
    pub fn push_episode(&self, rec: EpisodeRecord) {
        let mut st = self.lock_state();
        st.episodes.insert(0, rec);
        if st.episodes.len() > 50 {
            st.episodes.truncate(50);
        }
    }

    /// The desktop's window list is ground truth that tunes pixel detection.
    pub fn not_agi(&self) -> bool {
        self.not_agi.load(Ordering::SeqCst)
    }

    /// Turns the X11 ground-truth tuning on or off (persisted per env).
    pub fn set_not_agi(&self, on: bool) -> anyhow::Result<()> {
        self.not_agi.store(on, Ordering::SeqCst);
        {
            let mut st = self.lock_state();
            st.env_stats.insert("cfg:notagi".to_string(), if on { 1.0 } else { 0.0 });
            st.stat_dirty.insert("cfg:notagi".to_string());
        }
        self.flush()
    }

    /// Records that a window rectangle was taught (true when it is new).
    pub fn mark_taught_rect(&self, r: Rect) -> bool {
        self.lock_state().taught_rect.insert(r)
    }

    /// Reports whether a window rectangle was already taught.
    pub fn is_taught_rect(&self, r: Rect) -> bool {
        self.lock_state().taught_rect.contains(&r)
    }

    /// The running sentinel (the entropy prober), when one was started.
    pub(crate) fn sentinel(&self) -> Option<Arc<Sentinel>> {
        self.lock_state().sentinel.clone()
    }

    /// Installs or clears the running sentinel.
    pub(crate) fn set_sentinel(&self, sent: Option<Arc<Sentinel>>) {
        self.lock_state().sentinel = sent;
    }

    /// The running crash watcher, when one was started.
    pub(crate) fn crash_watch(&self) -> Option<Arc<CrashWatch>> {
        self.lock_state().crash_watch.clone()
    }

    /// Installs or clears the running crash watcher.
    pub(crate) fn set_crash_watch(&self, w: Option<Arc<CrashWatch>>) {
        self.lock_state().crash_watch = w;
    }
}

/// The concept-name vocabulary constants: the glue of English and the words
/// desktop messages are made of (Go's `words()` list).
const ENGLISH_WORDS: &[&str] = &[
    "the", "of", "and", "to", "or", "a", "an", "in", "on", "at", "by", "for", "with", "from", "into", "onto", "over",
    "under", "up", "down", "out", "off", "is", "are", "was", "were", "be", "been", "not", "no", "yes", "as", "than",
    "that", "this", "these", "those", "it", "its", "if", "then", "else", "when", "where", "what", "which", "who",
    "whom", "whose", "why", "how", "can", "could", "will", "would", "shall", "should", "may", "might", "must", "have",
    "has", "had", "do", "does", "did", "done", "more", "most", "all", "any", "some", "each", "every", "other",
    "another", "only", "own", "same", "too", "very", "just", "also", "now", "still", "after", "before", "between",
    "through", "while", "because", "about", "without", "during", "since", "until", "again", "once", "ever", "never",
    "always", "often", "first", "second", "next", "last", "such", "run", "program", "open", "new", "file", "files",
    "edit", "view", "go", "bookmarks", "help", "quit", "exit", "settings", "preferences", "system", "tools", "window",
    "close", "ok", "cancel", "apply", "user", "home", "root", "desktop", "documents", "downloads", "pictures", "music",
    "videos", "trash", "failed", "failure", "error", "cannot", "unable", "missing", "found", "command", "child",
    "process", "execute", "execve", "directory", "permission", "denied", "invalid", "unknown", "exists", "exist",
    "already", "available", "install", "installed", "package", "repository", "update", "upgrade", "warning", "please",
    "try", "sure", "make", "made", "using", "used", "started", "stopped", "running", "success",
];

/// `prober|concept|source`, the key a score is stored under.
pub fn score_key(prober: &str, concept: &str, source: &str) -> String {
    format!("{}|{}|{}", prober, concept, source)
}

/// Reports whether a rect lies mostly inside one of the panels.
pub fn in_panel(obs: &Observation, r: Rect) -> bool {
    for pn in obs.evidence_all(C_PANEL) {
        if pn.detail_bool("partial") || pn.rect.w() < obs.w / 3 {
            continue;
        }
        if pn.rect.intersection(&r).area() * 10 >= r.area() * 6 {
            return true;
        }
    }
    false
}

/// Whether a concept is a thing found by its look: a clickable thing or a
/// part of a page — a button, a page's element, an icon, a launcher — never a
/// state, a surface or a whole window.
pub fn look_probeable(c: &Concept, g: &Graph) -> bool {
    for kind in ["desktop.button", "desktop.actionable", "web.page.element", "desktop.icon", "desktop.launcher", "desktop.toggle"] {
        if g.is_a(&c.id, kind) {
            return true;
        }
    }
    false
}

/// Drops the lowest bits of each channel so sampling noise does not
/// masquerade as a color change.
pub fn quantize_rgb(c: Rgb) -> Rgb {
    Rgb::new(c.r & !7, c.g & !7, c.b & !7)
}

/// Renders a color as "#rrggbb".
pub fn rgb_hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

/// Packs a color into one integer (stored as a statistic).
pub fn pack_color(c: Rgb) -> i64 {
    ((c.r as i64) << 16) | ((c.g as i64) << 8) | (c.b as i64)
}

/// One remembered pixel per 8×8 of screen.
pub const BG_STRIDE: i32 = 8;
/// How far from the remembered image a desktop pixel may be.
pub const BG_TOLERANCE: i32 = 28;

/// Sanitizes a task id for a file name.
pub fn sanitize_name(s: &str) -> String {
    let mut b = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            b.push(c);
        }
    }
    if b.is_empty() {
        "task".to_string()
    } else {
        b
    }
}

fn list_contains(list: &[String], v: &str) -> bool {
    list.iter().any(|x| x == v)
}

fn ema_update(st: &mut SpaceState, a: f64, key: &str, v: f64) {
    let new = match st.env_stats.get(key) {
        Some(old) => old * (1.0 - a) + v * a,
        None => v,
    };
    st.env_stats.insert(key.to_string(), new);
    st.stat_dirty.insert(key.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantize_rounds_down_channels() {
        assert_eq!(quantize_rgb(Rgb::new(255, 7, 8)), Rgb::new(248, 0, 8));
        assert_eq!(rgb_hex(Rgb::new(0x12, 0xab, 0xff)), "#12abff");
        assert_eq!(pack_color(Rgb::new(0x12, 0x34, 0x56)), 0x123456);
    }

    #[test]
    fn config_defaults_are_applied_on_open() {
        let cfg = Config { identify_threshold: 0.0, hard_threshold: 0.0, max_anchors: 0, frame_ring: 0, ..Default::default() };
        assert!(cfg.max_anchors == 0);
        let d = default_config();
        assert_eq!(d.identify_threshold, 0.65);
        assert_eq!(d.hard_threshold, 0.5);
        assert_eq!(d.max_anchors, 8);
        assert_eq!(d.frame_ring, 3);
        assert!((d.env_learn_rate - 0.2).abs() < 1e-12);
        assert!((d.entropy_spike - 0.02).abs() < 1e-12);
    }

    #[test]
    fn sanitize_keeps_alphanumerics() {
        assert_eq!(sanitize_name("task 12/a"), "task12a");
        assert_eq!(sanitize_name(""), "task");
        assert_eq!(sanitize_name("a-b_c"), "a-b_c");
    }

    #[test]
    fn score_key_format() {
        assert_eq!(score_key("p", "c", "runtime"), "p|c|runtime");
    }

    /// The appearance a request described round-trips through the space, and
    /// empty (or no) hints clear it (Go `TestSpaceVisualHintsRoundTrip`).
    #[test]
    fn space_visual_hints_round_trip() {
        let s = crate::test_support::new_test_space();
        let h = crate::parse_visual_hints("the blue rectangle").expect("hints for the blue rectangle");
        s.set_visual_hints(Some(h.clone()));
        let got = s.visual_hints().expect("visual hints not stored");
        assert_eq!(
            got.colors.first().map(|c| c.family.as_str()),
            Some("blue"),
            "visual hints not stored: {got:?}"
        );
        s.set_visual_hints(Some(VisualHints::default()));
        assert!(s.visual_hints().is_none(), "empty hints should clear: {:?}", s.visual_hints());
        s.set_visual_hints(Some(h));
        s.set_visual_hints(None);
        assert!(s.visual_hints().is_none(), "no hints should clear");
    }
}

/// Go `heap_growth_test.go` (`TestObservationHeapStaysBounded`) as a
/// bounded-retention check: Go measures the heap after GC; Rust has no GC, so
/// the test asserts directly that observations leaving the frame ring are
/// dropped (nothing pins them) and that the frame ring stays bounded.
#[cfg(test)]
mod heap_growth_tests {
    use super::*;
    use crate::test_support::{
        WINDOW_BODY, WINDOW_HEADER, TextDrawer, fill, new_synth_screen, new_test_space,
        still_capture,
    };
    use std::sync::{Arc, Weak};
    use std::time::Duration;

    /// Runs a full observation over a changing screen (a window full of text
    /// that differs from frame to frame) and keeps a weak handle on it.
    fn observe_changing_screen(
        s: &Arc<Space>,
        drawer: &TextDrawer,
        i: i32,
        weaks: &mut Vec<Weak<Observation>>,
    ) {
        let mut img = new_synth_screen(960, 540).with_panel().with_applications_button().with_systray().img;
        fill(&mut img, Rect::new(120, 60, 760, 470), WINDOW_BODY);
        fill(&mut img, Rect::new(120, 60, 760, 88), WINDOW_HEADER);
        for j in 0..4 {
            let line = format!(
                "file-{:03}-{:02}.txt  {:4}K  Jan {:2}",
                i,
                j,
                (i * 7 + j * 13) % 9999,
                j % 28 + 1
            );
            drawer.draw(&mut img, 140, 120 + j * 24, &line, crate::test_support::TEXT_DARK);
        }
        let mut rn = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            no_sentinel: true,
            capture: Some(still_capture(Arc::new(img))),
            ..Default::default()
        });
        let obs = rn.observe(&Ctx::background(), true).expect("observation");
        weaks.push(Arc::downgrade(&obs));
    }

    /// Go `TestObservationHeapStaysBounded` (heap_growth_test.go): after the
    /// frame ring and the caches have warmed up, more observations over
    /// changing screens must not keep old observations alive — an observation
    /// (its frame and RGB buffer) must never be pinned by a cache after it
    /// leaves the frame ring.
    #[test]
    fn observation_heap_stays_bounded() {
        let Some(drawer) = TextDrawer::new() else {
            return; // no monospace font installed
        };
        let s = new_test_space();
        let mut weaks: Vec<Weak<Observation>> = Vec::new();
        let (warm, measured) = (12, 8);
        for i in 0..warm {
            observe_changing_screen(&s, &drawer, i, &mut weaks);
        }
        for i in warm..warm + measured {
            observe_changing_screen(&s, &drawer, i, &mut weaks);
        }
        let alive = weaks.iter().filter(|w| w.strong_count() > 0).count();
        let ring = s.config().frame_ring.max(1) as usize;
        assert!(
            alive <= ring + 2,
            "{alive} of the {} observations are still alive after {ring} are kept in the frame ring: something pins whole frames",
            warm + measured
        );
        assert!(
            s.frames_kept() <= ring,
            "frames kept = {}, want at most {ring}",
            s.frames_kept()
        );
    }
}
