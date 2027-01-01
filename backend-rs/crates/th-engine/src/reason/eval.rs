//! Port of `backend/internal/execution-engine/concept-space/v1/eval.go`.
//!
//! The evaluator: probers propose anchors, each candidate runs the
//! probability-ordered requirement chain of its concept, and the posterior
//! combines the evidence. Hard requirements that are not confirmed reject the
//! instance.

use crate::*;

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

// Chain item statuses.
pub const STATUS_ASSUMED: &str = "assumed";
pub const STATUS_SATISFIED: &str = "satisfied";
pub const STATUS_FAILED: &str = "failed";
pub const STATUS_SKIPPED: &str = "skipped";
pub const STATUS_PENDING: &str = "pending";

/// ChainItem is the evaluation of one requirement edge for one instance.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ChainItem {
    pub order: i32,
    pub edge_id: String,
    pub relation: String,
    /// Concept id (`json:"concept"`).
    #[serde(rename = "concept")]
    pub concept_id: String,
    pub concept_name: String,
    /// Effective probability (learned).
    pub p: f64,
    /// Seeded probability (`json:"pBase"`).
    #[serde(rename = "pBase")]
    pub p_base: f64,
    pub optional: bool,
    pub status: String,
    pub conf: f64,
    pub contribution: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Arc<Evidence>>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
}

impl Default for ChainItem {
    fn default() -> Self {
        ChainItem {
            order: 0,
            edge_id: String::new(),
            relation: String::new(),
            concept_id: String::new(),
            concept_name: String::new(),
            p: 0.0,
            p_base: 0.0,
            optional: false,
            status: String::new(),
            conf: 0.0,
            contribution: 0.0,
            evidence: Vec::new(),
            note: String::new(),
        }
    }
}

/// Instance is one candidate occurrence of a concept on screen.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Instance {
    pub id: String,
    #[serde(rename = "concept")]
    pub concept_id: String,
    pub concept_name: String,
    pub rect: Rect,
    pub anchor: Option<Arc<Evidence>>,
    pub prior: f64,
    pub log_odds: f64,
    pub posterior: f64,
    pub identified: bool,
    pub rejected: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reject_reason: String,
    pub chain: Vec<Arc<ChainItem>>,
    pub evaluated_at: DateTime<Utc>,
    /// When the concept started existing on screen.
    pub first_seen: DateTime<Utc>,
    /// Last time it was confirmed.
    pub last_seen: DateTime<Utc>,
    pub confirmations: i32,
    /// The distinct probers whose evidence confirmed the instance (the one
    /// that proposed it and every kind that backed a requirement). Two
    /// independent sources are a confirmation; one alone is a guess.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub corroborated: bool,
}

impl Default for Instance {
    fn default() -> Self {
        Instance {
            id: String::new(),
            concept_id: String::new(),
            concept_name: String::new(),
            rect: Rect::default(),
            anchor: None,
            prior: 0.0,
            log_odds: 0.0,
            posterior: 0.0,
            identified: false,
            rejected: false,
            reject_reason: String::new(),
            chain: Vec::new(),
            evaluated_at: zero_time(),
            first_seen: zero_time(),
            last_seen: zero_time(),
            confirmations: 0,
            sources: Vec::new(),
            corroborated: false,
        }
    }
}

/// Evaluator runs the requirement chain of concepts against one observation.
pub struct Evaluator<'a> {
    s: &'a Space,
    obs: &'a Arc<Observation>,
    seq: AtomicI32,
}

impl Space {
    /// Creates an evaluator for an observation.
    pub fn new_evaluator<'a>(&'a self, obs: &'a Arc<Observation>) -> Evaluator<'a> {
        Evaluator {
            s: self,
            obs,
            seq: AtomicI32::new(0),
        }
    }
}

impl<'a> Evaluator<'a> {
    /// Recognizes instances of a concept: probers propose candidates
    /// (anchors), each candidate runs the probability-ordered requirement
    /// chain, and the posterior combines the evidence. Hard requirements that
    /// are not confirmed reject the instance.
    pub fn evaluate(&self, ctx: &Ctx, concept_id: &str, max_anchors: i32) -> Vec<Arc<Instance>> {
        self.evaluate_impl(ctx, concept_id, max_anchors, false)
    }

    /// Recognizes instances of a concept from the evidence offered for the
    /// concept itself only, never from the evidence of an ancestor. It is used
    /// for programs: the generic "program" evidence the window manager offers
    /// for every application window says only that the window belongs to some
    /// program, so as an ancestor anchor it would let any program's window
    /// pass as any program (a browser window as Thunar). A program is proposed
    /// by its own evidence: its window's class/title, its label or its taught
    /// pattern.
    pub fn evaluate_direct(
        &self,
        ctx: &Ctx,
        concept_id: &str,
        max_anchors: i32,
    ) -> Vec<Arc<Instance>> {
        self.evaluate_impl(ctx, concept_id, max_anchors, true)
    }

    fn evaluate_impl(
        &self,
        ctx: &Ctx,
        concept_id: &str,
        max_anchors: i32,
        direct_only: bool,
    ) -> Vec<Arc<Instance>> {
        let g = self.s.graph();
        let c = match g.get(concept_id) {
            Some(c) => c,
            None => return Vec::new(),
        };
        let max_anchors = if max_anchors <= 0 {
            self.s.config().max_anchors
        } else {
            max_anchors
        };
        let mut anchors: Vec<Arc<Evidence>> = Vec::new();
        // Evidence offered for the concept itself (a label naming it, a header
        // button prober saying "this is the maximize button") is what it is;
        // only without any does what its ancestors' probers propose count (the
        // maximize button would otherwise be any window button at the right).
        if let Err(err) = self.s.ensure_evidence(ctx, self.obs, concept_id, 0) {
            if ctx.is_done() {
                let _ = err;
                return Vec::new();
            }
        }
        anchors.extend(self.obs.evidence(concept_id));
        if anchors.is_empty() && !direct_only {
            for aid in g.anchor_concepts(concept_id) {
                if aid == concept_id {
                    // Already looked at: its evidence is what was empty above.
                    continue;
                }
                if let Err(err) = self.s.ensure_evidence(ctx, self.obs, &aid, 0) {
                    if ctx.is_done() {
                        let _ = err;
                        return Vec::new();
                    }
                }
                anchors.extend(self.obs.evidence(&aid));
            }
        }
        // An icon is never smaller than a glyph: what the probers propose for
        // "icon" at the size of a letter (each glyph of a menu bar is a
        // compact cluster) would otherwise crowd the real icons out of the
        // candidates and be dragged in their place.
        if g.is_a(concept_id, "desktop.icon")
            || g.has_part_to(concept_id, "desktop.icon") && concept_id == "desktop.icon"
        {
            anchors.retain(|a| a.rect.w() >= 24 && a.rect.h() >= 24);
        }
        let mut anchors = top_evidence(&anchors, max_anchors.max(0) as usize, 0.2);
        anchors = dedupe_anchors(anchors);

        let reqs = g.requirements(concept_id);
        let prior = self.s.prior(&c);
        let mut out: Vec<Arc<Instance>> = Vec::with_capacity(anchors.len());
        for a in anchors {
            let id = {
                let n = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
                format!("i{}", n)
            };
            let mut inst = Instance {
                id,
                concept_id: concept_id.to_string(),
                concept_name: c.name.clone(),
                rect: a.rect,
                anchor: Some(a),
                prior,
                evaluated_at: Utc::now(),
                ..Default::default()
            };
            self.run_chain(ctx, &mut inst, &reqs);
            out.push(Arc::new(inst));
        }
        out.sort_by(|a, b| {
            if a.identified != b.identified {
                return b.identified.cmp(&a.identified);
            }
            b.posterior.total_cmp(&a.posterior)
        });
        out
    }

