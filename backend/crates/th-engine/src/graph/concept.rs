//! Port of `backend/internal/execution-engine/concept-space/v1/concept.go`.
//!
//! The concept graph: concepts (nodes), probabilistic relations (edges) and
//! the graph operations used by recognition and planning.
//!
//! The graph is shared across threads and mutated through `&self`: every
//! public method takes a short read/write lock on the private inner state and
//! hands out `Arc` clones, so callers never hold a lock and never observe a
//! half-applied change. Because `Concept` and `Edge` are shared immutably,
//! changing one goes through [`Graph::update_concept`] /
//! [`Graph::update_edge`], which clone-and-replace the shared value.

// Every module starts with this glob (PORTING.md); this foundation file only
// defines the core types, so nothing is imported from the crate root.
#[allow(unused_imports)]
use crate::*;

pub use th_core::{Ctx, Frame, Point, Rect, Rgb};

use std::borrow::Borrow;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard};

use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---------------------------------------------------------------------------
// Relation types used on graph edges.
// ---------------------------------------------------------------------------

/// Subclass: From is a kind of To.
pub const REL_IS_A: &str = "is-a";
/// To must be present/true for From to exist.
pub const REL_REQUIRES: &str = "requires";
/// From consists partly of To.
pub const REL_HAS_PART: &str = "has-part";
/// From is spatially related (To = relation concept).
pub const REL_LOCATED: &str = "located";
/// From's extent has the geometric form To.
pub const REL_HAS_SHAPE: &str = "has-shape";
/// From can receive the action To.
pub const REL_AFFORDS: &str = "affords";
/// After an action on From, expect To within a time window.
pub const REL_EXPECT: &str = "expect";
/// From and To cannot both hold.
pub const REL_EXCLUDES: &str = "excludes";
/// Generic statement (beliefs about the environment).
pub const REL_IS: &str = "is";
/// From brings about To.
pub const REL_CAUSES: &str = "causes";
/// From stands for To.
pub const REL_REPRESENTS: &str = "represents";
/// From typically takes the time span To.
pub const REL_DURATION: &str = "duration";
/// From is colored like To (To = color concept).
pub const REL_HAS_COLOR: &str = "has-color";
/// The goal From is achieved by the action To (parameters in Meta).
pub const REL_MEANS: &str = "means";
/// From can be in the state To.
pub const REL_HAS_STATE: &str = "has-state";
/// From is positioned at To.
pub const REL_HAS_COORDINATE: &str = "has-coordinate";
/// Performing From involves To (a device part).
pub const REL_USES: &str = "uses";
/// From displays or contains To (a file manager shows files).
pub const REL_SHOWS: &str = "shows";
/// From (a program to start, a property to set) is done by running the command To (Meta cmd).
pub const REL_DONE_BY: &str = "done-by";
/// From lies over To, so To cannot be seen (a window over the desktop).
pub const REL_COVERS: &str = "covers";
/// From needs To to be so for its purpose (an observer expects what it looks at to be visible).
pub const REL_EXPECTS: &str = "expects";
/// From is recognized on screen by the prober To.
pub const REL_PROBED_BY: &str = "probed-by";
/// From's reading is confirmed by the validator To (Meta: granularity, args).
pub const REL_VALIDATED_BY: &str = "validated-by";
/// From measures To.
pub const REL_MEASURES: &str = "measures";
/// From collects and sends To away (telemetry, usage data, AI features).
pub const REL_COLLECTS: &str = "collects";
/// From holds To as a value of its own (the engine values privacy).
pub const REL_VALUES: &str = "values";

/// The edges evaluated as a concept's requirement chain during recognition.
fn is_identification_relation(relation: &str) -> bool {
    matches!(relation, REL_REQUIRES | REL_HAS_PART | REL_LOCATED | REL_HAS_SHAPE)
}

// ---------------------------------------------------------------------------
// Concept kinds.
// ---------------------------------------------------------------------------

/// Most fundamental notions.
pub const KIND_ROOT: &str = "root";
/// Meta-concepts (something, anything).
pub const KIND_META: &str = "meta";
/// Notions built from other concepts.
pub const KIND_ABSTRACT: &str = "abstract";
/// Geometric forms.
pub const KIND_GEO: &str = "geometry";
/// Spatial relations.
pub const KIND_RELATION: &str = "relation";
/// Time spans.
pub const KIND_TIME: &str = "time";
/// Actions the engine can perform.
pub const KIND_ACTION: &str = "action";
/// Desktop environment concepts.
pub const KIND_DESKTOP: &str = "desktop";
/// Environment beliefs (fluid).
pub const KIND_ENV: &str = "env";
/// Programs and processes.
pub const KIND_SOFTWARE: &str = "software";
/// Colors (with an rgb attribute).
pub const KIND_COLOR: &str = "color";
/// Glyphs: the written form of a letter, digit or symbol.
pub const KIND_SYMBOL: &str = "symbol";
/// The probers that recognize concepts on screen.
pub const KIND_PROBER: &str = "prober";
/// The validators that confirm a prober's reading.
pub const KIND_VALIDATOR: &str = "validator";
/// What a validator measures.
pub const KIND_MEASURE: &str = "measure";

/// A concept's approximate entropy: what an instance of it measures, how far
/// it may be off, and at which sampling step (pixels) the number is taken.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EntropyProfile {
    /// Typical entropy in bits.
    pub typical: f64,
    /// Allowed deviation in bits.
    pub tolerance: f64,
    /// Sampling step in pixels.
    pub granularity: i32,
}

/// A concept's approximate size on screen, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GeometryProfile {
    /// Minimum width in pixels.
    pub w_min: i32,
    /// Maximum width in pixels.
    pub w_max: i32,
    /// Minimum height in pixels.
    pub h_min: i32,
    /// Maximum height in pixels.
    pub h_max: i32,
    /// Typical width / height.
    pub aspect: f64,
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// A node of the concept space. Its meaning is defined by its edges; the
/// description is kept deliberately minimal.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Concept {
    pub id: String,
    pub name: String,
    pub description: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub probers: Vec<String>,
    /// Prior probability an instance is present on a screen.
    pub prior: f64,
    /// Base rate of its evidence among random candidates.
    pub false_positive: f64,
    /// > 0: taken as satisfied without probing (e.g. computer exists).
    #[serde(skip_serializing_if = "is_zero")]
    pub assumed: f64,
    /// Evaluated on every full observation.
    #[serde(skip_serializing_if = "is_false")]
    pub salient: bool,
    /// Can be the target of a task (resolvable by aliases).
    #[serde(skip_serializing_if = "is_false")]
    pub taskable: bool,
    /// Recognized on screen, never the object of a request.
    #[serde(skip_serializing_if = "is_false")]
    pub passive: bool,
    /// Not listed in "on screen" summaries.
    #[serde(skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// Intrinsic properties (e.g. the rgb of a color).
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub attributes: HashMap<String, Value>,
    /// What an instance of a visual concept approximates: its entropy (bits).
    /// The entropy is a key into the concept space.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entropy: Option<EntropyProfile>,
    /// What an instance of a visual concept approximates: its size on screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geometry: Option<GeometryProfile>,
}

