//! Port of `backend/internal/execution-engine/concept-space/v1/prober.go`.
//!
//! The evidence model, the prober contract and registry, and the per-frame
//! `Observation` that collects what the probers found: every prober reads
//! pixels only through [`Pixels`], which counts each read, and returns
//! [`Evidence`] values that the observation stores and gates.

use crate::*;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use th_core::{Ctx, Frame};

// ---------------------------------------------------------------------------
// Evidence
// ---------------------------------------------------------------------------

/// A prober's finding: "concept X is present around Rect with confidence
/// Conf". `details` carries prober-specific attributes (shape, colors, glyph
/// counts...) that requirement edges can constrain.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Evidence {
    pub id: String,
    #[serde(rename = "concept")]
    pub concept_id: String,
    #[serde(rename = "prober")]
    pub prober_id: String,
    pub conf: f64,
    pub rect: Rect,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub details: HashMap<String, Value>,
    pub latency_ms: f64,
    pub at: DateTime<Utc>,

    /// Lies on the remembered desktop (decided once, see
    /// [`Observation::evidence`]).
    #[serde(skip)]
    pub(crate) gate_checked: bool,
    #[serde(skip)]
    pub(crate) gated: bool,
}

impl Default for Evidence {
    fn default() -> Self {
        Evidence {
            id: String::new(),
            concept_id: String::new(),
            prober_id: String::new(),
            conf: 0.0,
            rect: Rect::default(),
            details: HashMap::new(),
            latency_ms: 0.0,
            at: zero_time(),
            gate_checked: false,
            gated: false,
        }
    }
}

impl Evidence {
    /// A finding of `concept_id` by `prober_id` around `rect` with confidence
    /// `conf`.
    pub fn new(concept_id: &str, prober_id: &str, conf: f64, rect: Rect) -> Evidence {
        Evidence {
            concept_id: concept_id.to_string(),
            prober_id: prober_id.to_string(),
            conf,
            rect,
            ..Default::default()
        }
    }

    /// A string detail ("" when absent or not a string).
    pub fn detail_string(&self, key: &str) -> String {
        match self.details.get(key) {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        }
    }

    /// A numeric detail (0 when absent).
    pub fn detail_float(&self, key: &str) -> f64 {
        match self.details.get(key) {
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
            _ => 0.0,
        }
    }

    /// A boolean detail.
    pub fn detail_bool(&self, key: &str) -> bool {
        matches!(self.details.get(key), Some(Value::Bool(true)))
    }

    /// An integer detail (0 when absent).
    pub fn detail_i64(&self, key: &str) -> i64 {
        match self.details.get(key) {
            Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
            _ => 0,
        }
    }

    /// Set a detail value.
    pub fn set_detail(&mut self, key: &str, value: impl Into<Value>) {
        self.details.insert(key.to_string(), value.into());
    }

    /// Whether the evidence satisfies every constraint in `where`: string
    /// values must appear (case-insensitive substring) in the string detail,
    /// numbers require detail >= value.
    pub fn matches(&self, where_map: &HashMap<String, Value>) -> bool {
        for (k, want) in where_map {
            match want {
                Value::String(w) => {
                    let got = self.detail_string(k).to_lowercase();
                    if !got.contains(&w.to_lowercase()) {
                        return false;
                    }
                }
                Value::Number(w) => {
                    if let Some(w) = w.as_f64()
                        && self.detail_float(k) < w
                    {
                        return false;
                    }
                }
                _ => {}
            }
        }
        true
    }
}

/// One prober invocation, recorded for the UI and scoring.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProberRun {
    pub prober_id: String,
    pub concept_id: String,
    pub scope: String,
    pub latency_ms: f64,
    pub hits: i32,
    pub pixels: i32,
    pub at: DateTime<Utc>,
}

/// The region a prober is scoped to for a concept.
#[derive(Clone, Default)]
pub struct Scope {
    pub space: Option<Arc<Space>>,
    pub concept_id: String,
    pub rect: Rect,
    pub anchor: Option<Arc<Evidence>>,
}

impl std::fmt::Debug for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scope")
            .field("concept_id", &self.concept_id)
            .field("rect", &self.rect)
            .field("anchor", &self.anchor.as_ref().map(|a| a.id.clone()))
            .finish()
    }
}

impl Scope {
    /// The cache key of the scope: the anchor evidence id, or "screen".
    pub fn key(&self) -> String {
        match &self.anchor {
            Some(a) => a.id.clone(),
            None => "screen".to_string(),
        }
    }
}

/// A low-level mechanism that recognizes instances of concepts on an
/// observation from raw pixels. Probers with [`Prober::needs`] run once per
/// instance of the needed concept, scoped to its region; others run once per
/// observation. Probers read pixels only through [`Pixels`], which counts
/// every read.
pub trait Prober: Send + Sync {
    /// The prober's unique id (e.g. `pixel.regions`).
    fn id(&self) -> &str;
    /// The prober family: `"pixel"`, `"x11"`, ... (a `"dynamic"` kind is
    /// skipped on static-only observations).
    fn kind(&self) -> &str;
    /// A one-line human description (shown in the UI).
    fn desc(&self) -> &str;
    /// Concept ids whose instances scope this prober (empty = runs once per
    /// observation).
    fn needs(&self) -> Vec<String>;
    /// Run the prober; every returned finding is stored in `obs`.
    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>>;
}

#[derive(Default)]
struct RegistryInner {
    by_id: HashMap<String, Arc<dyn Prober>>,
    order: Vec<String>,
}

/// The available probers by id, in registration order.
#[derive(Default)]
pub struct ProberRegistry {
    inner: Mutex<RegistryInner>,
}

impl ProberRegistry {
    /// Create an empty registry.
    pub fn new() -> ProberRegistry {
        ProberRegistry::default()
    }

    fn lock(&self) -> MutexGuard<'_, RegistryInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Add a prober (replaces one with the same id, keeping its position).
    pub fn register(&self, p: Arc<dyn Prober>) {
        let mut inner = self.lock();
        let id = p.id().to_string();
        if !inner.by_id.contains_key(&id) {
            inner.order.push(id.clone());
        }
        inner.by_id.insert(id, p);
    }

    /// Look up a prober by id.
    pub fn get(&self, id: &str) -> Option<Arc<dyn Prober>> {
        self.lock().by_id.get(id).cloned()
    }

    /// All probers in registration order.
    pub fn list(&self) -> Vec<Arc<dyn Prober>> {
        let inner = self.lock();
        inner.order.iter().filter_map(|id| inner.by_id.get(id).cloned()).collect()
    }

    /// The number of registered probers.
    pub fn len(&self) -> usize {
        self.lock().order.len()
    }