    /// Walks the requirement chain in probability order. The prober that
    /// proposed the candidate is the first piece of evidence (linked through
    /// the is-a path when the candidate comes from a more general concept).
    fn run_chain(&self, ctx: &Ctx, inst: &mut Instance, reqs: &[Arc<Edge>]) {
        let s = self.s;
        let g = s.graph();
        let mut l = logit(inst.prior);
        let mut opt_penalty = 0.0f64; // total negative contribution of absent optional parts (capped)
        let mut rejected = false;
        let mut chain: Vec<Arc<ChainItem>> = Vec::new();
        if let Some(anchor) = &inst.anchor {
            let p = g.is_a_probability(&inst.concept_id, &anchor.concept_id, &|e| s.edge_prob(e));
            let mut item = ChainItem {
                order: 0,
                edge_id: format!("anchor:{}", anchor.id),
                relation: "candidate".into(),
                concept_id: anchor.concept_id.clone(),
                p: round_to(p, 3),
                p_base: p,
                status: STATUS_SATISFIED.into(),
                conf: anchor.conf,
                evidence: vec![anchor.clone()],
                note: format!("proposed by {}", anchor.prober_id),
                ..Default::default()
            };
            if let Some(c) = g.get(&anchor.concept_id) {
                item.concept_name = c.name.clone();
            }
            item.contribution = log_lr(anchor.conf, p, s.false_positive(&anchor.concept_id));
            l += item.contribution;
            chain.push(Arc::new(item));
        }
        for (i, e) in reqs.iter().enumerate() {
            let mut item = ChainItem {
                order: i as i32 + 1,
                edge_id: e.id.clone(),
                relation: e.relation.clone(),
                concept_id: e.to.clone(),
                p: s.edge_prob(e),
                p_base: e.p,
                optional: e.optional,
                status: STATUS_PENDING.into(),
                ..Default::default()
            };
            if let Some(c) = g.get(&e.to) {
                item.concept_name = c.name.clone();
            }
            if rejected {
                item.status = STATUS_SKIPPED.into();
                item.note = "chain stopped: hard requirement failed".into();
                chain.push(Arc::new(item));
                continue;
            }
            let (conf, evids, note) = self.check(ctx, inst, e);
            item.conf = conf;
            item.note = note.clone();
            item.evidence.extend(evids.iter().cloned());
            if note == STATUS_ASSUMED || note == "structural" {
                item.status = STATUS_ASSUMED.into();
            } else if conf >= s.config().hard_threshold {
                item.status = STATUS_SATISFIED.into();
            } else {
                item.status = STATUS_FAILED.into();
                if !e.optional {
                    rejected = true;
                    inst.rejected = true;
                    inst.reject_reason =
                        format!("hard requirement not confirmed: {}", item.concept_name);
                }
            }
            if item.status != STATUS_ASSUMED {
                let mut c = self.contribution(e, conf, &evids);
                if e.optional && item.status == STATUS_FAILED && c < 0.0 {
                    // Each absent optional part costs a little, but many of
                    // them together must not sink an otherwise confirmed
                    // whole: a ring of optional anatomy (a dialog's message,
                    // title and buttons) is rarely all visible, and the thing
                    // is still what it is.
                    if opt_penalty + c < -MAX_OPTIONAL_PENALTY {
                        c = -MAX_OPTIONAL_PENALTY - opt_penalty;
                    }
                    opt_penalty += c;
                }
                item.contribution = c;
            }
            l += item.contribution;
            chain.push(Arc::new(item));
        }
        inst.chain = chain;
        inst.log_odds = l;
        self.settle(inst);
    }