impl Concept {
    /// Whether the concept is something a request can be about (as opposed to
    /// an action, a relation, a state or a time span).
    pub fn is_object(&self) -> bool {
        match self.kind.as_str() {
            KIND_ACTION | KIND_RELATION | KIND_TIME | KIND_ENV | KIND_COLOR | KIND_PROBER
            | KIND_VALIDATOR | KIND_MEASURE => return false,
            _ => {}
        }
        // A passive concept is recognized on screen but is not what a request
        // is about (a menu entry named "Open" is not what "open the file" means).
        !self.hidden && !self.passive
    }

    /// Read a string attribute (empty when absent or not a string).
    pub fn attr_string(&self, key: &str) -> String {
        match self.attributes.get(key) {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        }
    }

    /// Read a boolean attribute (`false` when absent or not a boolean).
    pub fn attr_bool(&self, key: &str) -> bool {
        matches!(self.attributes.get(key), Some(Value::Bool(true)))
    }
}

/// A directed, probabilistic relation between two concepts.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Edge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub relation: String,
    /// Belief that the relation holds.
    pub p: f64,
    #[serde(skip_serializing_if = "is_false")]
    pub optional: bool,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub meta: HashMap<String, Value>,
}

impl Edge {
    /// A stable key for the edge.
    pub fn key(&self) -> String {
        format!("{}|{}>{}", self.from, self.relation, self.to)
    }

    /// A list meta value; a single string counts as a list.
    pub fn meta_strings(&self, key: &str) -> Vec<String> {
        match self.meta.get(key) {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(list)) => {
                let mut out = Vec::new();
                for v in list {
                    if let Value::String(s) = v {
                        out.push(s.clone());
                    }
                }
                out
            }
            _ => Vec::new(),
        }
    }

    /// A boolean meta value (`false` when absent).
    pub fn meta_bool(&self, key: &str) -> bool {
        matches!(self.meta.get(key), Some(Value::Bool(true)))
    }

    /// A string meta value ("" when absent).
    pub fn meta_string(&self, key: &str) -> String {
        match self.meta.get(key) {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        }
    }

    /// A numeric meta value (0 when absent).
    pub fn meta_float(&self, key: &str) -> f64 {
        match self.meta.get(key) {
            Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
            _ => 0.0,
        }
    }

    /// The "where" constraint map (may be absent).
    pub fn meta_where(&self) -> Option<&serde_json::Map<String, Value>> {
        match self.meta.get("where") {
            Some(Value::Object(m)) => Some(m),
            _ => None,
        }
    }
}

/// The stable id of a relation: the scope, target and command in the meta
/// make otherwise identical ways distinct.
pub fn edge_id_for(from: &str, to: &str, relation: &str, meta: &HashMap<String, Value>) -> String {
    let mut id = format!("{from}|{relation}>{to}");
    if let Some(Value::String(scope)) = meta.get("scope")
        && !scope.is_empty()
    {
        id.push('@');
        id.push_str(scope);
    }
    // Ways that act on different things (a launcher, a menu entry, a run
    // dialog) are different ways.
    if relation == REL_MEANS
        && let Some(Value::String(target)) = meta.get("target")
        && !target.is_empty()
    {
        id.push('>');
        id.push_str(target);
    }
    if relation == REL_DONE_BY
        && let Some(Value::String(cmd)) = meta.get("cmd")
    {
        id.push(':');
        id.push_str(cmd);
    }
    id
}

/// Build an edge meta map from `(key, value)` pairs (convenience for seeds).
pub fn edge_meta(pairs: &[(&str, Value)]) -> HashMap<String, Value> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

// ---------------------------------------------------------------------------
// Graph
// ---------------------------------------------------------------------------

struct GraphInner {
    concepts: HashMap<String, Arc<Concept>>,
    order: Vec<String>,
    edges: Vec<Arc<Edge>>,
    edge_set: HashMap<String, Arc<Edge>>,
    out: HashMap<String, Vec<Arc<Edge>>>,
    in_edges: HashMap<String, Vec<Arc<Edge>>>,
    de: String,
}

struct ConceptSlice {
    ver: u64,
    list: Vec<Arc<Concept>>,
}

/// The in-memory concept graph (nodes, relations, adjacency).
///
/// Shared as `Arc<Graph>`; every method takes `&self` and locks the private
/// state for the duration of one operation only.
pub struct Graph {
    inner: RwLock<GraphInner>,
    ver: AtomicU64,
    concept_cache: Mutex<Option<ConceptSlice>>,
}

impl Default for Graph {
    fn default() -> Self {
        Graph::new()
    }
}

impl Graph {
    /// Create an empty concept graph.
    pub fn new() -> Graph {
        Graph {
            inner: RwLock::new(GraphInner {
                concepts: HashMap::new(),
                order: Vec::new(),
                edges: Vec::new(),
                edge_set: HashMap::new(),
                out: HashMap::new(),
                in_edges: HashMap::new(),
                de: String::new(),
            }),
            ver: AtomicU64::new(0),
            concept_cache: Mutex::new(None),
        }
    }