    /// Whether no prober is registered.
    pub fn is_empty(&self) -> bool {
        self.lock().order.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Observation
// ---------------------------------------------------------------------------

/// One pixel read by a prober (recorded only while the debug overlay asks
/// for them; Go's `readPoint`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadPoint {
    pub x: u16,
    pub y: u16,
    /// Index into the recorded prober names.
    pub p: u8,
}

const MAX_READ_POINTS: usize = 24_000;
const MAX_READ_PROBERS: usize = 256;

#[derive(Default)]
struct ReadLog {
    points: Vec<ReadPoint>,
    names: Vec<String>,
    prober_idx: HashMap<String, u8>,
}

struct ObsState {
    evidence: HashMap<String, Vec<Arc<Evidence>>>,
    runs: Vec<ProberRun>,
    ran: HashSet<String>,
    seq: i64,
    rng: StdRng,
    profiles: HashMap<String, Arc<StripProfile>>,
    sentinel: Vec<Rgb>,
    entropy: f64,
    entropy_done: bool,
    reads_by_prober: HashMap<String, usize>,
    reads_total: usize,
    thumb: Option<Vec<u8>>,
}

struct ObsFlags {
    read_text: AtomicBool,
    host_x11: AtomicBool,
    static_only: AtomicBool,
    force_letter_page: AtomicBool,
}

/// One captured frame plus every evidence the probers produced for it.
///
/// Shared as `Arc<Observation>`. The mutable state (evidence, runs, caches,
/// RNG) sits behind short-lived mutexes; the immutable frame data is `pub`.
///
/// Fields that Go sets directly on an observation after creating it are
/// exposed through `&self` setters (`read_text`, `host_x11`, `static_only`,
/// `hint`, `colors`, `color_shift`, `diff_ref`, `force_letter_page`).
pub struct Observation {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub img: Option<Arc<Frame>>,
    pub w: i32,
    pub h: i32,
    pub pix: Vec<Rgb>,
    /// Identical pixels to the previous frame (nothing changed on screen).
    pub same_pixels: bool,

    windows: Mutex<String>,
    cursor_x: AtomicI32,
    cursor_y: AtomicI32,
    has_cursor: AtomicBool,
    capture_latency_nanos: AtomicU64,

    space_lock: OnceLock<Arc<Space>>,
    state: Mutex<ObsState>,
    read_mu: Mutex<ReadLog>,
    flags: ObsFlags,
    hint: Mutex<Rect>,
    colors: Mutex<Vec<ColorShare>>,
    color_shift_bits: AtomicU64,
    prev_ref: Mutex<Option<Arc<Observation>>>,
    diff_ref: Mutex<Option<Arc<Observation>>>,
    page_areas: Mutex<Option<Vec<Rect>>>,
    /// Layer/occlusion model cache: the `LayersCache` type and the
    /// `Observation::layers` / `refresh_layers` methods live in `layers.rs`.
    pub(crate) layers_cache: Mutex<LayersCache>,
}

impl std::fmt::Debug for Observation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Observation")
            .field("id", &self.id)
            .field("w", &self.w)
            .field("h", &self.h)
            .field("at", &self.at)
            .finish()
    }
}

/// Deterministic RNG seed knob: when set (the tests set it), every sampled
/// prober uses the same points on every run.
static DETERMINISTIC_RNG_SEED: AtomicBool = AtomicBool::new(false);
/// Time-based seed counter, so successive frames of a process get different
/// phases even when created within the same nanosecond on a coarse clock.
static SEED_NONCE: AtomicU64 = AtomicU64::new(0);

/// Makes the sampled probers use the same points on every run: the tests set
/// it so a sampled reading cannot flake on an unlucky phase, while the engine
/// keeps the time-based seed.
pub fn set_deterministic_rng_seed(on: bool) {
    DETERMINISTIC_RNG_SEED.store(on, Ordering::SeqCst);
}

/// Whether deterministic RNG seeding is on.
pub fn deterministic_rng_seed() -> bool {
    DETERMINISTIC_RNG_SEED.load(Ordering::SeqCst)
}

/// The RNG seed of observation frame `id`.
pub fn observation_seed(id: i64) -> i64 {
    if deterministic_rng_seed() {
        return id * 7919;
    }
    let nanos = Utc::now().timestamp_nanos_opt().unwrap_or(0);
    id * 7919 + nanos % 1_000_003
}

impl Observation {
    /// Wrap a captured frame (Go's `NewObservation`): converts the frame to a
    /// dense RGB buffer and links the previous observation for diff-based
    /// probers.
    ///
    /// Returns an owned observation; set its metadata fields and wrap it in
    /// `Arc` (or call [`Observation::new_shared`]).
    pub fn new(id: i64, img: Option<Arc<Frame>>, prev: Option<Arc<Observation>>) -> Observation {
        let (pix, w, h) = match &img {
            Some(frame) => to_rgb(frame),
            None => (Vec::new(), 0, 0),
        };
        Observation::new_with_pix(id, img, prev, pix, w, h, false)
    }

    /// Wrap an already converted frame (Go's `newObservation`): `pix` may be
    /// copied from the previous observation when the frame did not change
    /// (`same == true`).
    pub fn new_with_pix(
        id: i64,
        img: Option<Arc<Frame>>,
        prev: Option<Arc<Observation>>,
        pix: Vec<Rgb>,
        w: i32,
        h: i32,
        same: bool,
    ) -> Observation {
        let seed = observation_seed(id);
        // Only the previous frame is ever compared against: the chain of
        // frames is cut here so that history is not kept alive by the newest
        // frame (every frame holds a full pixel buffer).
        if let Some(p) = &prev {
            p.clear_chain();
        }
        Observation {
            id,
            at: Utc::now(),
            img,
            w,
            h,
            pix,
            same_pixels: same,
            windows: Mutex::new(String::new()),
            cursor_x: AtomicI32::new(0),
            cursor_y: AtomicI32::new(0),
            has_cursor: AtomicBool::new(false),
            capture_latency_nanos: AtomicU64::new(0),
            space_lock: OnceLock::new(),
            state: Mutex::new(ObsState {
                evidence: HashMap::new(),
                runs: Vec::new(),
                ran: HashSet::new(),
                seq: 0,
                rng: StdRng::seed_from_u64(seed as u64),
                profiles: HashMap::new(),
                sentinel: Vec::new(),
                entropy: 0.0,
                entropy_done: false,
                reads_by_prober: HashMap::new(),
                reads_total: 0,
                thumb: None,
            }),
            read_mu: Mutex::new(ReadLog::default()),
            flags: ObsFlags {
                read_text: AtomicBool::new(true),
                host_x11: AtomicBool::new(false),
                static_only: AtomicBool::new(false),
                force_letter_page: AtomicBool::new(false),
            },
            hint: Mutex::new(Rect::default()),
            colors: Mutex::new(Vec::new()),
            color_shift_bits: AtomicU64::new(0),
            prev_ref: Mutex::new(prev),
            diff_ref: Mutex::new(None),
            page_areas: Mutex::new(None),
            layers_cache: Mutex::new(LayersCache::default()),
        }
    }