    /// Finalises an instance after its requirement chain: it counts the
    /// independent sources (probers) that confirmed it and grades the belief
    /// by corroboration — a candidate held up by the prober that proposed it
    /// alone is a guess, one confirmed by other kinds of evidence is a
    /// confirmation — and by contradiction: a concept the space says excludes
    /// this one, confidently evidenced on the same spot, counts against it.
    fn settle(&self, inst: &mut Instance) {
        let s = self.s;
        let g = s.graph();
        let mut sources: Vec<String> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut add_source =
            |id: &str, sources: &mut Vec<String>, seen: &mut std::collections::HashSet<String>| {
                if !id.is_empty() && seen.insert(id.to_string()) {
                    sources.push(id.to_string());
                }
            };
        if let Some(anchor) = &inst.anchor {
            add_source(&anchor.prober_id, &mut sources, &mut seen);
        }
        for item in &inst.chain {
            if item.status != STATUS_SATISFIED && item.status != STATUS_ASSUMED {
                continue;
            }
            for e in &item.evidence {
                add_source(&e.prober_id, &mut sources, &mut seen);
            }
        }
        sources.sort();
        inst.sources = sources.clone();

        let mut adjust = 0.0f64;
        if sources.len() >= 2 {
            inst.corroborated = true;
            adjust += 0.25; // independent evidence agrees
        } else if sources.len() == 1 {
            if let Some(anchor) = &inst.anchor {
                // Only the proposing prober confirmed the candidate: without
                // another kind of evidence the belief may not stand on that
                // alone unless the proposal was very sure and the concept is
                // rarely a false positive.
                if anchor.conf < 0.8 {
                    adjust -= 0.5;
                }
                if let Some(c) = g.get(&anchor.concept_id) {
                    if c.false_positive >= 0.5 {
                        adjust -= 0.3;
                    }
                }
            }
        }
        // Contradiction: what the graph says excludes this concept is
        // confidently evidenced in the same place.
        let mut contra = false;
        'outer: for cid in g.lineage(&inst.concept_id) {
            for e in g.out(&cid, REL_EXCLUDES) {
                if e.p <= 0.5 || e.to.is_empty() || e.to == "not-exist" || e.to == cid {
                    continue;
                }
                for evv in self.obs.evidence(&e.to) {
                    if evv.conf < 0.75 || evv.rect.is_empty() {
                        continue;
                    }
                    if evv.rect.iou(&inst.rect) >= 0.3
                        || evv.rect.containment_of(&inst.rect) >= 0.5
                        || inst.rect.containment_of(&evv.rect) >= 0.5
                    {
                        contra = true;
                        break 'outer;
                    }
                }
            }
        }
        if contra {
            adjust -= 1.2;
        }
        inst.log_odds += adjust;
        inst.posterior = sigmoid(inst.log_odds);
        inst.identified = !inst.rejected && inst.posterior >= s.config().identify_threshold;
    }

    /// The weighted log-likelihood ratio of a requirement result. A constraint
    /// on evidence details (e.g. the label text) makes the evidence far more
    /// specific, so its false-positive rate shrinks accordingly.
    fn contribution(&self, e: &Edge, conf: f64, evids: &[Arc<Evidence>]) -> f64 {
        let s = self.s;
        let p = s.edge_prob(e);
        let mut f = s.false_positive(&e.to);
        if e.meta_where().is_some_and(|m| !m.is_empty()) {
            f *= 0.1;
        }
        let mut c = s.reliability(e, evids) * log_lr(conf, p, clamp(f, 0.005, 0.99));
        if e.optional && conf < s.config().hard_threshold && c < -0.25 {
            // An optional part or relation that is absent (or not made out)
            // is common — a button without a label, a window without a menu
            // bar, a digit whose neighbour was not read: it costs little, not
            // half the belief.
            c = -0.25;
        }
        c
    }

    /// Evaluates one requirement edge for an instance and returns the
    /// confidence that the required concept holds, plus the supporting
    /// evidence.
    fn check(&self, ctx: &Ctx, inst: &Instance, e: &Edge) -> (f64, Vec<Arc<Evidence>>, String) {
        let s = self.s;
        let g = s.graph();
        let target = match g.get(&e.to) {
            Some(t) => t,
            None => return (0.5, Vec::new(), "unknown concept".into()),
        };
        if target.assumed > 0.0 {
            return (target.assumed, Vec::new(), STATUS_ASSUMED.into());
        }
        // A link to a concept that cannot be observed (no prober can propose
        // it, e.g. "object requires exist" or a window's content area) is
        // structural: having no evidence for it neither confirms nor refutes
        // the instance.
        if g.anchor_concepts(&target.id).is_empty() && e.relation != REL_LOCATED {
            return (0.5, Vec::new(), "structural".into());
        }
        let mut conf = 0.0f64;
        let mut evids: Vec<Arc<Evidence>> = Vec::new();
        let mut note = String::new();
        if e.relation == REL_LOCATED && target.kind == KIND_RELATION {
            let of = e.meta_string("of");
            match self.reference_rect(&of, inst) {
                Some(reference) => {
                    conf = spatial_conf(&e.to, inst.rect, reference);
                    note = format!("{} of {}", target.name, of);
                    return (conf, Vec::new(), note);
                }
                None => {
                    // A reference that cannot be observed (a workspace, the
                    // whole display) neither confirms nor refutes the instance.
                    if !of.is_empty()
                        && g.anchor_concepts(&of).is_empty()
                        && self.obs.evidence(&of).is_empty()
                    {
                        return (0.5, Vec::new(), "structural".into());
                    }
                    return (0.02, Vec::new(), format!("no reference instance of {}", of));
                }
            }
        }
        // A requirement on a geometric form is confirmed by the shape the
        // candidate's prober attributed to it (a header or a button extent is
        // a rectangle by construction).
        if target.kind == KIND_GEO {
            if let Some(anchor) = &inst.anchor {
                if anchor.detail_string("shape") == target.name {
                    let c = anchor.detail_float("shapeConf");
                    if c > conf {
                        conf = c;
                        evids.push(anchor.clone());
                        note = "shape of candidate".into();
                    }
                }
            }
        }
        let attr = e.meta_string("attr");
        if !attr.is_empty() {
            if let Some(anchor) = &inst.anchor {
                if anchor.detail_string(&attr) == e.meta_string("value") {
                    conf = anchor.detail_float(&format!("{}Conf", attr));
                    if conf <= 0.0 {
                        conf = anchor.conf * 0.8;
                    }
                    evids.push(anchor.clone());
                    note = "attribute of candidate".into();
                }
            }
        }
        if let Err(err) = s.ensure_evidence(ctx, self.obs, &e.to, 0) {
            if ctx.is_done() {
                let _ = err;
                return (conf, evids, note);
            }
        }
        let mut best = 0.0f64;
        let mut best_ev: Option<Arc<Evidence>> = None;
        // Evidence of the required concept — or of a kind of it when the
        // concept has few kinds: a requirement on a menu is satisfied by the
        // applications menu (a menu), while "information" (thousands of
        // kinds) is not expanded into everything that is information.
        let mut cands = self.obs.evidence(&e.to);
        let subs = g.subkinds(&e.to);
        if !subs.is_empty() && subs.len() <= 12 {
            for sub in &subs {
                cands.extend(self.obs.evidence(sub));
            }
        }
        let where_map: Option<std::collections::HashMap<String, Value>> = e
            .meta_where()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
        for cand in cands {
            let matches = match &where_map {
                Some(m) => cand.matches(m),
                None => true,
            };
            if !matches || !spatially_related(e, inst, &cand) {
                continue;
            }
            if cand.conf > best {
                best = cand.conf;
                best_ev = Some(cand);
            }
        }
        if let Some(best_ev) = best_ev {
            note = best_ev.prober_id.clone();
            evids.push(best_ev);
            if best > conf {
                conf = best;
            }
        }
        if conf == 0.0 {
            conf = 0.02;
            note = "no evidence".into();
        }
        (conf, evids, note)
    }

    /// Finds the rect of a reference concept (e.g. the panel or window that
    /// contains the instance, or the body a header sits on).
    fn reference_rect(&self, concept_id: &str, inst: &Instance) -> Option<Rect> {
        if concept_id.is_empty() {
            return None;
        }
        let mut best = Rect::default();
        let mut best_score = 0.0f64;
        let obs_area = (self.obs.w as f64) * (self.obs.h as f64);
        for cand in self.obs.evidence(concept_id) {
            let mut score =
                cand.rect.intersection(&inst.rect).area() as f64 / inst.rect.area().max(1) as f64;
            if score >= 1.0 {
                // Fully inside several (a strip within the panel): the largest
                // is the reference — a clock is not at the left end of a strip
                // cut around it, but of the whole panel.
                score = 1.0 + cand.rect.area() as f64 / obs_area.max(1.0);
            }
            if score == 0.0 {
                // Touching: a header on top of its window body, a strip next
                // to it.
                let touching = ((cand.rect.y1 - inst.rect.y0).abs() <= 4
                    || (inst.rect.y1 - cand.rect.y0).abs() <= 4)
                    && cand.rect.x1.min(inst.rect.x1) - cand.rect.x0.max(inst.rect.x0)
                        >= inst.rect.w() * 60 / 100;
                if touching {
                    score = 0.5;
                }
            }
            if score > best_score {
                best_score = score;
                best = cand.rect;
            }
        }
        if best_score <= 0.0 {
            return None;
        }
        Some(best)
    }
}