    fn rd(&self) -> RwLockReadGuard<'_, GraphInner> {
        self.inner.read().unwrap_or_else(|e| e.into_inner())
    }

    fn wr(&self) -> RwLockWriteGuard<'_, GraphInner> {
        self.inner.write().unwrap_or_else(|e| e.into_inner())
    }

    fn clear_concept_cache(&self) {
        if let Ok(mut c) = self.concept_cache.lock() {
            *c = None;
        }
    }

    /// Insert or replace a concept and apply defaults (kind `abstract`,
    /// prior 0.5, false-positive 0.3 when left unset).
    ///
    /// Accepts the concept by value, by reference or as an `Arc` (`impl
    /// Borrow<Concept>`), so both `g.add_concept(concept)` and
    /// `g.add_concept(&concept)` work.
    pub fn add_concept<C: Borrow<Concept>>(&self, c: C) -> Arc<Concept> {
        let mut c = c.borrow().clone();
        if c.kind.is_empty() {
            c.kind = KIND_ABSTRACT.to_string();
        }
        if c.prior <= 0.0 {
            c.prior = 0.5;
        }
        if c.false_positive <= 0.0 {
            c.false_positive = 0.3;
        }
        let c = Arc::new(c);
        {
            let mut inner = self.wr();
            if !inner.concepts.contains_key(&c.id) {
                inner.order.push(c.id.clone());
            }
            inner.concepts.insert(c.id.clone(), c.clone());
        }
        self.ver.fetch_add(1, AtomicOrdering::SeqCst);
        self.clear_concept_cache();
        c
    }

    /// Clone-and-replace a concept, applying `f` to the copy.
    ///
    /// This is the safe way to change a concept of the shared graph (it is
    /// the Rust counterpart of mutating the `*Concept` Go returns from
    /// `Get`). Returns the new shared value, or `None` when the id is
    /// unknown.
    pub fn update_concept(&self, id: &str, f: impl FnOnce(&mut Concept)) -> Option<Arc<Concept>> {
        let updated = {
            let mut inner = self.wr();
            let cur = inner.concepts.get(id)?.clone();
            let mut next = (*cur).clone();
            f(&mut next);
            let next = Arc::new(next);
            inner.concepts.insert(id.to_string(), next.clone());
            next
        };
        self.ver.fetch_add(1, AtomicOrdering::SeqCst);
        self.clear_concept_cache();
        Some(updated)
    }

    /// Add a probabilistic relation; a duplicate key returns the existing
    /// edge unchanged.
    pub fn add_edge(
        &self,
        from: &str,
        to: &str,
        relation: &str,
        p: f64,
        meta: HashMap<String, Value>,
    ) -> Arc<Edge> {
        let id = edge_id_for(from, to, relation, &meta);
        let mut e = Edge {
            id: id.clone(),
            from: from.to_string(),
            to: to.to_string(),
            relation: relation.to_string(),
            p: clamp01(p),
            optional: false,
            meta,
        };
        if relation == REL_HAS_PART || relation == REL_LOCATED || relation == REL_HAS_SHAPE {
            // Parts, locations and shapes usually enrich a concept rather
            // than gate it; seeds opt into hard ones with meta {"hard": true}.
            if !e.meta.contains_key("hard") && relation != REL_REQUIRES {
                e.optional = true;
            }
        }
        if let Some(Value::Bool(v)) = e.meta.get("optional") {
            e.optional = *v;
        }
        let mut inner = self.wr();
        if let Some(x) = inner.edge_set.get(&id) {
            return x.clone();
        }
        let e = Arc::new(e);
        inner.edges.push(e.clone());
        inner.edge_set.insert(e.id.clone(), e.clone());
        inner.out.entry(e.from.clone()).or_default().push(e.clone());
        inner.in_edges.entry(e.to.clone()).or_default().push(e.clone());
        e
    }

    /// Clone-and-replace an edge, applying `f` to the copy. The edge is
    /// indexed by its immutable identity fields, so `f` should only change
    /// `p`, `optional` or `meta`.
    pub fn update_edge(&self, id: &str, f: impl FnOnce(&mut Edge)) -> Option<Arc<Edge>> {
        let mut inner = self.wr();
        let cur = inner.edge_set.get(id)?.clone();
        let mut next = (*cur).clone();
        f(&mut next);
        let next = Arc::new(next);
        inner.edge_set.insert(id.to_string(), next.clone());
        if let Some(slot) = inner.edges.iter_mut().find(|e| e.id == id) {
            *slot = next.clone();
        }
        if let Some(list) = inner.out.get_mut(&next.from)
            && let Some(slot) = list.iter_mut().find(|e| e.id == id)
        {
            *slot = next.clone();
        }
        if let Some(list) = inner.in_edges.get_mut(&next.to)
            && let Some(slot) = list.iter_mut().find(|e| e.id == id)
        {
            *slot = next.clone();
        }
        Some(next)
    }

    /// Drop the edges from→to of a relation (a seed correcting a structure an
    /// earlier group gave its concepts).
    pub fn remove_edge(&self, from: &str, to: &str, relation: &str) {
        let mut inner = self.wr();
        let keep = |e: &Edge| !(e.from == from && e.to == to && e.relation == relation);
        let mut dropped_ids = Vec::new();
        inner.edges.retain(|e| {
            if keep(e) {
                true
            } else {
                dropped_ids.push(e.id.clone());
                false
            }
        });
        for id in dropped_ids {
            inner.edge_set.remove(&id);
        }
        if let Some(list) = inner.out.get_mut(from) {
            list.retain(|e| keep(e));
        }
        if let Some(list) = inner.in_edges.get_mut(to) {
            list.retain(|e| keep(e));
        }
    }

    /// Drop a single edge by its id (a revert restoring the exact structure a
    /// concept had at an earlier revision). Returns whether an edge was
    /// removed.
    pub fn remove_edge_by_id(&self, id: &str) -> bool {
        let mut inner = self.wr();
        let Some(pos) = inner.edges.iter().position(|e| e.id == id) else {
            return false;
        };
        let removed = inner.edges.remove(pos);
        inner.edge_set.remove(id);
        if let Some(list) = inner.out.get_mut(&removed.from) {
            list.retain(|e| e.id != id);
        }
        if let Some(list) = inner.in_edges.get_mut(&removed.to) {
            list.retain(|e| e.id != id);
        }
        true
    }

    /// Look up a concept by id.
    pub fn get(&self, id: &str) -> Option<Arc<Concept>> {
        self.rd().concepts.get(id).cloned()
    }

    /// Alias of [`Graph::get`].
    pub fn concept(&self, id: &str) -> Option<Arc<Concept>> {
        self.get(id)
    }

    /// All concepts in insertion order.
    pub fn concepts(&self) -> Vec<Arc<Concept>> {
        let ver = self.ver.load(AtomicOrdering::SeqCst);
        if let Ok(cache) = self.concept_cache.lock()
            && let Some(cs) = cache.as_ref()
            && cs.ver == ver
        {
            return cs.list.clone();
        }
        let out: Vec<Arc<Concept>> = {
            let inner = self.rd();
            inner.order.iter().filter_map(|id| inner.concepts.get(id).cloned()).collect()
        };
        if self.ver.load(AtomicOrdering::SeqCst) == ver
            && let Ok(mut cache) = self.concept_cache.lock()
        {
            *cache = Some(ConceptSlice { ver, list: out.clone() });
        }
        out
    }

    /// The number of concepts.
    pub fn concept_count(&self) -> usize {
        self.rd().order.len()
    }

    /// All edges in insertion order.
    pub fn edges(&self) -> Vec<Arc<Edge>> {
        self.rd().edges.clone()
    }

    /// Look up an edge by id.
    pub fn edge_by_id(&self, id: &str) -> Option<Arc<Edge>> {
        let inner = self.rd();
        if let Some(e) = inner.edge_set.get(id) {
            return Some(e.clone());
        }
        inner.edges.iter().find(|e| e.id == id).cloned()
    }

    /// Outgoing edges of a concept, optionally filtered by relation ("" =
    /// every relation) and by the current desktop environment.
    pub fn out(&self, id: &str, relation: &str) -> Vec<Arc<Edge>> {
        let inner = self.rd();
        match inner.out.get(id) {
            Some(all) => filter_edges(all, relation, &inner.de),
            None => Vec::new(),
        }
    }

    /// Incoming edges of a concept, optionally filtered by relation ("" =
    /// every relation) and by the current desktop environment.
    pub fn in_(&self, id: &str, relation: &str) -> Vec<Arc<Edge>> {
        let inner = self.rd();
        match inner.in_edges.get(id) {
            Some(all) => filter_edges(all, relation, &inner.de),
            None => Vec::new(),
        }
    }

    /// All outgoing edges of a concept without relation or environment
    /// filtering (the Go `g.out[id]`).
    pub fn out_raw(&self, id: &str) -> Vec<Arc<Edge>> {
        self.rd().out.get(id).cloned().unwrap_or_default()
    }

    /// All incoming edges of a concept without relation or environment
    /// filtering (the Go `g.in[id]`).
    pub fn in_raw(&self, id: &str) -> Vec<Arc<Edge>> {
        self.rd().in_edges.get(id).cloned().unwrap_or_default()
    }

    /// Name the desktop environment the screen belongs to. An edge tagged
    /// with meta "de" (a name, or a list of names) holds only in those
    /// environments; an untagged one holds everywhere.
    pub fn set_de(&self, de: &str) {
        if de.is_empty() {
            return;
        }
        let mut inner = self.wr();
        if inner.de != de {
            inner.de = de.to_string();
        }
    }

    /// The desktop environment last seen, "" when none is known.
    pub fn de(&self) -> String {
        self.rd().de.clone()
    }

    /// Whether an edge holds in the current environment.
    pub fn applies(&self, e: &Edge) -> bool {
        let inner = self.rd();
        applies_in(&inner.de, e)
    }

    /// Transitive is-a ancestors of a concept, nearest first.
    pub fn ancestors(&self, id: &str) -> Vec<String> {
        let inner = self.rd();
        ancestors_in(&inner, id)
    }

    /// The concept followed by its is-a ancestors.
    pub fn lineage(&self, id: &str) -> Vec<String> {
        let inner = self.rd();
        let mut out = vec![id.to_string()];
        out.extend(ancestors_in(&inner, id));
        out
    }

    /// Whether `id` is (transitively) a kind of `ancestor`.
    pub fn is_a(&self, id: &str, ancestor: &str) -> bool {
        if id == ancestor {
            return true;
        }
        let inner = self.rd();
        ancestors_in(&inner, id).iter().any(|a| a == ancestor)
    }

    /// Concepts that are kinds of `id` (direct and one level deeper, nearest
    /// first), capped so a generic hub ("information", "program") is never
    /// expanded into hundreds of names.
    pub fn subkinds(&self, id: &str) -> Vec<String> {
        const CAP: usize = 12;
        let inner = self.rd();
        let de = &inner.de;
        let mut seen = HashMap::new();
        seen.insert(id.to_string(), true);
        let mut out = Vec::new();
        let mut frontier = vec![id.to_string()];
        for _depth in 0..2 {
            if frontier.is_empty() || out.len() >= CAP {
                break;
            }
            let mut next = Vec::new();
            for cur in &frontier {
                let Some(list) = inner.in_edges.get(cur) else { continue };
                for e in filter_edges(list, REL_IS_A, de) {
                    if seen.contains_key(&e.from) {
                        continue;
                    }
                    seen.insert(e.from.clone(), true);
                    out.push(e.from.clone());
                    next.push(e.from.clone());
                    if out.len() >= CAP {
                        break;
                    }
                }
            }
            frontier = next;
        }
        out
    }

    /// The identification links of a concept and its is-a ancestors
    /// (requires, has-part, located, has-shape), de-duplicated and ordered by
    /// probability: the most probable requirements come first.
    pub fn requirements(&self, id: &str) -> Vec<Arc<Edge>> {
        let inner = self.rd();
        let lineage = {
            let mut v = vec![id.to_string()];
            v.extend(ancestors_in(&inner, id));
            v
        };
        struct Entry {
            edge: Arc<Edge>,
            rank: usize,
        }
        let mut order: Vec<String> = Vec::new();
        let mut by_key: HashMap<String, Entry> = HashMap::new();
        for (rank, cid) in lineage.iter().enumerate() {
            let Some(list) = inner.out.get(cid) else { continue };
            for e in list {
                if !is_identification_relation(&e.relation) {
                    continue;
                }
                let key = format!(
                    "{}|{}|{}|{}|{}={}",
                    e.to,
                    e.relation,
                    e.meta_string("of"),
                    fmt_where(e.meta_where()),
                    e.meta_string("attr"),
                    e.meta_string("value")
                );
                match by_key.get_mut(&key) {
                    None => {
                        order.push(key.clone());
                        by_key.insert(key, Entry { edge: e.clone(), rank });
                    }
                    Some(prev) => {
                        if rank < prev.rank {
                            prev.edge = e.clone();
                            prev.rank = rank;
                        }
                    }
                }
            }
        }
        let mut out: Vec<Arc<Edge>> = order.iter().filter_map(|k| by_key.get(k).map(|e| e.edge.clone())).collect();
        out.sort_by(|a, b| b.p.partial_cmp(&a.p).unwrap_or(Ordering::Equal));
        out
    }

    /// The concepts whose probers can propose instances for `id`: the
    /// concept itself and its is-a ancestors (nearest first). A general
    /// concept without probers in its lineage (e.g. "button") borrows the
    /// probers of its direct subclasses (e.g. "panel button").
    pub fn anchor_concepts(&self, id: &str) -> Vec<String> {
        let inner = self.rd();
        let mut out = Vec::new();
        let mut lineage = vec![id.to_string()];
        lineage.extend(ancestors_in(&inner, id));
        for cid in &lineage {
            if let Some(c) = inner.concepts.get(cid)
                && !c.probers.is_empty()
            {
                out.push(cid.clone());
            }
        }
        if !out.is_empty() {
            return out;
        }
        if let Some(list) = inner.in_edges.get(id) {
            for e in list {
                if e.relation == REL_IS_A
                    && let Some(c) = inner.concepts.get(&e.from)
                    && !c.probers.is_empty()
                {
                    out.push(e.from.clone());
                }
            }
        }
        out
    }

    /// The probability that `from` is a kind of `to` along the strongest is-a
    /// path (1 when identical, 0 when unrelated).
    pub fn is_a_probability(&self, from: &str, to: &str, p: &dyn Fn(&Edge) -> f64) -> f64 {
        let inner = self.rd();
        is_a_probability_in(&inner, from, to, p, 0)
    }

    /// Whether a concept (or its kind) has the given concept as a major part
    /// (an "area": a window, a menu, a text area…) with probability >= 0.5.
    pub fn has_part_to(&self, id: &str, part: &str) -> bool {
        let inner = self.rd();
        match inner.concepts.get(part) {
            Some(c) if matches!(c.attributes.get("area"), Some(Value::Bool(true))) => {}
            _ => return false,
        }
        let mut lineage = vec![id.to_string()];
        lineage.extend(ancestors_in(&inner, id));
        for cid in &lineage {
            let Some(list) = inner.out.get(cid) else { continue };
            for e in filter_edges(list, REL_HAS_PART, &inner.de) {
                if e.to == part && e.p >= 0.5 {
                    return true;
                }
            }
        }
        false
    }

    /// The concept ids that declare the given prober.
    pub fn prober_concepts(&self, prober_id: &str) -> Vec<String> {
        let mut out = Vec::new();
        for c in self.concepts() {
            if c.probers.iter().any(|p| p == prober_id) {
                out.push(c.id.clone());
            }
        }
        out
    }

    /// Whether some concept already has the alias (Go's `aliasTaken`).
    pub fn alias_taken(&self, alias: &str) -> bool {
        let inner = self.rd();
        inner.concepts.values().any(|c| c.aliases.iter().any(|a| a == alias))
    }

    /// A bounded, high-signal subgraph within `depth` hops of `id` (at most
    /// 48 nodes and 120 edges, prioritized by hop distance and edge
    /// probability) so hub concepts never explode the UI graph renderer.
    pub fn neighborhood(&self, id: &str, depth: i32) -> (Vec<Arc<Concept>>, Vec<Arc<Edge>>) {
        const MAX_NODES: usize = 48;
        const MAX_EDGES: usize = 120;
        let inner = self.rd();
        let mut seen: HashMap<String, bool> = HashMap::new();
        seen.insert(id.to_string(), true);
        let mut selected: Vec<String> = vec![id.to_string()];
        let mut frontier: Vec<String> = vec![id.to_string()];
        let mut d = 0;
        while d < depth && selected.len() < MAX_NODES {
            let mut best: HashMap<String, f64> = HashMap::new();
            for cur in &frontier {
                if let Some(list) = inner.out.get(cur) {
                    for e in list {
                        if !seen.contains_key(&e.to) && e.p > *best.get(&e.to).unwrap_or(&0.0) {
                            best.insert(e.to.clone(), e.p);
                        }
                    }
                }
                if let Some(list) = inner.in_edges.get(cur) {
                    for e in list {
                        if !seen.contains_key(&e.from) && e.p > *best.get(&e.from).unwrap_or(&0.0) {
                            best.insert(e.from.clone(), e.p);
                        }
                    }
                }
            }
            let mut cands: Vec<(String, f64)> = best.into_iter().collect();
            cands.sort_by(|a, b| {
                if a.1 != b.1 {
                    b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal)
                } else {
                    a.0.cmp(&b.0)
                }
            });
            let mut next = Vec::new();
            for (cid, _) in cands {
                if selected.len() >= MAX_NODES {
                    break;
                }
                seen.insert(cid.clone(), true);
                selected.push(cid.clone());
                next.push(cid);
            }
            frontier = next;
            d += 1;
        }
        let nodes: Vec<Arc<Concept>> =
            selected.iter().filter_map(|cid| inner.concepts.get(cid).cloned()).collect();
        let mut edges: Vec<Arc<Edge>> = inner
            .edges
            .iter()
            .filter(|e| seen.contains_key(&e.from) && seen.contains_key(&e.to))
            .cloned()
            .collect();
        if edges.len() > MAX_EDGES {
            edges.sort_by(|a, b| b.p.partial_cmp(&a.p).unwrap_or(Ordering::Equal));
            edges.truncate(MAX_EDGES);
        }
        (nodes, edges)
    }
}

