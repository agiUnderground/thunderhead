//! Port of `backend/internal/execution-engine/concept-space/v1/prober_synth.go`.

use crate::*;

use serde_json::json;

/// Built on the fly from the concept graph for any concept the engine wants
/// to recognize: where it lives (container + region), what shape/size it has,
/// and what content pattern proves or disproves it.
#[derive(Clone, Debug, PartialEq)]
pub struct VisualHypothesis {
    pub concept_id: String,
    /// e.g. desktop.panel, desktop.window, or "" (whole screen)
    pub container_id: String,
    /// right | left | center | top | bottom | ""
    pub region: String,
    /// rectangle | square | circle | ""
    pub shape: String,
    /// time | text | icon | uniform | ""
    pub pattern: String,
    pub min_w: i32,
    pub max_w: i32,
    pub min_h: i32,
    pub max_h: i32,
    pub prior: f64,
}

impl Default for VisualHypothesis {
    fn default() -> Self {
        VisualHypothesis {
            concept_id: String::new(),
            container_id: String::new(),
            region: String::new(),
            shape: String::new(),
            pattern: String::new(),
            min_w: 12,
            max_w: 1600,
            min_h: 8,
            max_h: 1000,
            prior: 0.35,
        }
    }
}

/// Reads the concept's own relations and lineage in the graph to construct an
/// approximate geometric and visual prober on demand.
pub fn synthesize_hypothesis(g: &Graph, concept_id: &str, de: &str) -> VisualHypothesis {
    let mut h = VisualHypothesis { concept_id: concept_id.to_string(), ..Default::default() };
    let Some(c) = g.get(concept_id) else {
        return h;
    };
    if c.prior > 0.0 {
        h.prior = clamp(c.prior, 0.15, 0.85);
    }
    // Read container & region from RelLocated or incoming RelHasPart.
    for cid in g.lineage(concept_id) {
        for e in g.out(&cid, REL_LOCATED) {
            let of = e.meta_string("of");
            if !of.is_empty() && h.container_id.is_empty() {
                h.container_id = of;
            }
            let w = e.meta_string("where");
            if !w.is_empty() && h.region.is_empty() {
                h.region = w;
            }
        }
        for e in g.out(&cid, REL_HAS_SHAPE) {
            if h.shape.is_empty() {
                h.shape = short_name(&e.to);
            }
        }
        for e in g.out(&cid, REL_SHOWS) {
            if e.to == "time" && h.pattern.is_empty() {
                h.pattern = "time".to_string();
            }
        }
        if h.pattern.is_empty()
            && let Some(cc) = g.get(&cid)
        {
            let pat = cc.attr_string("pattern");
            if !pat.is_empty() {
                h.pattern = pat;
            }
        }
    }
    // Context-aware defaults for panel items / clocks / icons.
    if h.pattern == "time" {
        if h.container_id.is_empty() {
            h.container_id = C_PANEL.to_string();
        }
        if h.region.is_empty() {
            h.region = if de.to_lowercase() == "gnome" { "center" } else { "right" }.to_string();
        }
        (h.min_w, h.max_w, h.min_h, h.max_h) = (24, 240, 8, 64);
    } else if g.is_a(concept_id, C_ICON) {
        h.pattern = "icon".to_string();
        h.shape = "square".to_string();
        (h.min_w, h.max_w, h.min_h, h.max_h) = (16, 128, 16, 128);
    } else if g.is_a(concept_id, "desktop.label") || g.is_a(concept_id, "desktop.menu-entry") {
        h.pattern = "text".to_string();
        (h.min_w, h.max_w, h.min_h, h.max_h) = (16, 480, 8, 48);
    }
    h
}

/// `pixel.synth`: builds a lightweight, real-time visual prober from the
/// concept graph for any concept:
///  1. Find the expected container (e.g. panel) and subregion (e.g. right side).
///  2. Sample sparse pixels to estimate the dominant background color.
///  3. Spot anomalous foreground pixels (salience attention).
///  4. Probe outward to approximate the bounding box.
///  5. Actively prove or disprove using concept-specific visual structure
///     (e.g. for a clock: digits -> two vertical colon dots -> digits),
///     updating log-odds step by step.
pub struct SynthProber;