/// maxOptionalPenalty bounds how much all absent optional parts together may
/// cost an instance's belief.
pub const MAX_OPTIONAL_PENALTY: f64 = 0.6;

/// dedupeAnchors keeps one anchor per region (the most confident), so a
/// candidate proposed by several probers (structure and a learned prototype)
/// is evaluated once.
pub fn dedupe_anchors(anchors: Vec<Arc<Evidence>>) -> Vec<Arc<Evidence>> {
    let mut out: Vec<Arc<Evidence>> = Vec::new();
    for a in anchors {
        let dup = out.iter().any(|b| a.rect.iou(&b.rect) >= 0.8);
        if !dup {
            out.push(a);
        }
    }
    out
}

/// logLR is the log-likelihood ratio of evidence with confidence c for a
/// requirement that holds with probability p and has false-positive rate f.
pub fn log_lr(c: f64, p: f64, f: f64) -> f64 {
    let num = c * p + (1.0 - c) * (1.0 - p);
    let den = c * f + (1.0 - c) * (1.0 - f);
    (num.max(1e-9) / den.max(1e-9)).ln()
}

/// spatiallyRelated reports whether evidence of a required concept lies where
/// the relation expects it relative to the instance.
pub fn spatially_related(e: &Edge, inst: &Instance, cand: &Evidence) -> bool {
    match e.relation.as_str() {
        REL_HAS_PART => {
            let (cx, cy) = cand.rect.center();
            if inst.rect.pad(3).contains_point(cx, cy)
                || inst.rect.containment_of(&cand.rect) >= 0.6
            {
                return true;
            }
            // A part attached to the top edge (a window's header above its
            // body).
            let over = inst.rect.x1.min(cand.rect.x1) - inst.rect.x0.max(cand.rect.x0);
            cand.rect.y1 >= inst.rect.y0 - 2
                && cand.rect.y1 <= inst.rect.y0 + 4
                && over >= inst.rect.w() * 60 / 100
        }
        REL_HAS_SHAPE => {
            inst.rect.iou(&cand.rect) >= 0.4 || cand.rect.containment_of(&inst.rect) >= 0.8
        }
        _ => {
            // requires: overlapping, or one contains the other
            inst.rect.overlaps(&cand.rect)
                && (inst.rect.containment_of(&cand.rect) >= 0.6
                    || cand.rect.containment_of(&inst.rect) >= 0.6)
        }
    }
}