fn filter_edges(all: &[Arc<Edge>], relation: &str, de: &str) -> Vec<Arc<Edge>> {
    let mut out = Vec::with_capacity(all.len());
    for e in all {
        if !relation.is_empty() && e.relation != relation {
            continue;
        }
        if !applies_in(de, e) {
            continue;
        }
        out.push(e.clone());
    }
    out
}

fn applies_in(de: &str, e: &Edge) -> bool {
    if de.is_empty() {
        return true;
    }
    let want = e.meta_strings("de");
    if want.is_empty() {
        return true;
    }
    want.iter().any(|d| d == de)
}

fn ancestors_in(inner: &GraphInner, id: &str) -> Vec<String> {
    fn walk(inner: &GraphInner, cur: &str, seen: &mut HashMap<String, bool>, out: &mut Vec<String>) {
        let Some(list) = inner.out.get(cur) else { return };
        for e in list {
            if e.relation != REL_IS_A || seen.contains_key(&e.to) {
                continue;
            }
            seen.insert(e.to.clone(), true);
            out.push(e.to.clone());
            walk(inner, &e.to, seen, out);
        }
    }
    let mut seen: HashMap<String, bool> = HashMap::new();
    seen.insert(id.to_string(), true);
    let mut out = Vec::new();
    walk(inner, id, &mut seen, &mut out);
    out
}