impl Prober for SynthProber {
    fn id(&self) -> &str {
        "pixel.synth"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Real-time concept-driven prober: derives container, shape, and prove/disprove ink patterns (e.g. HH:MM digits+colon) directly from the concept graph."
    }

    fn needs(&self) -> Vec<String> {
        Vec::new()
    }

    fn probe(&self, ctx: &Ctx, _obs: &Observation, px: &Pixels, scope: &Scope) -> anyhow::Result<Vec<Evidence>> {
        let Some(s) = scope.space.as_deref() else {
            return Ok(Vec::new());
        };
        if scope.concept_id.is_empty() {
            return Ok(Vec::new());
        }
        let g = s.graph();
        let de = g.de();
        let mut h = synthesize_hypothesis(g, &scope.concept_id, &de);
        // What the user said the thing looks like ("a little blue rectangle")
        // narrows the hypothesis: where it is, its plausible size and shape.
        let hints = s.visual_hints();
        apply_hints_to_hypothesis(&mut h, hints.as_ref());
        if h.pattern.is_empty() && h.container_id.is_empty() {
            return Ok(Vec::new());
        }

        // 1. Gather container rects.
        let mut containers: Vec<Rect> = Vec::new();
        let obs = px.obs();
        if !h.container_id.is_empty() {
            let _ = s.ensure_evidence(ctx, obs, &h.container_id, 1);
            for e in obs.evidence(&h.container_id) {
                let r = e.rect.clamp(obs.w, obs.h);
                if !r.is_empty() {
                    containers.push(r);
                }
            }
        }
        if containers.is_empty() {
            if !scope.rect.is_empty() {
                containers = vec![scope.rect.clamp(obs.w, obs.h)];
            } else if h.container_id.is_empty() {
                containers = vec![Rect::new(0, 0, obs.w, obs.h)];
            } else {
                return Ok(Vec::new());
            }
        }

        let mut out: Vec<Evidence> = Vec::new();
        for cont in containers {
            if cont.w() < h.min_w || cont.h() < h.min_h {
                continue;
            }
            // 2. Attention-guided background estimation: sample ~20 sparse
            //    pixels across the container to identify its dominant color.
            let bg = estimate_dominant_color(px, cont, 20);

            // 3. Narrow attention to the expected subregion inside the container.
            let mut sub = focus_subregion(cont, &h.region);
            if sub.w() < h.min_w || sub.h() < h.min_h {
                sub = cont;
            }

            // 4. Sparse salience spotter: look for pixels that differ from bg.
            let seeds = spot_salient_pixels(px, sub, bg, 22);
            if seeds.is_empty() {
                continue;
            }

            // Cluster nearby salient seeds and actively prove/disprove each candidate.
            let mut boxes = cluster_seeds_to_boxes(px, sub, bg, &seeds, 22, &h);
            // The candidates the description fits best are examined first (the
            // rest are still examined: a hint orders, it does not exclude).
            boxes = hint_order_boxes(obs, px, &boxes, hints.as_ref());
            for b in boxes {
                let mut lo = logit(h.prior);
                let mut trace: Vec<String> = Vec::new();

                // Geometric verification.
                if b.w() < h.min_w || b.w() > h.max_w || b.h() < h.min_h || b.h() > h.max_h {
                    continue;
                }
                lo += 0.6;
                trace.push("geometry-ok".to_string());
                if !h.container_id.is_empty() {
                    lo += 0.5;
                    trace.push(format!("in-{}", short_name(&h.container_id)));
                }

                // Active prove/disprove based on concept pattern.
                match h.pattern.as_str() {
                    "time" => {
                        let (delta, steps) = prove_time_pattern(px, b, bg, 22);
                        lo += delta;
                        trace.extend(steps);
                    }
                    "text" => {
                        let (delta, steps) = prove_text_run_pattern(px, b, bg, 22);
                        lo += delta;
                        trace.extend(steps);
                    }
                    "icon" => {
                        let aspect = b.aspect();
                        if (0.55..=1.8).contains(&aspect) {
                            lo += 0.8;
                            trace.push("compact-icon-shape".to_string());
                        } else {
                            lo -= 0.9;
                        }
                    }
                    _ => {}
                }

                let post = sigmoid(lo);
                if post < 0.58 {
                    continue;
                }
                let mut details = json!({
                    "synth": true,
                    "static": true,
                    "bg": hex_color(bg),
                    "pattern": h.pattern,
                    "shape": "rectangle",
                    "shapeConf": 0.85,
                    "steps": trace,
                });
                if let Some(hn) = hints.as_ref()
                    && !hn.is_empty()
                {
                    details["hints"] = json!(hn.summary());
                }
                out.push(ev(&scope.concept_id, self.id(), round(clamp(post, 0.58, 0.96), 2.0), b, details));
            }
        }
        Ok(out)
    }
}