/// spatialConf grades a spatial relation between a rect and its reference.
pub fn spatial_conf(relation: &str, a: Rect, reference: Rect) -> f64 {
    if reference.area() == 0 || a.area() == 0 {
        return 0.02;
    }
    let (cx, cy) = a.center();
    let (rcx, rcy) = reference.center();
    let diag = ((reference.w() as f64).powi(2) + (reference.h() as f64).powi(2)).sqrt();
    let scale = 150.0f64.max(diag);
    let rw = reference.w() as f64;
    let rh = reference.h() as f64;
    match relation {
        // ---- Containment, overlap & proximity ----
        "rel.inside" => clamp01(reference.containment_of(&a) * 1.05),
        "rel.contains" => clamp01(a.containment_of(&reference) * 1.05),
        "rel.outside" => clamp01(1.0 - reference.containment_of(&a)),
        "rel.overlaps" => {
            if a.overlaps(&reference) {
                clamp01(0.5 + 0.5 * a.iou(&reference))
            } else {
                0.02
            }
        }
        "rel.adjacent" | "rel.touching" => clamp01(1.0 - rect_distance(a, reference) / 24.0),
        "rel.near" => clamp01(1.0 - rect_distance(a, reference) / 150.0),
        "rel.far" => clamp01(rect_distance(a, reference) / 300.0f64.max(diag)),

        // ---- Internal regions of ref ----
        "rel.top" | "rel.top-edge" => {
            let t = (cy - reference.y0) as f64 / rh;
            clamp01(1.0 - t / 0.35)
        }
        "rel.bottom" | "rel.bottom-edge" => {
            let t = (cy - reference.y0) as f64 / rh;
            clamp01(1.0 - (1.0 - t) / 0.35)
        }
        "rel.left" | "rel.left-edge" => {
            let u = (cx - reference.x0) as f64 / rw;
            clamp01(1.0 - u / 0.35)
        }
        "rel.right" | "rel.right-edge" => {
            let u = (cx - reference.x0) as f64 / rw;
            clamp01(1.0 - (1.0 - u) / 0.35)
        }
        "rel.center" | "rel.middle" => {
            let dx = (cx - rcx).abs() as f64 / (reference.w() / 2).max(1) as f64;
            let dy = (cy - rcy).abs() as f64 / (reference.h() / 2).max(1) as f64;
            clamp01(1.0 - (dx + dy) / 2.0)
        }
        "rel.top-left" => {
            spatial_conf("rel.top", a, reference).min(spatial_conf("rel.left", a, reference))
        }
        "rel.top-right" => {
            spatial_conf("rel.top", a, reference).min(spatial_conf("rel.right", a, reference))
        }
        "rel.bottom-left" => {
            spatial_conf("rel.bottom", a, reference).min(spatial_conf("rel.left", a, reference))
        }
        "rel.bottom-right" => {
            spatial_conf("rel.bottom", a, reference).min(spatial_conf("rel.right", a, reference))
        }
        "rel.left-end" => clamp01(1.0 - (cx - reference.x0) as f64 / (0.15 * rw)),
        "rel.right-end" => clamp01(1.0 - (reference.x1 - cx) as f64 / (0.15 * rw)),

        // ---- External relative directions (all 8 compass axes) ----
        "rel.above" | "rel.above-of" => {
            if cy >= reference.y0 || a.x1 <= reference.x0 || a.x0 >= reference.x1 {
                return 0.02;
            }
            let gap = (reference.y0 - a.y1).max(0);
            clamp01(1.0 - gap as f64 / 200.0)
        }
        "rel.below" | "rel.below-of" | "rel.under" => {
            if cy <= reference.y1 || a.x1 <= reference.x0 || a.x0 >= reference.x1 {
                return 0.02;
            }
            let gap = (a.y0 - reference.y1).max(0);
            clamp01(1.0 - gap as f64 / 200.0)
        }
        "rel.left-of" => {
            if cx >= reference.x0 || a.y1 <= reference.y0 || a.y0 >= reference.y1 {
                return 0.02;
            }
            let gap = (reference.x0 - a.x1).max(0);
            clamp01(1.0 - gap as f64 / scale)
        }
        "rel.right-of" => {
            if cx <= reference.x1 || a.y1 <= reference.y0 || a.y0 >= reference.y1 {
                return 0.02;
            }
            let gap = (a.x0 - reference.x1).max(0);
            clamp01(1.0 - gap as f64 / scale)
        }
        "rel.top-left-of" => {
            if cx >= rcx || cy >= rcy {
                return 0.02;
            }
            clamp01(1.0 - rect_distance(a, reference) / scale)
        }
        "rel.top-right-of" => {
            if cx <= rcx || cy >= rcy {
                return 0.02;
            }
            clamp01(1.0 - rect_distance(a, reference) / scale)
        }
        "rel.bottom-left-of" => {
            if cx >= rcx || cy <= rcy {
                return 0.02;
            }
            clamp01(1.0 - rect_distance(a, reference) / scale)
        }
        "rel.bottom-right-of" => {
            if cx <= rcx || cy <= rcy {
                return 0.02;
            }
            clamp01(1.0 - rect_distance(a, reference) / scale)
        }
        "rel.next-to" | "rel.beside" => {
            let horiz = a.y1 > reference.y0 && a.y0 < reference.y1;
            let vert = a.x1 > reference.x0 && a.x0 < reference.x1;
            if !horiz && !vert {
                return 0.02;
            }
            clamp01(1.0 - rect_distance(a, reference) / 200.0)
        }
        "rel.aligned-x" | "rel.same-column" => {
            clamp01(1.0 - (cx - rcx).abs() as f64 / 40.max(a.w().max(reference.w())) as f64)
        }
        "rel.aligned-y" | "rel.same-row" => {
            clamp01(1.0 - (cy - rcy).abs() as f64 / 24.max(a.h().max(reference.h())) as f64)
        }

        // ---- Relative size & scale dimensions ----
        "rel.larger-than" => {
            if a.area() <= reference.area() {
                return 0.05;
            }
            clamp01(
                0.5 + 0.5
                    * ((a.area() - reference.area()) as f64 / reference.area() as f64).min(1.0),
            )
        }
        "rel.smaller-than" => {
            if a.area() >= reference.area() {
                return 0.05;
            }
            clamp01(0.5 + 0.5 * (reference.area() - a.area()) as f64 / reference.area() as f64)
        }
        "rel.wider-than" => {
            if a.w() <= reference.w() {
                return 0.05;
            }
            clamp01(0.5 + 0.5 * ((a.w() - reference.w()) as f64 / reference.w() as f64).min(1.0))
        }
        "rel.narrower-than" => {
            if a.w() >= reference.w() {
                return 0.05;
            }
            clamp01(0.5 + 0.5 * (reference.w() - a.w()) as f64 / reference.w() as f64)
        }
        "rel.taller-than" => {
            if a.h() <= reference.h() {
                return 0.05;
            }
            clamp01(0.5 + 0.5 * ((a.h() - reference.h()) as f64 / reference.h() as f64).min(1.0))
        }
        "rel.shorter-than" => {
            if a.h() >= reference.h() {
                return 0.05;
            }
            clamp01(0.5 + 0.5 * (reference.h() - a.h()) as f64 / reference.h() as f64)
        }
        "rel.same-size" => {
            let hi = a.area().max(reference.area()) as f64;
            let lo = a.area().min(reference.area()) as f64;
            clamp01(lo / 1.0f64.max(hi))
        }
        _ => 0.5,
    }
}