fn is_a_probability_in(
    inner: &GraphInner,
    from: &str,
    to: &str,
    p: &dyn Fn(&Edge) -> f64,
    depth: usize,
) -> f64 {
    if from == to {
        return 1.0;
    }
    // The is-a relation of a seeded graph is acyclic; the depth bound is only
    // a guard against a hand-built cyclic graph.
    if depth > 64 {
        return 0.0;
    }
    let mut best = 0.0;
    if let Some(list) = inner.out.get(from) {
        for e in list {
            if e.relation != REL_IS_A {
                continue;
            }
            let v = p(e) * is_a_probability_in(inner, &e.to, to, p, depth + 1);
            if v > best {
                best = v;
            }
        }
    }
    best
}

/// Format a `where` map the way Go's `fmt.Sprint` does (`map[k:v ...]` with
/// sorted keys). Only used to build the deduplication key of requirements.
fn fmt_where(m: Option<&serde_json::Map<String, Value>>) -> String {
    let Some(m) = m else {
        return "map[]".to_string();
    };
    let mut keys: Vec<&String> = m.keys().collect();
    keys.sort();
    let mut out = String::from("map[");
    for (i, k) in keys.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(k);
        out.push(':');
        if let Some(v) = m.get(*k) {
            out.push_str(&fmt_value(v));
        }
    }
    out.push(']');
    out
}

