//! Port of `backend/internal/execution-engine/concept-space/v1/prober_synth.go`.

use crate::*;

use std::sync::Arc;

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

    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        px: &mut Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let Some(s) = scope.space.as_ref() else {
            return Ok(Vec::new());
        };
        if scope.concept_id.is_empty() {
            return Ok(Vec::new());
        }
        let de = s.graph().de();
        let mut h = synthesize_hypothesis(s.graph(), &scope.concept_id, &de);
        // What the user said the thing looks like ("a little blue rectangle")
        // narrows the hypothesis: where it is, its plausible size and shape.
        let hints = s.visual_hints();
        if let Some(hn) = hints.as_deref() {
            apply_hints_to_hypothesis(&mut h, hn);
        }
        if h.pattern.is_empty() && h.container_id.is_empty() {
            return Ok(Vec::new());
        }

        // 1. Gather container rects.
        let mut containers: Vec<Rect> = Vec::new();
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
            if let Some(hn) = hints.as_deref() {
                boxes = hint_order_boxes(obs, px, boxes, hn);
            }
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
                if let Some(hn) = hints.as_deref()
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