/// rectDistance is the gap between two rectangles (0 when overlapping).
pub fn rect_distance(a: Rect, b: Rect) -> f64 {
    let dx = if a.x1 < b.x0 {
        b.x0 - a.x1
    } else if b.x1 < a.x0 {
        a.x0 - b.x1
    } else {
        0
    };
    let dy = if a.y1 < b.y0 {
        b.y0 - a.y1
    } else if b.y1 < a.y0 {
        a.y0 - b.y1
    } else {
        0
    };
    ((dx as f64).powi(2) + (dy as f64).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spatial_conf_relations() {
        let ref_r = Rect::new(100, 100, 300, 200);
        let inside = Rect::new(150, 120, 200, 150);
        assert!((spatial_conf("rel.inside", inside, ref_r) - 1.0).abs() < 1e-9);
        assert!(spatial_conf("rel.outside", inside, ref_r) < 0.05);
        assert!(spatial_conf("rel.near", Rect::new(302, 100, 330, 160), ref_r) > 0.7);
        assert!(spatial_conf("rel.above", Rect::new(120, 40, 200, 80), ref_r) > 0.8);
        assert_eq!(
            spatial_conf("rel.above", Rect::new(120, 150, 200, 180), ref_r),
            0.02
        );
        assert_eq!(spatial_conf("rel.nope", inside, ref_r), 0.5);
        assert_eq!(spatial_conf("rel.inside", Rect::default(), ref_r), 0.02);
        assert!(spatial_conf("rel.larger-than", ref_r, inside) > 0.5);
        assert_eq!(spatial_conf("rel.larger-than", inside, ref_r), 0.05);
    }

    #[test]
    fn log_lr_and_rect_distance() {
        // Strong evidence for a likely requirement: ln(0.86/0.14) = 1.8153
        // (the Go logLR value: num = c*p+(1-c)*(1-p), den = c*f+(1-c)*(1-f)).
        assert!((log_lr(0.95, 0.9, 0.1) - 1.81529).abs() < 1e-4);
        assert_eq!(log_lr(0.5, 0.5, 0.5), 0.0);
        assert_eq!(
            rect_distance(Rect::new(0, 0, 10, 10), Rect::new(5, 5, 15, 15)),
            0.0
        );
        assert!(
            (rect_distance(Rect::new(0, 0, 10, 10), Rect::new(13, 14, 20, 20)) - 5.0).abs() < 1e-9
        );
    }

    #[test]
    fn dedupe_anchors_keeps_one_per_region() {
        let a = Arc::new(Evidence {
            rect: Rect::new(10, 10, 100, 50),
            conf: 0.9,
            ..Default::default()
        });
        let b = Arc::new(Evidence {
            rect: Rect::new(12, 11, 101, 51),
            conf: 0.8,
            ..Default::default()
        });
        let c = Arc::new(Evidence {
            rect: Rect::new(300, 300, 400, 400),
            conf: 0.7,
            ..Default::default()
        });
        let out = dedupe_anchors(vec![a, b, c]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].conf, 0.9);
    }

    #[test]
    fn spatially_related_respects_the_relation() {
        let inst = Instance {
            rect: Rect::new(100, 100, 400, 300),
            ..Default::default()
        };
        let inside = Evidence {
            rect: Rect::new(120, 120, 180, 150),
            ..Default::default()
        };
        let outside = Evidence {
            rect: Rect::new(600, 600, 700, 700),
            ..Default::default()
        };
        let has_part = Edge {
            relation: REL_HAS_PART.into(),
            ..Default::default()
        };
        assert!(spatially_related(&has_part, &inst, &inside));
        assert!(!spatially_related(&has_part, &inst, &outside));
        let req = Edge {
            relation: REL_REQUIRES.into(),
            ..Default::default()
        };
        assert!(spatially_related(&req, &inst, &inside));
        assert!(!spatially_related(&req, &inst, &outside));
    }
}

/// Go: interrupt_test.go's TestSettleCorroborationAndContradiction.
#[cfg(test)]
mod settle_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    /// settle: evidence from two independent probers corroborates an instance
    /// and lifts it; a candidate held up only by the prober that proposed it,
    /// weakly, is discounted; a concept the graph says excludes it,
    /// confidently evidenced on the same spot, counts against it.
    #[test]
    fn settle_corroboration_and_contradiction() {
        let s = new_test_space();
        let img = new_synth_screen(1920, 1080).img;
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let ev = s.new_evaluator(&obs);
        let rect = Rect::new(400, 200, 1200, 800);

        let mk = || -> Instance {
            Instance {
                concept_id: "desktop.window".into(),
                concept_name: "window".into(),
                rect,
                anchor: Some(Arc::new(Evidence {
                    concept_id: "desktop.window".into(),
                    prober_id: "pixel.regions".into(),
                    conf: 0.55,
                    rect,
                    ..Default::default()
                })),
                chain: vec![Arc::new(ChainItem {
                    order: 0,
                    relation: "candidate".into(),
                    status: STATUS_SATISFIED.into(),
                    concept_id: "desktop.window".into(),
                    evidence: vec![Arc::new(Evidence {
                        concept_id: "desktop.window".into(),
                        prober_id: "pixel.regions".into(),
                        conf: 0.55,
                        rect,
                        ..Default::default()
                    })],
                    ..Default::default()
                })],
                ..Default::default()
            }
        };

        // One weak source: discounted below the raw odds.
        let mut one = mk();
        one.log_odds = 1.5;
        ev.settle(&mut one);
        assert!(
            !one.corroborated && one.sources.len() == 1,
            "one source: corroborated={} sources={:?}",
            one.corroborated,
            one.sources
        );
        assert!(
            one.log_odds < 1.5,
            "a lone weak prober must be discounted: logOdds = {}",
            one.log_odds
        );

        // Two independent probers: corroborated, the belief rises.
        let mut two = mk();
        two.log_odds = 1.5;
        two.chain.push(Arc::new(ChainItem {
            order: 1,
            relation: REL_HAS_PART.into(),
            status: STATUS_SATISFIED.into(),
            concept_id: "desktop.window-header".into(),
            evidence: vec![Arc::new(Evidence {
                concept_id: "desktop.window-header".into(),
                prober_id: "pixel.header".into(),
                conf: 0.8,
                rect: Rect::new(400, 200, 1200, 228),
                ..Default::default()
            })],
            ..Default::default()
        }));
        ev.settle(&mut two);
        assert!(
            two.corroborated && two.sources.len() == 2,
            "two sources: corroborated={} sources={:?}",
            two.corroborated,
            two.sources
        );
        assert!(
            two.log_odds > 1.5,
            "independent confirmation must lift the belief: logOdds = {}",
            two.log_odds
        );

        // Contradiction: a concept that excludes this one is confidently on
        // the same spot (state.open / state.closed are an exclusive pair).
        obs.add(Evidence {
            concept_id: "state.closed".into(),
            prober_id: "test".into(),
            conf: 0.9,
            rect,
            ..Default::default()
        });
        let mut contra = Instance {
            concept_id: "state.open".into(),
            concept_name: "open".into(),
            rect,
            anchor: Some(Arc::new(Evidence {
                concept_id: "state.open".into(),
                prober_id: "test".into(),
                conf: 0.9,
                rect,
                ..Default::default()
            })),
            log_odds: 1.5,
            ..Default::default()
        };
        ev.settle(&mut contra);
        assert!(
            contra.log_odds < 1.0,
            "a contradicting concept on the same spot must count against it: logOdds = {}",
            contra.log_odds
        );
    }
}

// ---- The real screenshots of the Go package (Go: real_test.go, zz_gate_test.go) --

/// The pixel probers and the evaluator against real screenshots of the Go
/// package's `testdata` (skipped when it is not on this machine, as Go skips
/// when the file is missing).
#[cfg(test)]
mod real_screen_tests {
    use super::*;
    use crate::test_support::{go_testdata_file, new_test_space};
    use std::collections::{BTreeMap, HashMap};
    use std::sync::Arc;
    use std::time::Duration;

    fn load_real_samples() -> Option<SampleSet> {
        // The crate's own `testdata` only mirrors a few fixtures: find the
        // copy that actually has the sample set (`crates/th-engine/testdata`
        // → the Go package's testdata in the checkout → `$TH_GO_TESTDATA`).
        let labels = go_testdata_file("samples/labels.json")?;
        let samples = labels.parent()?;
        Some(load_samples(&samples.to_string_lossy()).unwrap_or_else(|e| panic!("testdata/samples: {e}")))
    }