/// Samples `n` stratified pixels in `r` and returns the color with the most
/// neighbors within tolerance (robust mode).
pub fn estimate_dominant_color(px: &Pixels, r: Rect, n: i32) -> Rgb {
    let n = n.max(4);
    let mut cols = ((n as f64 * r.w().max(1) as f64 / r.h().max(1) as f64).sqrt().ceil()) as i32;
    if cols < 2 {
        cols = 2;
    }
    if cols > n {
        cols = n;
    }
    let rows = 1.max(n / cols);
    let mut samples: Vec<Rgb> = Vec::with_capacity((cols * rows) as usize);
    for gy in 0..rows {
        let y = r.y0 + (gy * 2 + 1) * r.h() / (rows * 2);
        for gx in 0..cols {
            let x = r.x0 + (gx * 2 + 1) * r.w() / (cols * 2);
            samples.push(px.at(x, y));
        }
    }
    let mut best = samples[0];
    let mut best_count = -1;
    for a in &samples {
        let mut cnt = 0;
        for b in &samples {
            if similar(*a, *b, 16) {
                cnt += 1;
            }
        }
        if cnt > best_count {
            best_count = cnt;
            best = *a;
        }
    }
    best
}

/// The expected subregion of a container (`r` itself for an unknown region).
pub fn focus_subregion(r: Rect, region: &str) -> Rect {
    match region {
        "right" => Rect::new(r.x0 + r.w() * 65 / 100, r.y0, r.x1, r.y1),
        "left" => Rect::new(r.x0, r.y0, r.x0 + r.w() * 35 / 100, r.y1),
        "center" => Rect::new(r.x0 + r.w() * 32 / 100, r.y0, r.x0 + r.w() * 68 / 100, r.y1),
        "top" => Rect::new(r.x0, r.y0, r.x1, r.y0 + r.h() * 35 / 100),
        "bottom" => Rect::new(r.x0, r.y0 + r.h() * 65 / 100, r.x1, r.y1),
        _ => r,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct XyPt {
    x: i32,
    y: i32,
}

/// Probes a sparse grid inside `sub` and returns coordinates whose color
/// differs from `bg` by more than `tol`.
fn spot_salient_pixels(px: &Pixels, sub: Rect, bg: Rgb, tol: i32) -> Vec<XyPt> {
    let step_x = 4.max(sub.w() / 24);
    let step_y = 3.max(sub.h() / 6);
    let mut seeds = Vec::new();
    let mut y = sub.y0 + step_y / 2;
    while y < sub.y1 {
        let mut x = sub.x0 + step_x / 2;
        while x < sub.x1 {
            if !similar(px.at(x, y), bg, tol) {
                seeds.push(XyPt { x, y });
            }
            x += step_x;
        }
        y += step_y;
    }
    seeds
}

/// Expands each spotted salient seed outward horizontally and vertically
/// (bridging small inter-character gaps up to 12px) until clean background
/// returns, then merges overlapping candidate boxes.
fn cluster_seeds_to_boxes(
    px: &Pixels,
    sub: Rect,
    bg: Rgb,
    seeds: &[XyPt],
    tol: i32,
    h: &VisualHypothesis,
) -> Vec<Rect> {
    if seeds.is_empty() {
        return Vec::new();
    }
    let col_has_ink = |x: i32, y0: i32, y1: i32| -> bool {
        let step = 1.max((y1 - y0) / 8);
        let mut y = y0;
        while y < y1 {
            if !similar(px.at(x, y), bg, tol) {
                return true;
            }
            y += step;
        }
        false
    };
    let mut boxes: Vec<Rect> = Vec::new();
    for seed in seeds {
        // Skip seeds already inside a discovered box.
        if boxes.iter().any(|b| b.pad(4).contains_point(seed.x, seed.y)) {
            continue;
        }
        // Scan left & right from seed.x across inter-glyph gaps <= 12px.
        let (mut y0, mut y1) = (sub.y0 + 1, sub.y1 - 1);
        if y1 <= y0 {
            y0 = sub.y0;
            y1 = sub.y1;
        }
        let mut lx = seed.x;
        let mut gap = 0;
        let mut x = seed.x - 1;
        while x >= sub.x0 && gap <= 12 {
            if col_has_ink(x, y0, y1) {
                lx = x;
                gap = 0;
            } else {
                gap += 1;
            }
            x -= 1;
        }
        let mut rx = seed.x;
        gap = 0;
        let mut x = seed.x + 1;
        while x < sub.x1 && gap <= 12 {
            if col_has_ink(x, y0, y1) {
                rx = x;
                gap = 0;
            } else {
                gap += 1;
            }
            x += 1;
        }
        // Tighten top & bottom inside [lx..rx].
        let (mut ty, mut by) = (y1, y0);
        let step_x = 1.max((rx - lx) / 24);
        let mut y = y0;
        while y < y1 {
            let mut x = lx;
            while x <= rx {
                if !similar(px.at(x, y), bg, tol) {
                    if y < ty {
                        ty = y;
                    }
                    if y > by {
                        by = y;
                    }
                    break;
                }
                x += step_x;
            }
            y += 1;
        }
        if by < ty {
            continue;
        }
        let b = Rect::new(
            sub.x0.max(lx - 2),
            sub.y0.max(ty - 2),
            sub.x1.min(rx + 3),
            sub.y1.min(by + 3),
        );
        if b.w() >= h.min_w && b.h() >= h.min_h {
            boxes.push(b);
        }
    }
    boxes
}

/// Actively tests whether a candidate box contains a time value ("HH:MM"):
/// horizontal glyph runs (digits) separated by a narrow two-vertical-dot
/// colon (:) followed by more digit runs. Returns the log-odds delta and the
/// trace of the steps taken.
fn prove_time_pattern(px: &Pixels, box_: Rect, bg: Rgb, tol: i32) -> (f64, Vec<String>) {
    let (w, h) = (box_.w(), box_.h());
    if w < 18 || h < 7 {
        return (-1.0, vec!["too-small-for-time".to_string()]);
    }
    // Build a compact column ink profile (sample every 1px horizontally, up to
    // 12 rows vertically inside the box).
    let step_y = 1.max(h / 12);
    let mut col_ink = vec![0i32; w as usize];
    let mut col_top = vec![0i32; w as usize];
    let mut col_bot = vec![0i32; w as usize];
    let mut col_mid = vec![false; w as usize];
    let mid_y = box_.y0 + h / 2;

    for dx in 0..w {
        let x = box_.x0 + dx;
        let (mut top, mut bot) = (h, -1);
        let mut y = box_.y0;
        while y < box_.y1 {
            if !similar(px.at(x, y), bg, tol) {
                col_ink[dx as usize] += 1;
                let ry = y - box_.y0;
                if ry < top {
                    top = ry;
                }
                if ry > bot {
                    bot = ry;
                }
                if (y - mid_y).abs() <= 1.max(step_y) {
                    col_mid[dx as usize] = true;
                }
            }
            y += step_y;
        }
        col_top[dx as usize] = top;
        col_bot[dx as usize] = bot;
    }

    // Segment contiguous ink columns into glyph runs.
    #[derive(Clone, Copy)]
    struct Run {
        ink_cols: i32,
        /// vertical gap in middle (two dots of a colon)
        has_gap_at: bool,
    }
    let mut runs: Vec<Run> = Vec::new();
    let mut dx = 0;
    while dx < w {
        if col_ink[dx as usize] == 0 {
            dx += 1;
            continue;
        }
        let x0 = dx;
        let mut has_mid = false;
        let (mut min_t, mut max_b) = (h, -1);
        while dx < w && col_ink[dx as usize] > 0 {
            if col_mid[dx as usize] {
                has_mid = true;
            }
            if col_top[dx as usize] < min_t {
                min_t = col_top[dx as usize];
            }
            if col_bot[dx as usize] > max_b {
                max_b = col_bot[dx as usize];
            }
            dx += 1;
        }
        let x1 = dx - 1;
        let rw = x1 - x0 + 1;
        let span_h = 0.max(max_b - min_t);
        // A colon is narrow (1..4px wide), has ink above and below center, and
        // a clear background gap right at midY!
        let is_colon = rw <= 4 && span_h >= 3.max(h / 4) && !has_mid;
        runs.push(Run { ink_cols: rw, has_gap_at: is_colon });
    }

    let mut delta = 0.0;
    let mut trace: Vec<String> = Vec::new();
    if runs.len() >= 3 {
        delta += 0.7;
        trace.push("digit-runs".to_string());
    } else {
        return (-0.8, vec!["too-few-glyphs".to_string()]);
    }

    // Look for digit(s) -> colon (2 vertical dots) -> digit(s).
    for i in 1..runs.len().saturating_sub(1) {
        if runs[i].has_gap_at {
            delta += 1.4;
            trace.push("colon-2dots".to_string());
            if i + 1 < runs.len() && runs[i + 1].ink_cols >= 2 {
                delta += 1.0;
                trace.push("digits-after-colon".to_string());
            }
            return (delta, trace);
        }
    }
    (delta, trace)
}

/// Checks for >=3 horizontal glyph runs with consistent height inside a
/// candidate box. Returns the log-odds delta and the trace of the steps taken.
fn prove_text_run_pattern(px: &Pixels, box_: Rect, bg: Rgb, tol: i32) -> (f64, Vec<String>) {
    let (w, h) = (box_.w(), box_.h());
    if w < 16 || h < 6 {
        return (-0.8, vec!["too-small-for-text".to_string()]);
    }
    let step_x = 1.max(w / 60);
    let step_y = 1.max(h / 8);
    let mut runs = 0;
    let mut in_run = false;
    let mut dx = 0;
    while dx < w {
        let x = box_.x0 + dx;
        let mut has = false;
        let mut y = box_.y0;
        while y < box_.y1 {
            if !similar(px.at(x, y), bg, tol) {
                has = true;
                break;
            }
            y += step_y;
        }
        if has && !in_run {
            runs += 1;
            in_run = true;
        } else if !has {
            in_run = false;
        }
        dx += step_x;
    }
    if runs >= 3 {
        return (0.9, vec!["text-glyph-rhythm".to_string()]);
    }
    (-0.5, vec!["no-text-rhythm".to_string()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;

    use serde_json::Value;

    fn concept(id: &str, kind: &str) -> Concept {
        Concept { id: id.to_string(), name: id.to_string(), kind: kind.to_string(), ..Default::default() }
    }

    fn meta(pairs: &[(&str, Value)]) -> HashMap<String, Value> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    #[test]
    fn synthesize_hypothesis_reads_the_graph() {
        let g = Graph::new();
        g.add_concept(Concept { prior: 0.02, ..concept("unknown.thing", KIND_DESKTOP) });
        // A concept the graph does not know keeps the defaults (and the prior is
        // not clamped on the missing-concept path).
        let h = synthesize_hypothesis(&g, "missing", "");
        assert_eq!(h.concept_id, "missing");
        assert_eq!((h.min_w, h.max_w, h.min_h, h.max_h, h.prior), (12, 1600, 8, 1000, 0.35));
        // A known concept's prior is clamped into [0.15, 0.85].
        let h = synthesize_hypothesis(&g, "unknown.thing", "");
        assert_eq!(h.prior, 0.15);

        // A clock: shows time, inside the panel; the region defaults to the right
        // end (centered on GNOME) and the size range narrows.
        g.add_concept(concept("de.panel-clock", KIND_DESKTOP));
        g.add_edge("de.panel-clock", "time", REL_SHOWS, 0.95, HashMap::new());
        g.add_edge("de.panel-clock", "rel.inside", REL_LOCATED, 0.95, meta(&[("of", json!("desktop.panel"))]));
        let h = synthesize_hypothesis(&g, "de.panel-clock", "");
        assert_eq!((h.pattern.as_str(), h.container_id.as_str(), h.region.as_str()), ("time", "desktop.panel", "right"));
        assert_eq!((h.min_w, h.max_w, h.min_h, h.max_h), (24, 240, 8, 64));
        let h = synthesize_hypothesis(&g, "de.panel-clock", "GNOME");
        assert_eq!(h.region, "center");
        // Without a container the clock is looked for in the panel.
        g.add_concept(concept("clock.elsewhere", KIND_DESKTOP));
        g.add_concept(Concept { attributes: meta(&[("pattern", json!("time"))]), ..concept("clock.attr", KIND_DESKTOP) });
        assert_eq!(synthesize_hypothesis(&g, "clock.attr", "").container_id, C_PANEL);
        assert_eq!(synthesize_hypothesis(&g, "clock.attr", "").pattern, "time");

        // An icon: compact square; a label or menu entry: text.
        g.add_concept(concept(C_ICON, KIND_DESKTOP));
        g.add_concept(concept("desktop.trash-icon", KIND_DESKTOP));
        g.add_edge("desktop.trash-icon", C_ICON, REL_IS_A, 0.95, HashMap::new());
        g.add_concept(concept("desktop.label", KIND_DESKTOP));
        g.add_concept(concept("desktop.menu-entry", KIND_DESKTOP));
        g.add_edge("desktop.menu-entry", "desktop.label", REL_IS_A, 0.95, HashMap::new());
        g.add_concept(concept("fm.entry", KIND_DESKTOP));
        g.add_edge("fm.entry", "desktop.menu-entry", REL_IS_A, 0.95, HashMap::new());
        let h = synthesize_hypothesis(&g, "desktop.trash-icon", "");
        assert_eq!((h.pattern.as_str(), h.shape.as_str()), ("icon", "square"));
        assert_eq!((h.min_w, h.max_w, h.min_h, h.max_h), (16, 128, 16, 128));
        let h = synthesize_hypothesis(&g, "fm.entry", "");
        assert_eq!(h.pattern, "text");
        assert_eq!((h.min_w, h.max_w, h.min_h, h.max_h), (16, 480, 8, 48));
        // The shape comes from has-shape edges along the lineage, the region from
        // a "where" meta.
        g.add_concept(concept("desktop.thing", KIND_DESKTOP));
        g.add_edge("desktop.thing", "geo.square", REL_HAS_SHAPE, 0.9, HashMap::new());
        g.add_edge("desktop.thing", "rel.top-left", REL_LOCATED, 0.9, meta(&[("of", json!("desktop.window")), ("where", json!("top"))]));
        let h = synthesize_hypothesis(&g, "desktop.thing", "");
        assert_eq!((h.shape.as_str(), h.container_id.as_str(), h.region.as_str()), ("square", "desktop.window", "top"));
        assert_eq!(h.pattern, "", "nothing says what it shows");
    }

    #[test]
    fn focus_subregion_selects_the_expected_part() {
        let r = Rect::new(100, 200, 300, 400);
        assert_eq!(focus_subregion(r, "right"), Rect::new(100 + 200 * 65 / 100, 200, 300, 400));
        assert_eq!(focus_subregion(r, "left"), Rect::new(100, 200, 100 + 200 * 35 / 100, 400));
        assert_eq!(focus_subregion(r, "center"), Rect::new(100 + 200 * 32 / 100, 200, 100 + 200 * 68 / 100, 400));
        assert_eq!(focus_subregion(r, "top"), Rect::new(100, 200, 300, 200 + 200 * 35 / 100));
        assert_eq!(focus_subregion(r, "bottom"), Rect::new(100, 200 + 200 * 65 / 100, 300, 400));
        assert_eq!(focus_subregion(r, "elsewhere"), r);
    }

    #[test]
    fn estimate_dominant_color_is_the_robust_mode() {
        let mut img = Frame::new(100, 100);
        for y in 0..100 {
            for x in 0..100 {
                let c = if (10..30).contains(&x) && (10..30).contains(&y) { [200, 10, 10] } else { [240, 240, 240] };
                img.set(x, y, [c[0], c[1], c[2], 255]);
            }
        }
        let px = Pixels::new(Observation::new_shared(1, Some(Arc::new(img)), None), "test");
        assert_eq!(estimate_dominant_color(&px, Rect::new(0, 0, 100, 100), 20), Rgb::new(240, 240, 240));
        assert_eq!(estimate_dominant_color(&px, Rect::new(10, 10, 30, 30), 20), Rgb::new(200, 10, 10));
    }

    /// Paints a digital time "16:09" as block digits with a two-dot colon.
    fn paint_time(img: &mut Frame, x0: i32, y0: i32, c: [u8; 3]) {
        let digit = |img: &mut Frame, x: i32| {
            for y in y0..y0 + 20 {
                for xx in x..x + 8 {
                    img.set(xx, y, [c[0], c[1], c[2], 255]);
                }
            }
        };
        digit(img, x0);
        digit(img, x0 + 11);
        for (ya, yb) in [(7, 11), (17, 21)] {
            for y in y0 + ya..y0 + yb {
                for xx in x0 + 22..x0 + 25 {
                    img.set(xx, y, [c[0], c[1], c[2], 255]);
                }
            }
        }
        digit(img, x0 + 27);
        digit(img, x0 + 38);
    }

    #[test]
    fn prove_time_pattern_needs_digits_colon_digits() {
        let mut img = Frame::filled(200, 60, [246, 245, 244, 255]);
        paint_time(&mut img, 20, 10, [34, 34, 34]);
        let px = Pixels::new(Observation::new_shared(1, Some(Arc::new(img)), None), "test");
        let bg = Rgb::new(246, 245, 244);
        let box_ = Rect::new(18, 8, 20 + 46 + 3, 10 + 20 + 3);
        let (delta, steps) = prove_time_pattern(&px, box_, bg, 22);
        assert_eq!(delta, 0.7 + 1.4 + 1.0);
        assert_eq!(steps, vec!["digit-runs".to_string(), "colon-2dots".to_string(), "digits-after-colon".to_string()]);
        // One glyph run: too few.
        let mut img = Frame::filled(200, 60, [246, 245, 244, 255]);
        for y in 10..30 {
            for x in 20..40 {
                img.set(x, y, [34, 34, 34, 255]);
            }
        }
        let px = Pixels::new(Observation::new_shared(2, Some(Arc::new(img.clone())), None), "test");
        assert_eq!(prove_time_pattern(&px, Rect::new(20, 10, 40, 30), bg, 22), (-0.8, vec!["too-few-glyphs".to_string()]));
        assert_eq!(prove_time_pattern(&px, Rect::new(20, 10, 36, 16), bg, 22), (-1.0, vec!["too-small-for-time".to_string()]));
        // Three blocks without a colon: the digit runs alone.
        for x in [60, 70, 80] {
            for y in 10..30 {
                for xx in x..x + 6 {
                    img.set(xx, y, [34, 34, 34, 255]);
                }
            }
        }
        let px = Pixels::new(Observation::new_shared(3, Some(Arc::new(img)), None), "test");
        assert_eq!(prove_time_pattern(&px, Rect::new(20, 10, 86, 30), bg, 22), (0.7, vec!["digit-runs".to_string()]));
    }

    #[test]
    fn prove_text_run_pattern_counts_glyph_runs() {
        let mut img = Frame::filled(200, 40, [255, 255, 255, 255]);
        for x in [10, 18, 26, 34, 42, 50] {
            for y in 10..26 {
                for xx in x..x + 5 {
                    img.set(xx, y, [20, 20, 20, 255]);
                }
            }
        }
        let px = Pixels::new(Observation::new_shared(1, Some(Arc::new(img)), None), "test");
        let white = Rgb::new(255, 255, 255);
        assert_eq!(prove_text_run_pattern(&px, Rect::new(8, 8, 60, 28), white, 22), (0.9, vec!["text-glyph-rhythm".to_string()]));
        assert_eq!(prove_text_run_pattern(&px, Rect::new(8, 8, 24, 28), white, 22), (-0.5, vec!["no-text-rhythm".to_string()]));
        assert_eq!(prove_text_run_pattern(&px, Rect::new(8, 8, 22, 13), white, 22), (-0.8, vec!["too-small-for-text".to_string()]));
    }

    /// Go `TestPanelClockProbedEvenWhenEvidenceIsStale` (the direct probing
    /// part): the clock on a panel is proved by its colon and digits.
    #[test]
    fn synth_prober_proves_the_panel_clock() {
        let s = Space::new_space(None, "", default_config()).unwrap();
        // A light 27 px panel on a dark desktop, with "16:09" near its right end.
        let mut img = Frame::new(400, 100);
        for y in 0..100 {
            for x in 0..400 {
                let c = if y < 27 { [0xf6, 0xf5, 0xf4] } else { [20, 40, 80] };
                img.set(x, y, [c[0], c[1], c[2], 255]);
            }
        }
        paint_time(&mut img, 320, 4, [0x22, 0x22, 0x22]);
        let obs = Observation::new_shared(1, Some(Arc::new(img)), None);
        let px = Pixels::new(obs.clone(), SynthProber.id());
        let scope = Scope { space: Some(s), concept_id: "de.panel-clock".to_string(), ..Default::default() };
        let evs = SynthProber.probe(&Ctx::background(), &obs, &px, &scope).unwrap();
        let synth_ev = evs.iter().find(|e| e.prober_id == "pixel.synth").unwrap_or_else(|| panic!("pixel.synth missed; got {evs:?}"));
        let steps: Vec<String> = serde_json::from_value(synth_ev.details["steps"].clone()).unwrap();
        let joined = steps.join(",");
        assert!(
            joined.contains("colon-2dots") && joined.contains("digits-after-colon"),
            "expected active time-pattern proof (colon-2dots + digits-after-colon), got steps={steps:?} conf={} rect={:?}",
            synth_ev.conf,
            synth_ev.rect
        );
        assert!(synth_ev.conf >= 0.85, "expected high confidence after colon+digits proof, got {}", synth_ev.conf);
        assert_eq!(synth_ev.concept_id, "de.panel-clock");
        assert_eq!(synth_ev.detail_string("pattern"), "time");
        assert_eq!(synth_ev.detail_string("shape"), "rectangle");
        assert!(synth_ev.detail_bool("synth") && synth_ev.detail_bool("static"));
        // Without a space or a concept the prober has nothing to go on.
        let px = Pixels::new(obs.clone(), SynthProber.id());
        assert!(SynthProber.probe(&Ctx::background(), &obs, &px, &Scope::default()).unwrap().is_empty());
    }
}