    /// Wrap a captured frame in a shared observation (`Arc`).
    pub fn new_shared(
        id: i64,
        img: Option<Arc<Frame>>,
        prev: Option<Arc<Observation>>,
    ) -> Arc<Observation> {
        Arc::new(Observation::new(id, img, prev))
    }

    fn lock_state(&self) -> MutexGuard<'_, ObsState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_reads(&self) -> MutexGuard<'_, ReadLog> {
        self.read_mu.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Drops the link to the previous frame so old frame buffers can be
    /// reclaimed (Go's `s.frames[0].prev = nil` in `Space.SelfHeal`).
    pub(crate) fn clear_prev(&self) {
        if let Ok(mut p) = self.prev_ref.lock() {
            *p = None;
        }
    }

    fn clear_chain(&self) {
        if let Ok(mut p) = self.prev_ref.lock() {
            *p = None;
        }
        if let Ok(mut d) = self.diff_ref.lock() {
            *d = None;
        }
    }

    /// Attach the space this frame belongs to (its desktop image gates
    /// evidence). Ignored when a space is already attached.
    pub fn set_space(&self, space: Arc<Space>) {
        let _ = self.space_lock.set(space);
    }

    /// The space this frame belongs to, if any.
    pub fn space(&self) -> Option<&Arc<Space>> {
        self.space_lock.get()
    }

    // ---- frame metadata set once by the space ---------------------------

    /// The X11 window list JSON (diagnostics only, never evidence).
    pub fn windows(&self) -> String {
        self.windows.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Set the X11 window list JSON.
    pub fn set_windows(&self, windows: impl Into<String>) {
        *self.windows.lock().unwrap_or_else(|e| e.into_inner()) = windows.into();
    }

    /// Whether a window list is attached (cheap check without cloning it).
    pub fn has_windows(&self) -> bool {
        !self.windows.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }

    /// The pointer position and whether it is known.
    pub fn cursor(&self) -> (i32, i32, bool) {
        (
            self.cursor_x.load(Ordering::SeqCst),
            self.cursor_y.load(Ordering::SeqCst),
            self.has_cursor.load(Ordering::SeqCst),
        )
    }

    /// The pointer x coordinate.
    pub fn cursor_x(&self) -> i32 {
        self.cursor_x.load(Ordering::SeqCst)
    }

    /// The pointer y coordinate.
    pub fn cursor_y(&self) -> i32 {
        self.cursor_y.load(Ordering::SeqCst)
    }

    /// Whether the pointer position is known.
    pub fn has_cursor(&self) -> bool {
        self.has_cursor.load(Ordering::SeqCst)
    }

    /// Set the pointer position.
    pub fn set_cursor(&self, x: i32, y: i32, has_cursor: bool) {
        self.cursor_x.store(x, Ordering::SeqCst);
        self.cursor_y.store(y, Ordering::SeqCst);
        self.has_cursor.store(has_cursor, Ordering::SeqCst);
    }

    /// The capture latency of the frame.
    pub fn capture_latency(&self) -> Duration {
        Duration::from_nanos(self.capture_latency_nanos.load(Ordering::SeqCst))
    }

    /// Set the capture latency of the frame.
    pub fn set_capture_latency(&self, d: Duration) {
        self.capture_latency_nanos.store(d.as_nanos().min(u64::MAX as u128) as u64, Ordering::SeqCst);
    }

    // ---- flags mutable after creation ------------------------------------

    /// Labels are to be read as text (full observations).
    pub fn read_text(&self) -> bool {
        self.flags.read_text.load(Ordering::SeqCst)
    }

    /// Set whether labels are read as text.
    pub fn set_read_text(&self, v: bool) {
        self.flags.read_text.store(v, Ordering::SeqCst);
    }

    /// The window list is the real X display's (a synthetic list is complete
    /// as given).
    pub fn host_x11(&self) -> bool {
        self.flags.host_x11.load(Ordering::SeqCst)
    }

    /// Set whether the window list is the real X display's.
    pub fn set_host_x11(&self, v: bool) {
        self.flags.host_x11.store(v, Ordering::SeqCst);
    }

    /// Run only static probers (diff probers would mistake a change for the
    /// concept).
    pub fn static_only(&self) -> bool {
        self.flags.static_only.load(Ordering::SeqCst)
    }

    /// Set static-only probing.
    pub fn set_static_only(&self, v: bool) {
        self.flags.static_only.store(v, Ordering::SeqCst);
    }

    /// The letter reader reads the browser page's own labels on this
    /// observation (a browser crash page is read from its labels).
    pub fn force_letter_page(&self) -> bool {
        self.flags.force_letter_page.load(Ordering::SeqCst)
    }

    /// Set whether the letter reader reads the browser page's labels.
    pub fn set_force_letter_page(&self, v: bool) {
        self.flags.force_letter_page.store(v, Ordering::SeqCst);
    }

    /// Area an expectation is looked for in (zero = whole screen).
    pub fn hint(&self) -> Rect {
        *self.hint.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Set the expectation hint area.
    pub fn set_hint(&self, r: Rect) {
        *self.hint.lock().unwrap_or_else(|e| e.into_inner()) = r;
    }

    /// The dominant colors among the sparse samples of the frame.
    pub fn colors(&self) -> Vec<ColorShare> {
        self.colors.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Set the dominant colors among the sparse samples.
    pub fn set_colors(&self, colors: Vec<ColorShare>) {
        *self.colors.lock().unwrap_or_else(|e| e.into_inner()) = colors;
    }

    /// How much the color distribution of the sparse samples moved since the
    /// previous frame.
    pub fn color_shift(&self) -> f64 {
        f64::from_bits(self.color_shift_bits.load(Ordering::SeqCst))
    }

    /// Set the color shift.
    pub fn set_color_shift(&self, v: f64) {
        self.color_shift_bits.store(v.to_bits(), Ordering::SeqCst);
    }

    /// The frame that diff-based probers compare against: the explicit
    /// reference when set (e.g. the frame before an action), else the
    /// previous observation.
    pub fn prev(&self) -> Option<Arc<Observation>> {
        if let Ok(d) = self.diff_ref.lock()
            && let Some(r) = d.as_ref()
        {
            return Some(r.clone());
        }
        self.prev_ref.lock().ok().and_then(|p| p.clone())
    }

    /// The explicit diff reference (Go's `DiffRef` field), if set.
    pub fn diff_ref(&self) -> Option<Arc<Observation>> {
        self.diff_ref.lock().ok().and_then(|d| d.clone())
    }

    /// Set the explicit diff reference (the frame before an action).
    pub fn set_diff_ref(&self, reference: Option<Arc<Observation>>) {
        if let Ok(mut d) = self.diff_ref.lock() {
            *d = reference;
        }
    }

    /// The cached browser page body areas (`browserui.rs`).
    pub fn page_areas_cache(&self) -> Option<Vec<Rect>> {
        self.page_areas.lock().ok().and_then(|g| g.clone())
    }

    /// Store the browser page body areas.
    pub fn set_page_areas_cache(&self, areas: Vec<Rect>) {
        if let Ok(mut g) = self.page_areas.lock() {
            *g = Some(areas);
        }
    }

    // ---- deterministic RNG -------------------------------------------------

    /// Run `f` with the observation's deterministic random source.
    pub fn with_rng<R>(&self, f: impl FnOnce(&mut StdRng) -> R) -> R {
        let mut st = self.lock_state();
        f(&mut st.rng)
    }

    /// A uniform random integer in `[0, n)` (0 when `n <= 1`).
    pub fn next_intn(&self, n: i32) -> i32 {
        if n <= 1 {
            return 0;
        }
        self.with_rng(|r| r.random_range(0..n))
    }

    /// A uniform random float in `[0, 1)`.
    pub fn next_f64(&self) -> f64 {
        self.with_rng(|r| r.random::<f64>())
    }

    // ---- evidence ----------------------------------------------------------

    /// Whether two observations show exactly the same pixels: a shared
    /// buffer (the same frame) or equal bytes.
    pub fn has_same_pixels(&self, p: &Observation) -> bool {
        if self.w != p.w || self.h != p.h || self.pix.len() != p.pix.len() || self.pix.is_empty() {
            return false;
        }
        if std::ptr::eq(self.pix.as_ptr(), p.pix.as_ptr()) {
            return true;
        }
        pix_equal(&self.pix, &p.pix)
    }

    /// Let the probers whose id has the prefix run again on this observation
    /// (a look over a wider area after a focused one found nothing).
    pub fn rerun(&self, prefix: &str) {
        let want = format!("{prefix}|");
        let mut st = self.lock_state();
        st.ran.retain(|k| !k.starts_with(&want));
    }

    /// Record evidence produced by a prober, assigning its id (`e1`, `e2`,
    /// …) and timestamp.
    pub fn add(&self, mut e: Evidence) -> Arc<Evidence> {
        let mut st = self.lock_state();
        st.seq += 1;
        e.id = format!("e{}", st.seq);
        if is_zero_time(&e.at) {
            e.at = Utc::now();
        }
        let e = Arc::new(e);
        st.evidence.entry(e.concept_id.clone()).or_default().push(e.clone());
        e
    }

    /// Move an evidence to another concept (a glyph read as a 5 that the
    /// pad's grid places where the 6 is: the same pixels, another name).
    /// Returns the updated evidence, or `None` when it is not on this frame.
    pub fn reclassify(&self, evidence_id: &str, concept_id: &str) -> Option<Arc<Evidence>> {
        let mut st = self.lock_state();
        let mut found: Option<(String, Arc<Evidence>)> = None;
        for (cid, list) in st.evidence.iter() {
            if let Some(pos) = list.iter().position(|x| x.id == evidence_id) {
                found = Some((cid.clone(), list[pos].clone()));
                break;
            }
        }
        let (old_cid, old) = found?;
        if let Some(list) = st.evidence.get_mut(&old_cid) {
            list.retain(|x| x.id != evidence_id);
        }
        let mut updated = (*old).clone();
        updated.concept_id = concept_id.to_string();
        let updated = Arc::new(updated);
        st.evidence.entry(concept_id.to_string()).or_default().push(updated.clone());
        Some(updated)
    }

    /// The evidence collected for a concept — without what lies on the
    /// remembered desktop: the desktop is the whole screen but the panels and
    /// what covers it, whatever its colors, entropy or pattern (a wallpaper is
    /// desktop as much as a flat color), and a candidate whose pixels are the
    /// desktop image at that place is texture, not a thing. Only cells the
    /// engine has actually seen as desktop count; where it has not, nothing is
    /// dropped. Decided once per evidence.
    pub fn evidence(&self, concept_id: &str) -> Vec<Arc<Evidence>> {
        let mut st = self.lock_state();
        let all: Vec<Arc<Evidence>> =
            st.evidence.get(concept_id).cloned().unwrap_or_default();
        let gate = self.space().is_some_and(|s| {
            !background_gate_exempt(concept_id) && s.any_background_known()
        });
        if gate {
            let panels: Vec<Arc<Evidence>> =
                st.evidence.get(PANEL_CONCEPT).cloned().unwrap_or_default();
            let mut out: Vec<Arc<Evidence>> = Vec::with_capacity(all.len());
            for e in all {
                if !e.gate_checked {
                    let mut ev = (*e).clone();
                    ev.gate_checked = true;
                    // What the title bar prober placed is a window by its own
                    // top band: the desktop may have been learned under a
                    // window that was open at startup, and must not hide it.
                    // The window manager's word is not pixels either: a
                    // minimized window's entry lies on the desktop by nature
                    // and is still true; and what lies inside a window the
                    // window manager lists is never "on the desktop".
                    ev.gated = ev.prober_id != "pixel.titlebar"
                        && ev.prober_id != "x11.windows"
                        && !self.under_x11_window(ev.rect)
                        && self.on_background(concept_id, &ev, &panels);
                    if !ev.gated {
                        out.push(Arc::new(ev));
                    }
                    continue;
                }
                if !e.gated {
                    out.push(e);
                }
            }
            st.evidence.insert(concept_id.to_string(), out.clone());
            return out;
        }
        all
    }

    /// Whether an evidence lies mostly inside an application window the
    /// window manager lists (and so is not the desktop).
    fn under_x11_window(&self, r: Rect) -> bool {
        if !self.has_windows() || r.area() == 0 {
            return false;
        }
        for w in x11_windows_of(self) {
            if !w.app() || w.minimized {
                continue;
            }
            let wr = w.rect();
            if wr.area() == 0 {
                continue;
            }
            if wr.intersection(&r).area() * 10 >= r.area() * 6 {
                return true;
            }
        }
        false
    }

    /// Whether an evidence lies on the empty desktop. Called with the state
    /// lock held; `panels` is the panel evidence taken under that lock.
    fn on_background(&self, concept_id: &str, e: &Evidence, panels: &[Arc<Evidence>]) -> bool {
        if concept_id == PANEL_CONCEPT && !e.detail_bool("partial") && e.rect.w() >= self.w / 2 {
            return false; // the panel is where the desktop ends, not on it
        }
        // What lies in a panel is part of the panel (a button, a clock, a
        // workspace cell), never the desktop's own texture — even where the
        // desktop memory holds the panel's pixels (learned while it was there).
        if concept_id != "background" {
            for pn in panels {
                if pn.detail_bool("partial") {
                    continue;
                }
                if pn.rect.intersection(&e.rect).area() * 10 >= e.rect.area() * 6 {
                    return false;
                }
            }
        }
        let mut known = 0;
        let mut hits = 0;
        for gy in 0..3 {
            for gx in 0..4 {
                let x = (self.w - 1)
                    .min(0.max(e.rect.x0 + (2 * gx + 1) * e.rect.w().max(1) / 8));
                let y = (self.h - 1)
                    .min(0.max(e.rect.y0 + (2 * gy + 1) * e.rect.h().max(1) / 6));
                let Some(f) = self.space().and_then(|s| s.background_at(x, y)) else {
                    continue;
                };
                known += 1;
                if let Some(px) = self.pix.get((y * self.w + x) as usize)
                    && dist(*px, f) <= BACKGROUND_TOLERANCE
                {
                    hits += 1;
                }
            }
        }
        known >= 6 && hits * 10 >= known * 9
    }

    /// The evidence of a concept without the background gate (Go's
    /// `evidenceAll`).
    pub fn evidence_all(&self, concept_id: &str) -> Vec<Arc<Evidence>> {
        self.lock_state().evidence.get(concept_id).cloned().unwrap_or_default()
    }

    /// Every evidence of the observation, sorted by id.
    pub fn all_evidence(&self) -> Vec<Arc<Evidence>> {
        let st = self.lock_state();
        let mut out: Vec<Arc<Evidence>> = st.evidence.values().flatten().cloned().collect();
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    /// The number of evidence items.
    pub fn evidence_count(&self) -> i32 {
        self.lock_state().evidence.values().map(|l| l.len()).sum::<usize>() as i32
    }

    /// Every evidence of the frame by concept, before the background gate
    /// (debugging).
    pub fn raw_evidence(&self) -> HashMap<String, Vec<Arc<Evidence>>> {
        self.lock_state().evidence.clone()
    }

    /// Keep only the evidence of `concept_id` for which `f` returns true;
    /// returns how many were removed.
    pub fn retain_evidence(&self, concept_id: &str, f: impl Fn(&Evidence) -> bool) -> usize {
        let mut st = self.lock_state();
        let Some(list) = st.evidence.get_mut(concept_id) else {
            return 0;
        };
        let before = list.len();
        list.retain(|e| f(e));
        before - list.len()
    }

    /// Replace the evidence of `concept_id` with `list`.
    pub fn set_evidence_list(&self, concept_id: &str, list: Vec<Arc<Evidence>>) {
        self.lock_state().evidence.insert(concept_id.to_string(), list);
    }

    /// Apply `f` to the evidence with the given id, wherever it is stored.
    /// Returns the updated evidence, or `None` when it is not on this frame.
    pub fn update_evidence(
        &self,
        evidence_id: &str,
        f: impl FnOnce(&mut Evidence),
    ) -> Option<Arc<Evidence>> {
        let mut st = self.lock_state();
        for list in st.evidence.values_mut() {
            if let Some(pos) = list.iter().position(|e| e.id == evidence_id) {
                let mut ev = (*list[pos]).clone();
                f(&mut ev);
                ev.id = evidence_id.to_string();
                let ev = Arc::new(ev);
                list[pos] = ev.clone();
                return Some(ev);
            }
        }
        None
    }

    // ---- prober runs -------------------------------------------------------

    /// Whether a prober already ran for the cache key.
    pub fn ran(&self, key: &str) -> bool {
        self.lock_state().ran.contains(key)
    }

    /// Whether the UI is looking at the engine's internals right now (the
    /// debug tab, the state snapshot, the probed-pixels overlay): only then
    /// are the per-run prober records and the per-prober read maps kept. An
    /// observation not tied to a space (a bare unit-test object) keeps them.
    pub fn debug_recording(&self) -> bool {
        self.space().map_or(true, |s| s.debug_active())
    }

    /// Record that a prober ran for a concept/anchor: the `ran` set is the
    /// per-observation dedupe. The per-run record ([`ProberRun`]: latency,
    /// hits, pixels — the debug view's prober table and the state snapshot's
    /// prober list) is only pushed while the UI is looking at the internals
    /// (`Space::debug_active`); when nothing looks, nothing is allocated.
    pub fn mark_ran(&self, key: &str, prober_id: &str, concept_id: &str, scope: &str) {
        let keep = self.debug_recording();
        let mut st = self.lock_state();
        st.ran.insert(key.to_string());
        if keep {
            st.runs.push(ProberRun {
                prober_id: prober_id.to_string(),
                concept_id: concept_id.to_string(),
                scope: scope.to_string(),
                at: Utc::now(),
                ..Default::default()
            });
        }
    }

    /// Fill in the latency, hit count and pixel count of the last run.
    pub fn complete_run(&self, latency: Duration, hits: i32, pixels: i32) {
        let n = pixels.max(0) as usize;
        let mut st = self.lock_state();
        st.reads_total += n;
        // The per-run record and the per-prober read map are debug data: only
        // updated while the UI looks at the engine's internals.
        if !self.debug_recording() {
            return;
        }
        if let Some(last) = st.runs.last_mut() {
            last.latency_ms = latency.as_micros() as f64 / 1000.0;
            last.hits = hits;
            last.pixels = pixels;
            let prober_id = last.prober_id.clone();
            *st.reads_by_prober.entry(prober_id).or_insert(0) += n;
        }
    }

    /// The prober runs of this observation.
    pub fn runs(&self) -> Vec<ProberRun> {
        self.lock_state().runs.clone()
    }

    /// The number of pixels read by probers so far.
    pub fn pixels_probed(&self) -> usize {
        self.lock_state().reads_total
    }

    /// The pixel reads per prober.
    pub fn reads_by_prober(&self) -> HashMap<String, i32> {
        self.lock_state()
            .reads_by_prober
            .iter()
            .map(|(k, v)| (k.clone(), *v as i32))
            .collect()
    }

    /// The cached sparse strip profile under `key` (see `probers.rs`).
    pub fn profile(&self, key: &str) -> Option<Arc<StripProfile>> {
        self.lock_state().profiles.get(key).cloned()
    }

    /// Cache the sparse strip profile under `key`.
    pub fn set_profile(&self, key: &str, sp: Arc<StripProfile>) {
        self.lock_state().profiles.insert(key.to_string(), sp);
    }

    // ---- pixel read recording (debug overlay) -----------------------------

    /// Remember a pixel read for the overlay (bounded).
    pub fn record_read(&self, x: i32, y: i32, prober: &str) {
        if !(0..=u16::MAX as i32).contains(&x) || !(0..=u16::MAX as i32).contains(&y) {
            return;
        }
        let mut log = self.lock_reads();
        if log.points.len() >= MAX_READ_POINTS {
            return;
        }
        let idx = match log.prober_idx.get(prober) {
            Some(&i) => i,
            None => {
                if log.names.len() >= MAX_READ_PROBERS {
                    return;
                }
                let i = log.names.len() as u8;
                log.names.push(prober.to_string());
                log.prober_idx.insert(prober.to_string(), i);
                i
            }
        };
        log.points.push(ReadPoint { x: x as u16, y: y as u16, p: idx });
    }

    /// The recorded pixel reads and their prober names (debug overlay).
    pub fn read_points(&self) -> (Vec<String>, Vec<ReadPoint>) {
        let log = self.lock_reads();
        (log.names.clone(), log.points.clone())
    }

    /// The number of recorded pixel reads.
    pub fn read_points_len(&self) -> usize {
        self.lock_reads().points.len()
    }

    // ---- sentinel and frame entropy ----------------------------------------

    /// Sample a fixed sparse grid of the frame (not counted as prober reads);
    /// comparing the samples of two frames yields the entropy between them.
    pub fn sentinel(&self) -> Vec<Rgb> {
        let mut st = self.lock_state();
        if !st.sentinel.is_empty() {
            return st.sentinel.clone();
        }
        let (w, h) = (self.w, self.h);
        if w <= 0 || h <= 0 {
            return Vec::new();
        }
        const COLS: i32 = 16;
        const ROWS: i32 = 9;
        let mut samples = Vec::with_capacity((COLS * ROWS + 112) as usize);
        for gy in 0..ROWS {
            for gx in 0..COLS {
                let x = (2 * gx + 1) * w / (2 * COLS);
                let y = (2 * gy + 1) * h / (2 * ROWS);
                samples.push(self.pix.get((y * w + x) as usize).copied().unwrap_or_default());
            }
        }
        // Same points for every frame of a size.
        let mut rng = StdRng::seed_from_u64((w as i64 * 1_000_003 + h as i64) as u64);
        for _ in 0..112 {
            let x = rng.random_range(0..w);
            let y = rng.random_range(0..h);
            samples.push(self.pix.get((y * w + x) as usize).copied().unwrap_or_default());
        }
        st.sentinel = samples;
        st.sentinel.clone()
    }

    /// The fraction of sentinel samples that changed between this frame and
    /// its reference frame (0 when there is none).
    pub fn entropy(&self) -> f64 {
        {
            let st = self.lock_state();
            if st.entropy_done {
                return st.entropy;
            }
        }
        self.lock_state().entropy_done = true;
        let Some(reference) = self.prev() else {
            return 0.0;
        };
        if reference.w != self.w || reference.h != self.h {
            return 0.0;
        }
        let a = self.sentinel();
        let b = reference.sentinel();
        if a.is_empty() || a.len() != b.len() {
            return 0.0;
        }
        let changed = a.iter().zip(b.iter()).filter(|(x, y)| dist(**x, **y) > 40).count();
        let v = changed as f64 / a.len() as f64;
        self.lock_state().entropy = v;
        v
    }

    /// A cached JPEG of the frame scaled to `max_w` pixels wide (display
    /// only; this is not part of probing).
    pub fn thumbnail(&self, max_w: i32) -> anyhow::Result<Vec<u8>> {
        {
            let st = self.lock_state();
            if let Some(t) = &st.thumb {
                return Ok(t.clone());
            }
        }
        let max_w = max_w.max(1);
        let mut factor = 1i32;
        while factor < self.w.max(1) && self.w / factor > max_w {
            factor += 1;
        }
        let (w, h, data) = if factor > 1 {
            let (pix, ow, oh) = downscale(&self.pix, self.w, self.h, factor);
            (ow, oh, pix_to_rgba(&pix))
        } else if let Some(img) = &self.img {
            (img.w as i32, img.h as i32, img.data.clone())
        } else {
            (self.w, self.h, pix_to_rgba(&self.pix))
        };
        if w <= 0 || h <= 0 {
            anyhow::bail!("empty observation frame");
        }
        let buf = image::RgbaImage::from_raw(w as u32, h as u32, data)
            .ok_or_else(|| anyhow::anyhow!("invalid frame size"))?;
        let mut out = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 72);
        enc.encode_image(&buf).map_err(|e| anyhow::anyhow!("jpeg encode: {e}"))?;
        self.lock_state().thumb = Some(out.clone());
        Ok(out)
    }

    /// The frame summary for the UI. The prober-run count and the per-prober
    /// read map are debug data: cloned only while the UI looks at the engine's
    /// internals (the episode's own frame summary is kept either way).
    pub fn info(&self) -> FrameInfo {
        let debug = self.debug_recording();
        let runs = if debug { self.runs() } else { Vec::new() };
        let mut info = FrameInfo {
            id: self.id,
            at: self.at,
            width: self.w,
            height: self.h,
            latency_ms: self.capture_latency().as_micros() as f64 / 1000.0,
            evidence: self.evidence_count(),
            prober_runs: runs.len() as i32,
            pixels_probed: self.pixels_probed() as i32,
            pixels_total: self.w * self.h,
            probed_share: 0.0,
            entropy: round_to(self.entropy(), 4),
            reads_by_prober: if debug { self.reads_by_prober() } else { HashMap::new() },
        };
        if info.pixels_total > 0 {
            info.probed_share =
                round_to(info.pixels_probed as f64 / info.pixels_total as f64, 5);
        }
        info
    }

    /// The current evidence sequence number.
    pub fn evidence_seq(&self) -> i64 {
        self.lock_state().seq
    }

    /// The timestamp given to evidence published for this observation (Go's
    /// `evidenceTime`, defined in layers.go).
    pub fn evidence_time(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// The concept id of the desktop panel (Go's `CPanel`).
const PANEL_CONCEPT: &str = "desktop.panel";
/// How far from the remembered desktop image a desktop pixel may be (Go's
/// `bgTolerance` in space.go).
const BACKGROUND_TOLERANCE: i32 = 28;

/// The concepts that are the desktop itself or lie on it without covering it
/// (the cursor).
fn background_gate_exempt(concept_id: &str) -> bool {
    matches!(
        concept_id,
        "background"
            | "desktop"
            | "de.lock-screen"
            | "desktop.cursor"
            | "desktop.window-header" // a title bar is never the empty desktop, even where the desktop was learned under it
            | "desktop.menu"
            | "desktop.context-menu"
            | "desktop.dropdown"
            | "desktop.dialog"
    )
}

/// Build an RGBA buffer (opaque) from an RGB buffer.
fn pix_to_rgba(pix: &[Rgb]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pix.len() * 4);
    for c in pix {
        out.extend_from_slice(&[c.r, c.g, c.b, 0xff]);
    }
    out
}

/// Up to `n` evidence items sorted by confidence (>= `min_conf`).
pub fn top_evidence(list: &[Arc<Evidence>], n: usize, min_conf: f64) -> Vec<Arc<Evidence>> {
    let mut out: Vec<Arc<Evidence>> =
        list.iter().filter(|e| e.conf >= min_conf).cloned().collect();
    out.sort_by(|a, b| b.conf.partial_cmp(&a.conf).unwrap_or(std::cmp::Ordering::Equal));
    out.truncate(n);
    out
}

/// Print a `[concept-space]` prefixed diagnostic line to stderr (Go's
/// `logf`).
pub fn logf(msg: impl AsRef<str>) {
    eprintln!("[concept-space] {}", msg.as_ref());
}

/// Describes an observation frame for the UI.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FrameInfo {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub width: i32,
    pub height: i32,
    pub latency_ms: f64,
    pub evidence: i32,
    pub prober_runs: i32,
    pub pixels_probed: i32,
    pub pixels_total: i32,
    pub probed_share: f64,
    pub entropy: f64,
    pub reads_by_prober: HashMap<String, i32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obs_with_frame(w: u32, h: u32, color: [u8; 4]) -> Arc<Observation> {
        let frame = Arc::new(Frame::filled(w, h, color));
        Observation::new_shared(0, Some(frame), None)
    }

    #[test]
    fn evidence_detail_helpers() {
        let mut e = Evidence::default();
        assert_eq!(e.detail_string("k"), "");
        assert!(!e.detail_bool("k"));
        assert_eq!(e.detail_float("k"), 0.0);
        e.set_detail("s", "hello world");
        e.set_detail("b", true);
        e.set_detail("n", 2.5);
        e.set_detail("i", 3);
        assert_eq!(e.detail_string("s"), "hello world");
        assert!(e.detail_bool("b"));
        assert_eq!(e.detail_float("n"), 2.5);
        assert_eq!(e.detail_float("i"), 3.0);
        assert_eq!(e.detail_i64("i"), 3);

        let where_map = HashMap::from([
            ("s".to_string(), json!("WORLD")),
            ("n".to_string(), json!(2.0)),
            ("i".to_string(), json!(3)),
        ]);
        assert!(e.matches(&where_map));
        assert!(!e.matches(&HashMap::from([("s".to_string(), json!("missing"))])));
        assert!(!e.matches(&HashMap::from([("n".to_string(), json!(3.0))])));
        assert!(e.matches(&HashMap::new()));
    }

    #[test]
    fn evidence_json_uses_go_field_names() {
        let e = Evidence::new("desktop.window", "pixel.regions", 0.8, Rect::new(1, 2, 3, 4));
        let v = serde_json::to_value(&e).expect("serialize");
        assert_eq!(v["concept"], "desktop.window");
        assert_eq!(v["prober"], "pixel.regions");
        assert_eq!(v["conf"], 0.8);
        assert_eq!(v["rect"]["x1"], 3);
        assert!(v.get("latencyMs").is_some());
        assert!(v.get("details").is_none(), "omitempty");
        let back: Evidence = serde_json::from_value(v).expect("deserialize");
        assert_eq!(back.concept_id, "desktop.window");
        assert_eq!(back.prober_id, "pixel.regions");
    }

    #[test]
    fn add_assigns_sequential_ids_and_timestamps() {
        let obs = obs_with_frame(10, 10, [0, 0, 0, 255]);
        let e1 = obs.add(Evidence::new("a", "p", 0.5, Rect::new(0, 0, 1, 1)));
        let e2 = obs.add(Evidence::new("b", "p", 0.6, Rect::new(0, 0, 1, 1)));
        assert_eq!(e1.id, "e1");
        assert_eq!(e2.id, "e2");
        assert!(!is_zero_time(&e1.at));
        assert_eq!(obs.evidence_count(), 2);
        assert_eq!(obs.evidence("a").len(), 1);
        assert_eq!(obs.evidence("a")[0].id, "e1");
        let all = obs.all_evidence();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, "e1");
        assert_eq!(obs.raw_evidence().len(), 2);
    }

    #[test]
    fn reclassify_moves_evidence_between_concepts() {
        let obs = obs_with_frame(10, 10, [0, 0, 0, 255]);
        let e = obs.add(Evidence::new("digit.5", "p", 0.9, Rect::new(0, 0, 5, 5)));
        let moved = obs.reclassify(&e.id, "digit.6").expect("found");
        assert_eq!(moved.concept_id, "digit.6");
        assert!(obs.evidence("digit.5").is_empty());
        assert_eq!(obs.evidence("digit.6").len(), 1);
        assert_eq!(obs.evidence("digit.6")[0].id, "e1");
        assert!(obs.reclassify("missing", "x").is_none());
    }

    #[test]
    fn update_and_retain_evidence() {
        let obs = obs_with_frame(10, 10, [0, 0, 0, 255]);
        let e = obs.add(Evidence::new("a", "p", 0.5, Rect::new(0, 0, 1, 1)));
        let up = obs.update_evidence(&e.id, |e| e.conf = 0.05).expect("updated");
        assert_eq!(up.conf, 0.05);
        assert_eq!(obs.evidence("a")[0].conf, 0.05);
        assert!(obs.update_evidence("missing", |_| {}).is_none());
        let removed = obs.retain_evidence("a", |e| e.conf > 0.5);
        assert_eq!(removed, 1);
        assert!(obs.evidence("a").is_empty());
    }

    #[test]
    fn runs_and_probe_statistics() {
        let obs = obs_with_frame(20, 10, [0, 0, 0, 255]);
        let run = ProberRun { prober_id: "pixel.regions".into(), ..Default::default() };
        obs.mark_ran("pixel.regions|screen", &run.prober_id, &run.concept_id, &run.scope);
        assert!(obs.ran("pixel.regions|screen"));
        obs.complete_run(Duration::from_millis(12), 3, 200);
        let runs = obs.runs();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].hits, 3);
        assert_eq!(runs[0].pixels, 200);
        assert!((runs[0].latency_ms - 12.0).abs() < 1e-9);
        assert_eq!(obs.pixels_probed(), 200);
        assert_eq!(obs.reads_by_prober().get("pixel.regions"), Some(&200));
        obs.rerun("pixel.regions");
        assert!(!obs.ran("pixel.regions|screen"));
        let info = obs.info();
        assert_eq!(info.width, 20);
        assert_eq!(info.height, 10);
        assert_eq!(info.pixels_total, 200);
        assert_eq!(info.probed_share, 1.0);
        assert_eq!(info.prober_runs, 1);
    }

    #[test]
    fn has_same_pixels_compares_dims_and_bytes() {
        let a = obs_with_frame(4, 4, [1, 2, 3, 255]);
        let b = obs_with_frame(4, 4, [1, 2, 3, 255]);
        let c = obs_with_frame(4, 4, [1, 2, 4, 255]);
        let d = obs_with_frame(4, 5, [1, 2, 3, 255]);
        assert!(a.has_same_pixels(&b));
        assert!(!a.has_same_pixels(&c));
        assert!(!a.has_same_pixels(&d));
        let empty = obs_with_frame(0, 0, [0, 0, 0, 0]);
        assert!(!empty.has_same_pixels(&empty));
    }

    #[test]
    fn entropy_measures_changed_sentinel_samples() {
        let f1 = Arc::new(Frame::filled(64, 36, [0, 0, 0, 255]));
        let prev = Observation::new_shared(1, Some(f1.clone()), None);
        // Same frame → no change.
        let same = Observation::new_shared(2, Some(f1), Some(prev.clone()));
        assert_eq!(same.entropy(), 0.0);
        // A fully different frame → everything changed.
        let f2 = Arc::new(Frame::filled(64, 36, [255, 255, 255, 255]));
        let diff = Observation::new_shared(3, Some(f2), Some(same));
        assert!((diff.entropy() - 1.0).abs() < 1e-9);
        // No reference → 0.
        let lone = obs_with_frame(64, 36, [0, 0, 0, 255]);
        assert_eq!(lone.entropy(), 0.0);
    }

    #[test]
    fn new_observation_cuts_the_previous_chain() {
        let f = Arc::new(Frame::filled(8, 8, [0, 0, 0, 255]));
        let a = Observation::new_shared(1, Some(f.clone()), None);
        let b = Observation::new_shared(2, Some(f.clone()), Some(a.clone()));
        assert!(b.prev().is_some());
        assert!(a.prev().is_none(), "the newest frame cuts the chain");
        let c = Observation::new_shared(3, Some(f), Some(b.clone()));
        assert!(b.prev().is_none());
        assert!(c.prev().is_some());
    }

    #[test]
    fn deterministic_seed_knob_makes_seeds_repeatable() {
        let prev = deterministic_rng_seed();
        set_deterministic_rng_seed(true);
        let s1 = observation_seed(42);
        let s2 = observation_seed(42);
        assert_eq!(s1, s2);
        assert_eq!(s1, 42 * 7919);
        // Two observations with the same id make the same random draws.
        let a = obs_with_frame(10, 10, [0, 0, 0, 255]);
        let b = obs_with_frame(10, 10, [0, 0, 0, 255]);
        for _ in 0..8 {
            assert_eq!(a.next_intn(1000), b.next_intn(1000));
            assert_eq!(a.next_f64(), b.next_f64());
        }
        set_deterministic_rng_seed(prev);
    }

    #[test]
    fn record_read_is_bounded_and_maps_prober_names() {
        let obs = obs_with_frame(10, 10, [0, 0, 0, 255]);
        obs.record_read(3, 4, "pixel.a");
        obs.record_read(5, 6, "pixel.b");
        obs.record_read(7, 8, "pixel.a");
        let (names, pts) = obs.read_points();
        assert_eq!(names, vec!["pixel.a".to_string(), "pixel.b".to_string()]);
        assert_eq!(pts.len(), 3);
        assert_eq!(pts[0], ReadPoint { x: 3, y: 4, p: 0 });
        assert_eq!(pts[2], ReadPoint { x: 7, y: 8, p: 0 });
        assert_eq!(obs.read_points_len(), 3);
        // Negative coordinates are ignored rather than wrapping.
        obs.record_read(-1, 0, "pixel.a");
        assert_eq!(obs.read_points_len(), 3);
    }

    #[test]
    fn scope_key_uses_anchor_or_screen() {
        let scope = Scope::default();
        assert_eq!(scope.key(), "screen");
        let scope = Scope {
            anchor: Some(Arc::new(Evidence { id: "e9".into(), ..Default::default() })),
            ..Default::default()
        };
        assert_eq!(scope.key(), "e9");
    }

    #[test]
    fn top_evidence_filters_and_sorts() {
        let list = vec![
            Arc::new(Evidence { id: "e1".into(), conf: 0.1, ..Default::default() }),
            Arc::new(Evidence { id: "e2".into(), conf: 0.9, ..Default::default() }),
            Arc::new(Evidence { id: "e3".into(), conf: 0.5, ..Default::default() }),
        ];
        let top = top_evidence(&list, 2, 0.2);
        assert_eq!(top.len(), 2);
        assert_eq!(top[0].id, "e2");
        assert_eq!(top[1].id, "e3");
    }

    #[test]
    fn prober_registry_keeps_registration_order() {
        struct Fake(&'static str);
        impl Prober for Fake {
            fn id(&self) -> &str {
                self.0
            }
            fn kind(&self) -> &str {
                "pixel"
            }
            fn desc(&self) -> &str {
                "fake"
            }
            fn needs(&self) -> Vec<String> {
                Vec::new()
            }
            fn probe(
                &self,
                _ctx: &Ctx,
                _obs: &Observation,
                _px: &Pixels,
                _scope: &Scope,
            ) -> anyhow::Result<Vec<Evidence>> {
                Ok(Vec::new())
            }
        }
        let reg = ProberRegistry::new();
        reg.register(Arc::new(Fake("b")));
        reg.register(Arc::new(Fake("a")));
        reg.register(Arc::new(Fake("b")));
        let ids: Vec<String> = reg.list().iter().map(|p| p.id().to_string()).collect();
        assert_eq!(ids, vec!["b".to_string(), "a".to_string()]);
        assert_eq!(reg.get("a").map(|p| p.id().to_string()), Some("a".to_string()));
        assert!(reg.get("missing").is_none());
        assert_eq!(reg.len(), 2);
    }

    #[test]
    fn frame_info_json_uses_go_field_names() {
        let info = FrameInfo { id: 7, width: 10, height: 20, pixels_probed: 5, ..Default::default() };
        let v = serde_json::to_value(&info).expect("serialize");
        assert_eq!(v["id"], 7);
        assert_eq!(v["proberRuns"], 0);
        assert_eq!(v["pixelsProbed"], 5);
        assert_eq!(v["pixelsTotal"], 0);
        assert_eq!(v["probedShare"], 0.0);
        assert!(v.get("readsByProber").is_some());
    }

    #[test]
    fn thumbnail_is_a_jpeg() {
        let obs = obs_with_frame(120, 60, [10, 20, 30, 255]);
        let thumb = obs.thumbnail(60).expect("jpeg");
        assert_eq!(&thumb[..2], &[0xff, 0xd8], "JPEG SOI marker");
        // Cached second call.
        assert_eq!(obs.thumbnail(60).expect("jpeg"), thumb);
    }
}