    /// Go: `TestRealXFCEProbers` — runs the pixel probers against a real
    /// screenshot of the Xfce desktop (regression sample for the scoring
    /// harness).
    #[test]
    fn real_xfce_probers() {
        let Some(set) = load_real_samples() else {
            eprintln!("skipping real_xfce_probers: the Go package's testdata/samples is not on this machine");
            return;
        };
        let s = new_test_space();
        let scores = s
            .benchmark_probers(&Ctx::background(), &set)
            .unwrap_or_else(|e| panic!("benchmark probers: {e}"));
        eprintln!("\n{}", format_score_table(&scores));
        let by_key: HashMap<String, &ProberScore> = scores
            .iter()
            .map(|sc| (format!("{}|{}", sc.prober_id, sc.concept_id), sc))
            .collect();
        // (a score missing from the table reads as 0, as Go's zero value does)
        let panel = by_key.get("pixel.panel|desktop.panel").map(|sc| sc.f1()).unwrap_or(0.0);
        assert!(panel >= 0.9, "panel score = {:?}", by_key.get("pixel.panel|desktop.panel"));
        let items = by_key
            .get("pixel.panel-items|desktop.panel-button")
            .map(|sc| sc.f1())
            .unwrap_or(0.0);
        assert!(
            items >= 0.9,
            "panel-items score = {:?}",
            by_key.get("pixel.panel-items|desktop.panel-button")
        );
    }

    /// Go: `TestRealXFCEApplicationsButton` — recognizes the applications
    /// button on the real screenshot end to end from pixels only.
    #[test]
    fn real_xfce_applications_button() {
        let Some(set) = load_real_samples() else {
            eprintln!("skipping real_xfce_applications_button: the Go package's testdata/samples is not on this machine");
            return;
        };
        let s = crate::space::open(":memory:", "1920x1080").unwrap_or_else(|e| panic!("open: {e}"));
        let img = set.samples.first().expect("a sample in testdata/samples").image.clone();
        let obs = s.new_observation(Some(Arc::new(img)), "", Point::new(960, 540), true, Duration::ZERO);
        let insts = s
            .new_evaluator(&obs)
            .evaluate(&Ctx::background(), C_APPLICATIONS_BUTTON, 8);
        // the instance with the highest posterior (the first of equals, as Go picks)
        let mut best: Option<&Instance> = None;
        for it in &insts {
            if best.map(|b| it.posterior > b.posterior).unwrap_or(true) {
                best = Some(it);
            }
        }
        if best.map(|b| !b.identified).unwrap_or(true) {
            for it in &insts {
                eprintln!("candidate {:?} p={:.2} identified={}", it.rect, it.posterior, it.identified);
                for c in &it.chain {
                    eprintln!(
                        "  {} {} p={:.2} status={} conf={:.2} note={}",
                        c.relation, c.concept_id, c.p, c.status, c.conf, c.note
                    );
                }
            }
            panic!("applications button not identified on the real screenshot");
        }
        let best = best.expect("checked above");
        assert!(
            best.rect.x0 <= 20 && best.rect.y0 <= 5 && best.rect.x1 <= 130 && best.rect.y1 <= 30,
            "identified at wrong place: {:?}",
            best.rect
        );
        let mut glyphs = 0.0;
        for c in &best.chain {
            if c.concept_id == C_LABEL && !c.evidence.is_empty() {
                glyphs = c.evidence[0].detail_float("glyphs");
            }
        }
        assert!(glyphs >= 5.0, "text-run evidence glyphs = {glyphs}");
        let probed = obs.pixels_probed();
        eprintln!(
            "recognition probed {probed} pixels ({:.3}% of the frame)",
            100.0 * probed as f64 / (obs.w * obs.h) as f64
        );
        for e in obs.evidence(C_LABEL) {
            eprintln!("text: {:?} conf={:.2} rect={:?}", e.details, e.conf, e.rect);
        }
        let _ = s.close();
    }

    /// Go: `TestZZGate` — the whole salient catalog evaluated against a real
    /// KDE screenshot (`/tmp/kde-app-shot.png`; skipped when the file is not
    /// there): logs what was identified. A look, not an assertion.
    #[test]
    fn zz_gate() {
        let Ok(decoded) = image::open("/tmp/kde-app-shot.png") else {
            eprintln!("skipping zz_gate: /tmp/kde-app-shot.png is not on this machine");
            return;
        };
        let rgba = decoded.to_rgba8();
        let (w, h) = rgba.dimensions();
        let img = Arc::new(Frame::from_rgba(w, h, rgba.into_raw()));
        let s = crate::space::open(":memory:", "1920x1080").unwrap_or_else(|e| panic!("open: {e}"));
        s.graph().set_de("kde");
        let ctx = Ctx::background();
        // the salient, unhidden concepts an anchor can propose
        let salient = |s: &Arc<Space>| -> Vec<String> {
            s.graph()
                .concepts()
                .iter()
                .filter(|c| c.salient && !c.hidden && !s.graph().anchor_concepts(&c.id).is_empty())
                .map(|c| c.id.clone())
                .collect()
        };
        for _ in 0..2 {
            let obs = s.new_observation(Some(img.clone()), "", Point::new(960, 540), true, Duration::ZERO);
            for cid in salient(&s) {
                s.new_evaluator(&obs).evaluate(&ctx, &cid, 8);
            }
            s.observe_env(&obs);
            std::thread::sleep(Duration::from_millis(10));
        }
        let obs = s.new_observation(Some(img.clone()), "", Point::new(960, 540), true, Duration::ZERO);
        let mut count: BTreeMap<String, i32> = BTreeMap::new();
        for cid in salient(&s) {
            for inst in s.new_evaluator(&obs).evaluate(&ctx, &cid, 8) {
                if inst.identified {
                    *count.entry(inst.concept_id.clone()).or_insert(0) += 1;
                    if inst.concept_id == "desktop.label" || inst.concept_id == "desktop.icon" {
                        eprintln!("GATE {} rect={:?}", inst.concept_id, inst.rect);
                    }
                }
            }
        }
        eprintln!("GATE identified={count:?}");
        let _ = s.close();
    }
}

/// Go: `verify_methods_test.go` — `TestRequirementSatisfiedBySubkindEvidence`.
#[cfg(test)]
mod verify_methods_tests {
    use super::*;
    use crate::test_support::*;

    use std::collections::HashMap;
    use std::sync::Arc;
    use std::time::Duration;