fn fmt_value(v: &Value) -> String {
    match v {
        Value::Null => "<nil>".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(fmt_value).collect();
            format!("[{}]", parts.join(" "))
        }
        Value::Object(m) => fmt_where(Some(m)),
    }
}

/// Clamp a probability to [0, 1] (NaN → 0).
pub fn clamp01(v: f64) -> f64 {
    if v.is_nan() || v < 0.0 {
        0.0
    } else if v > 1.0 {
        1.0
    } else {
        v
    }
}

/// Clamp `v` to `[lo, hi]`.
pub fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

/// Log-odds of a probability (clamped away from 0 and 1).
pub fn logit(p: f64) -> f64 {
    let p = clamp(p, 1e-6, 1.0 - 1e-6);
    (p / (1.0 - p)).ln()
}

/// Logistic function: probability of a log-odds value.
pub fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

/// Lower-case and trim a text for matching.
pub fn normalize_text(s: &str) -> String {
    s.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Port of `TestRectGeometry`.
    #[test]
    fn rect_geometry() {
        let a = Rect::new(0, 0, 10, 10);
        let b = Rect::new(5, 5, 15, 15);
        let iou = a.iou(&b);
        assert!(iou > 0.14 && iou < 0.15, "IoU = {iou}, want ~0.143");
        assert!(a.contains_rect(&Rect::new(1, 1, 9, 9)));
        assert!(!a.contains_rect(&b), "ContainsRect wrong");
        assert_eq!(a.center().0, 5);
    }

    #[test]
    fn add_concept_applies_defaults() {
        let g = Graph::new();
        let c = g.add_concept(Concept { id: "a".into(), ..Default::default() });
        assert_eq!(c.kind, KIND_ABSTRACT);
        assert_eq!(c.prior, 0.5);
        assert_eq!(c.false_positive, 0.3);

        let c2 = g.add_concept(Concept {
            id: "b".into(),
            kind: KIND_ROOT.into(),
            prior: 0.9,
            false_positive: 0.5,
            ..Default::default()
        });
        assert_eq!(c2.kind, KIND_ROOT);
        assert_eq!(c2.prior, 0.9);
        assert_eq!(g.concept_count(), 2);
        assert_eq!(g.get("b").map(|c| c.id.clone()), Some("b".to_string()));
        assert!(g.get("missing").is_none());
        let ids: Vec<String> = g.concepts().iter().map(|c| c.id.clone()).collect();
        assert_eq!(ids, vec!["a", "b"]);
        // Replacing an existing concept keeps its position.
        g.add_concept(Concept { id: "a".into(), name: "A".into(), ..Default::default() });
        let ids: Vec<String> = g.concepts().iter().map(|c| c.id.clone()).collect();
        assert_eq!(ids, vec!["a", "b"]);
    }

    #[test]
    fn add_edge_is_deduplicated_and_optional_by_relation() {
        let g = Graph::new();
        let e = g.add_edge("a", "b", REL_HAS_PART, 0.9, HashMap::new());
        assert_eq!(e.id, "a|has-part>b");
        assert!(e.optional, "has-part edges are optional unless hard");
        assert_eq!(g.add_edge("a", "b", REL_HAS_PART, 0.1, HashMap::new()).p, 0.9);

        let hard = g.add_edge("a", "c", REL_HAS_PART, 0.9, edge_meta(&[("hard", true.into())]));
        assert!(!hard.optional);

        let req = g.add_edge("a", "d", REL_REQUIRES, 0.9, HashMap::new());
        assert!(!req.optional);

        let forced = g.add_edge("a", "e", REL_REQUIRES, 0.9, edge_meta(&[("optional", true.into())]));
        assert!(forced.optional);

        let means = g.add_edge("act.me", "act.click", REL_MEANS, 1.0, edge_meta(&[("scope", "desktop".into())]));
        assert_eq!(means.id, "act.me|means>act.click@desktop");
        let way = g.add_edge("act.me", "act.click", REL_MEANS, 1.0, edge_meta(&[("target", "target-1".into())]));
        assert_eq!(way.id, "act.me|means>act.click>target-1");
        let cmd = g.add_edge("act.me", "act.click", REL_DONE_BY, 1.0, edge_meta(&[("cmd", "xdotool click 1".into())]));
        assert_eq!(cmd.id, "act.me|done-by>act.click:xdotool click 1");
        // Same relation, different id → both kept.
        assert_eq!(g.out("a", "").len(), 4);
        assert_eq!(g.out("act.me", "").len(), 3);
        assert_eq!(g.edges().len(), 7);
        assert!(g.edge_by_id("a|has-part>b").is_some());
    }

    #[test]
    fn remove_edge_by_relation_and_id() {
        let g = Graph::new();
        g.add_edge("a", "b", REL_REQUIRES, 0.9, HashMap::new());
        g.add_edge("a", "b", REL_IS_A, 0.9, HashMap::new());
        g.add_edge("c", "b", REL_REQUIRES, 0.9, HashMap::new());
        g.remove_edge("a", "b", REL_REQUIRES);
        assert_eq!(g.edges().len(), 2);
        assert_eq!(g.out("a", "").len(), 1);
        assert_eq!(g.in_("b", "").len(), 2);
        assert!(g.edge_by_id("a|requires>b").is_none());
        assert!(g.remove_edge_by_id("a|is-a>b"));
        assert!(!g.remove_edge_by_id("a|is-a>b"));
        assert_eq!(g.edges().len(), 1);
        assert_eq!(g.out("a", "").len(), 0);
    }

    #[test]
    fn lineage_is_a_and_subkinds() {
        let g = Graph::new();
        for id in ["child", "parent", "grand"] {
            g.add_concept(Concept { id: id.into(), ..Default::default() });
        }
        g.add_edge("child", "parent", REL_IS_A, 0.95, HashMap::new());
        g.add_edge("parent", "grand", REL_IS_A, 0.9, HashMap::new());
        assert_eq!(g.ancestors("child"), vec!["parent".to_string(), "grand".to_string()]);
        assert_eq!(g.lineage("child"), vec!["child".to_string(), "parent".to_string(), "grand".to_string()]);
        assert!(g.is_a("child", "grand"));
        assert!(g.is_a("child", "child"));
        assert!(!g.is_a("grand", "child"));
        assert_eq!(g.subkinds("grand"), vec!["parent".to_string(), "child".to_string()]);
    }

    #[test]
    fn subkinds_is_capped() {
        let g = Graph::new();
        g.add_concept(Concept { id: "hub".into(), ..Default::default() });
        for i in 0..20 {
            let id = format!("k{i}");
            g.add_concept(Concept { id: id.clone(), ..Default::default() });
            g.add_edge(&id, "hub", REL_IS_A, 0.95, HashMap::new());
        }
        assert_eq!(g.subkinds("hub").len(), 12);
    }

    #[test]
    fn requirements_are_deduplicated_and_ordered() {
        let g = Graph::new();
        g.add_concept(Concept { id: "btn".into(), ..Default::default() });
        g.add_concept(Concept { id: "panel".into(), ..Default::default() });
        g.add_edge("btn", "panel", REL_REQUIRES, 0.4, HashMap::new());
        g.add_edge("btn", "panel", REL_HAS_PART, 0.8, HashMap::new());
        g.add_edge("btn", "label", REL_HAS_PART, 0.9, HashMap::new());
        g.add_edge("btn", "other", REL_CAUSES, 0.99, HashMap::new());
        let reqs = g.requirements("btn");
        let ps: Vec<f64> = reqs.iter().map(|e| e.p).collect();
        assert_eq!(ps, vec![0.9, 0.8, 0.4]);
        // A requirement declared both on the concept and on a kind is kept once.
        g.add_concept(Concept { id: "pbtn".into(), ..Default::default() });
        g.add_edge("pbtn", "btn", REL_IS_A, 1.0, HashMap::new());
        g.add_edge("pbtn", "label", REL_HAS_PART, 0.7, HashMap::new());
        let reqs = g.requirements("pbtn");
        assert_eq!(reqs.iter().filter(|e| e.to == "label").count(), 1);
        assert_eq!(reqs.iter().find(|e| e.to == "label").map(|e| e.p), Some(0.7));
    }

    #[test]
    fn anchor_concepts_walk_lineage_then_subclasses() {
        let g = Graph::new();
        g.add_concept(Concept { id: "parent".into(), probers: vec!["p.one".into()], ..Default::default() });
        g.add_concept(Concept { id: "child".into(), ..Default::default() });
        g.add_concept(Concept { id: "leaf".into(), probers: vec!["p.two".into()], ..Default::default() });
        g.add_edge("child", "parent", REL_IS_A, 0.95, HashMap::new());
        g.add_edge("leaf", "child", REL_IS_A, 0.9, HashMap::new());
        // A lineage with probers stops the search (subclasses are not borrowed).
        assert_eq!(g.anchor_concepts("child"), vec!["parent".to_string()]);
        assert_eq!(g.anchor_concepts("leaf"), vec!["leaf".to_string(), "parent".to_string()]);
        // A concept without any prober in its lineage borrows its subclasses'.
        g.add_concept(Concept { id: "plain".into(), ..Default::default() });
        assert_eq!(g.anchor_concepts("plain"), Vec::<String>::new());
        assert_eq!(g.anchor_concepts("parent"), vec!["parent".to_string()]);
        assert_eq!(g.prober_concepts("p.one"), vec!["parent".to_string()]);
    }

    #[test]
    fn has_part_to_requires_area_part() {
        let g = Graph::new();
        g.add_concept(Concept {
            id: "win".into(),
            attributes: edge_meta(&[("area", true.into())]),
            ..Default::default()
        });
        g.add_concept(Concept { id: "prog".into(), ..Default::default() });
        g.add_concept(Concept { id: "icon".into(), ..Default::default() });
        g.add_edge("prog", "win", REL_HAS_PART, 0.8, HashMap::new());
        g.add_edge("prog", "icon", REL_HAS_PART, 0.9, HashMap::new());
        assert!(g.has_part_to("prog", "win"));
        assert!(!g.has_part_to("prog", "icon"), "only area parts transfer ways");
        assert!(!g.has_part_to("prog", "missing"));
    }

    #[test]
    fn is_a_probability_follows_the_strongest_path() {
        let g = Graph::new();
        g.add_edge("a", "b", REL_IS_A, 0.8, HashMap::new());
        g.add_edge("b", "c", REL_IS_A, 0.5, HashMap::new());
        g.add_edge("a", "d", REL_IS_A, 0.4, HashMap::new());
        g.add_edge("d", "c", REL_IS_A, 0.9, HashMap::new());
        let p = |e: &Edge| e.p;
        // a→b→c = 0.8*0.5 = 0.4 beats a→d→c = 0.4*0.9 = 0.36.
        assert!((g.is_a_probability("a", "c", &p) - 0.4).abs() < 1e-12);
        assert_eq!(g.is_a_probability("a", "a", &p), 1.0);
        assert_eq!(g.is_a_probability("c", "a", &p), 0.0);
    }

    #[test]
    fn desktop_environment_filters_edges() {
        let g = Graph::new();
        g.add_edge("panel", "rel.top", REL_LOCATED, 0.9, edge_meta(&[("de", "xfce".into())]));
        g.add_edge("panel", "rel.bottom", REL_LOCATED, 0.9, edge_meta(&[("de", "kde".into())]));
        g.add_edge("panel", "win", REL_HAS_PART, 0.9, HashMap::new());
        assert_eq!(g.out("panel", REL_LOCATED).len(), 2);
        g.set_de("kde");
        assert_eq!(g.de(), "kde");
        let located = g.out("panel", REL_LOCATED);
        assert_eq!(located.len(), 1);
        assert_eq!(located[0].to, "rel.bottom");
        assert_eq!(g.out("panel", REL_HAS_PART).len(), 1, "untagged edges hold everywhere");
        let raw = g.out_raw("panel");
        assert_eq!(raw.len(), 3);
        assert_eq!(raw.iter().filter(|e| e.relation == REL_LOCATED).count(), 2);
    }

    #[test]
    fn neighborhood_is_bounded_and_prioritized() {
        let g = Graph::new();
        g.add_concept(Concept { id: "hub".into(), ..Default::default() });
        for i in 0..60 {
            let id = format!("n{i}");
            g.add_concept(Concept { id: id.clone(), ..Default::default() });
            g.add_edge("hub", &id, REL_IS_A, 0.1 + (i as f64) / 100.0, HashMap::new());
        }
        let (nodes, edges) = g.neighborhood("hub", 1);
        assert!(nodes.len() <= 48);
        assert!(edges.len() <= 120);
        assert_eq!(nodes[0].id, "hub");
        // The highest probability neighbour comes first.
        assert_eq!(nodes[1].id, "n59");
    }

    #[test]
    fn update_concept_and_edge_replace_the_shared_value() {
        let g = Graph::new();
        let c = g.add_concept(Concept { id: "x".into(), ..Default::default() });
        assert_eq!(c.name, "");
        let updated = g.update_concept("x", |c| c.name = "X".into()).expect("exists");
        assert_eq!(updated.name, "X");
        assert_eq!(g.get("x").map(|c| c.name.clone()), Some("X".to_string()));
        assert!(g.update_concept("missing", |_| {}).is_none());

        let e = g.add_edge("x", "y", REL_REQUIRES, 0.5, HashMap::new());
        let up = g.update_edge(&e.id, |e| e.p = 0.9).expect("exists");
        assert_eq!(up.p, 0.9);
        assert_eq!(g.edge_by_id(&e.id).map(|e| e.p), Some(0.9));
        assert_eq!(g.out("x", "").first().map(|e| e.p), Some(0.9));
        assert_eq!(g.in_("y", "").first().map(|e| e.p), Some(0.9));
    }

    #[test]
    fn edge_meta_accessors() {
        let mut e = Edge::default();
        assert_eq!(e.meta_string("k"), "");
        assert!(!e.meta_bool("k"));
        assert_eq!(e.meta_float("k"), 0.0);
        assert!(e.meta_strings("k").is_empty());
        assert!(e.meta_where().is_none());

        e.meta = edge_meta(&[
            ("s", "hello".into()),
            ("one", "single".into()),
            ("list", serde_json::json!(["a", 1, "b"])),
            ("flag", true.into()),
            ("n", 2.5.into()),
            ("i", 3.into()),
            ("where", serde_json::json!({"x": "y"})),
        ]);
        assert_eq!(e.meta_string("s"), "hello");
        assert_eq!(e.meta_strings("one"), vec!["single".to_string()]);
        assert_eq!(e.meta_strings("list"), vec!["a".to_string(), "b".to_string()]);
        assert!(e.meta_bool("flag"));
        assert_eq!(e.meta_float("n"), 2.5);
        assert_eq!(e.meta_float("i"), 3.0);
        assert_eq!(e.meta_where().and_then(|m| m.get("x")), Some(&Value::String("y".into())));
        assert_eq!(e.key(), "|>");
    }

    #[test]
    fn alias_taken_scans_every_concept() {
        let g = Graph::new();
        g.add_concept(Concept { id: "a".into(), aliases: vec!["alpha".into()], ..Default::default() });
        assert!(g.alias_taken("alpha"));
        assert!(!g.alias_taken("beta"));
        // Both call styles compile.
        let _ = g.add_concept(Concept { id: "b".into(), ..Default::default() });
        let c = Concept { id: "c".into(), ..Default::default() };
        let _ = g.add_concept(&c);
    }

    #[test]
    fn concept_is_object_and_kinds() {
        let mut c = Concept { kind: KIND_DESKTOP.into(), ..Default::default() };
        assert!(c.is_object());
        c.passive = true;
        assert!(!c.is_object());
        c.passive = false;
        c.hidden = true;
        assert!(!c.is_object());
        for kind in [KIND_ACTION, KIND_RELATION, KIND_TIME, KIND_ENV, KIND_COLOR, KIND_PROBER, KIND_VALIDATOR, KIND_MEASURE] {
            let c = Concept { kind: kind.into(), ..Default::default() };
            assert!(!c.is_object(), "kind {kind} must not be an object");
        }
    }

    #[test]
    fn probability_helpers() {
        assert_eq!(clamp01(-1.0), 0.0);
        assert_eq!(clamp01(f64::NAN), 0.0);
        assert_eq!(clamp01(2.0), 1.0);
        assert_eq!(clamp01(0.25), 0.25);
        assert_eq!(clamp(5.0, 0.0, 1.0), 1.0);
        assert!((logit(0.5)).abs() < 1e-12);
        assert!((sigmoid(logit(0.8)) - 0.8).abs() < 1e-9);
        assert_eq!(normalize_text("  Open File "), "open file");
    }

    #[test]
    fn concept_json_roundtrip_uses_go_field_names() {
        let c = Concept {
            id: "a".into(),
            name: "A".into(),
            description: "d".into(),
            kind: KIND_DESKTOP.into(),
            prior: 0.7,
            false_positive: 0.2,
            ..Default::default()
        };
        let v = serde_json::to_value(&c).expect("serialize");
        assert_eq!(v["id"], "a");
        assert_eq!(v["falsePositive"], 0.2);
        assert!(v.get("aliases").is_none(), "omitempty");
        assert!(v.get("assumed").is_none(), "omitempty");
        let back: Concept = serde_json::from_value(v).expect("deserialize");
        assert_eq!(back.id, "a");
        assert_eq!(back.false_positive, 0.2);

        let e = Edge {
            id: "a|is-a>b".into(),
            from: "a".into(),
            to: "b".into(),
            relation: REL_IS_A.into(),
            p: 0.9,
            ..Default::default()
        };
        let v = serde_json::to_value(&e).expect("serialize");
        assert!(v.get("optional").is_none());
        assert!(v.get("meta").is_none());
        let g = GeometryProfile { w_min: 1, w_max: 2, h_min: 3, h_max: 4, aspect: 1.5 };
        let v = serde_json::to_value(g).expect("serialize");
        assert_eq!(v["wMin"], 1);
        assert_eq!(v["hMax"], 4);
    }
}