    fn concept(id: &str, name: &str, kind: &str, probers: &[&str]) -> Concept {
        Concept {
            id: id.to_string(),
            name: name.to_string(),
            kind: kind.to_string(),
            probers: probers.iter().map(|p| p.to_string()).collect(),
            ..Default::default()
        }
    }

    /// A requirement on a concept is satisfied by the evidence of a kind of
    /// it (a menu requirement by an applications menu) — generalisation in
    /// the evaluator — while a generic hub with many kinds is not expanded.
    #[test]
    fn requirement_satisfied_by_subkind_evidence() {
        let s = new_test_space();
        let g = s.graph();
        g.add_concept(concept("tk.parent", "parent", KIND_DESKTOP, &["pixel.color"]));
        g.add_concept(concept("tk.child", "child", KIND_DESKTOP, &[]));
        g.add_edge("tk.child", "tk.parent", REL_IS_A, 0.95, HashMap::new());
        g.add_concept(concept("tk.thing", "thing", KIND_DESKTOP, &[]));
        let edge = g.add_edge("tk.thing", "tk.parent", REL_HAS_PART, 0.9, HashMap::new());

        let img = new_synth_screen(1920, 1080).img;
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let rect = Rect::new(100, 100, 300, 200);
        obs.add(Evidence {
            concept_id: "tk.child".to_string(),
            prober_id: "test".to_string(),
            conf: 0.9,
            rect,
            ..Default::default()
        });
        let inst = Instance {
            concept_id: "tk.thing".to_string(),
            rect,
            ..Default::default()
        };
        let (conf, evids, _) = s
            .new_evaluator(&obs)
            .check(&Ctx::background(), &inst, &edge);
        assert!(
            conf >= 0.8 && !evids.is_empty(),
            "requirement not satisfied by subkind evidence: conf={conf:.2} evids={}",
            evids.len()
        );

        // A hub with many kinds is not generalised: an "information"
        // requirement is not met by a random piece of information anywhere
        // on the screen.
        g.add_concept(concept("tk.hub", "hub", KIND_ABSTRACT, &["pixel.color"]));
        let kids = [
            "tk.k1", "tk.k2", "tk.k3", "tk.k4", "tk.k5", "tk.k6", "tk.k7", "tk.k8", "tk.k9",
            "tk.k10", "tk.k11", "tk.k12", "tk.k13",
        ];
        for n in kids {
            g.add_concept(concept(n, n, KIND_ABSTRACT, &[]));
        }
        for k in kids {
            g.add_edge(k, "tk.hub", REL_IS_A, 0.95, HashMap::new());
        }
        let subs = g.subkinds("tk.hub");
        assert!(subs.len() <= 12, "Subkinds cap not applied: {}", subs.len());
        g.add_concept(concept("tk.thing2", "thing2", KIND_DESKTOP, &[]));
        let hub_edge = g.add_edge("tk.thing2", "tk.hub", REL_HAS_PART, 0.9, HashMap::new());
        let img2 = new_synth_screen(1920, 1080).with_panel().img;
        let obs2 = s.new_observation(
            Some(Arc::new(img2)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        obs2.add(Evidence {
            concept_id: "tk.k13".to_string(),
            prober_id: "test".to_string(),
            conf: 0.9,
            rect: Rect::new(0, 0, 1000, 27),
            ..Default::default()
        });
        let inst2 = Instance {
            concept_id: "tk.thing2".to_string(),
            rect: Rect::new(0, 0, 1000, 27),
            ..Default::default()
        };
        let (conf2, _, _) = s
            .new_evaluator(&obs2)
            .check(&Ctx::background(), &inst2, &hub_edge);
        assert!(
            conf2 <= 0.5,
            "a many-kinded hub must not be satisfied by one of its kinds: conf={conf2:.2}"
        );
    }
}

/// Go: `r3v_fixes_test.go` — `TestStackedWindowsAreToldApartByTheirID` (the
/// instance/evaluator half of the window stacking; `top_window_over` and
/// `program_instances` live in `reason/think.rs`, whose test block is owned
/// by another porter).
#[cfg(test)]
mod r3v_stacked_window_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    /// Two windows lying exactly on top of one another (a maximized terminal
    /// in front of the browser) are two windows: the window manager's id in
    /// the evidence tells them apart, so the browser's own window is the one
    /// raised to take a key (a click at the browser's focus spot would land
    /// on the terminal and Ctrl+T would open a terminal tab, not a browser
    /// tab).
    #[test]
    fn stacked_windows_are_told_apart_by_their_id() {
        let wr = Rect::new(0, 27, 1920, 1080);
        let img = new_synth_screen(1920, 1080).with_panel().with_window(wr).img;
        let s = new_test_space();
        let wj = r#"{"windows":[
          {"id":11,"title":"Terminal - root@host: /app","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":true,"stackRank":2,"state":[]},
          {"id":12,"title":"Example Domain - Chromium","class":"Chromium-browser","instance":"chromium-browser","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":false,"stackRank":1,"state":[]}]}"#;
        let obs = s.new_observation(
            Some(Arc::new(img)),
            wj,
            Point::new(960, 540),
            false,
            Duration::ZERO,
        );
        obs.set_read_text(true);
        let ctx = Ctx::background();
        s.ensure_evidence(&ctx, &obs, "desktop.label", 0)
            .expect("ensure desktop.label");
        s.ensure_evidence(&ctx, &obs, C_WINDOW, 0).expect("ensure window");
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let mut browser: Option<Arc<Instance>> = None;
        for inst in r.program_instances(&ctx, &obs, "desktop.web-browser", 12) {
            if inst.identified && x11_window_id_of(&inst) == 12 {
                browser = Some(inst);
            }
        }
        let Some(browser) = browser else {
            panic!("the browser window was not found by its window manager id");
        };
        let (top, own, covered) = top_window_over(Some(&obs), &browser);
        assert!(
            covered && top.id == 11 && own.id == 12,
            "topWindowOver = top {} self {} covered {}, want top 11 self 12 covered true",
            top.id,
            own.id,
            covered
        );
        // The generic window instance the evaluator makes carries the id too.
        for inst in r.program_instances(&ctx, &obs, C_WINDOW, 12) {
            if inst.rect == wr
                && x11_window_id_of(&inst) == 0
                && inst.anchor.is_some()
                && inst.anchor.as_ref().map(|a| a.prober_id.as_str()) == Some("x11.windows")
            {
                panic!(
                    "a window-manager window lost its id: {:?} {:?}",
                    inst.rect,
                    inst.anchor.as_ref().map(|a| &a.details)
                );
            }
        }
    }
}
