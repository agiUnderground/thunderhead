//! Port of `backend/internal/execution-engine/concept-space/v1/look.go`.
//!
//! A described look: the colour staircase prober. A request can describe what
//! a thing looks like ("press on the orange button amd64", "click the little
//! blue rectangle", "the green round button", "the red X"). Such a thing is
//! found by its look — the colour staircase samples the target area at ~100
//! jittered points (a small thing is not stepped over), re-randomises the
//! phase and densifies where a pixel of the colour family turned up, grows the
//! connected blob of the colour into its bounding box and grades it against
//! the shape, kind and size the request described (connected colour blobs →
//! bounding box → shape/size score). The family is a flavour of the colour
//! (orange accepts yellow and gold, a button painted gold is "orange" enough);
//! when nothing of the family turns up at the densest density the hue range is
//! widened along the spectrum (neighbour colours are tried).
//!
//! The area is the window when the request names one, the web page's content
//! when a browser page is the context (a look on a page is looked for on the
//! page, never over the whole screen), else the whole screen.

use crate::*;

use std::sync::Arc;

use std::collections::HashMap;

use serde_json::Value;

/// `LookProber` (Go's `lookProber`): the colour staircase prober.
#[derive(Clone, Copy, Debug, Default)]
pub struct LookProber;

/// `lookBox` is one thing a described look found: its bounding box, the
/// colour family it was found by, the shape measured on its blob and how well
/// it fits the description (0..1, the best first).
#[derive(Clone, Debug)]
pub struct LookBox {
    pub rect: Rect,
    pub color: String,
    pub color_word: String,
    pub shape: String,
    pub fill: Rgb,
    pub score: f64,
    pub text: String,
}

impl Prober for LookProber {
    fn id(&self) -> &str {
        "pixel.look"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "A described look (colour family, shape, size): a sparse jittered colour staircase (~100 probes) re-randomised and densified at the colour, connected colour blobs grown to boxes and scored by shape and size, hue widened along the spectrum when nothing of the family turns up."
    }

    fn needs(&self) -> Vec<String> {
        Vec::new()
    }

    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let _ = obs;
        let Some(s) = scope.space.as_ref() else {
            return Ok(Vec::new());
        };
        if ctx.err().is_some() || scope.concept_id.is_empty() {
            return Ok(Vec::new());
        }
        let Some(hints) = s.visual_hints() else {
            return Ok(Vec::new());
        };
        if hints.colors.is_empty() {
            return Ok(Vec::new());
        }
        let area = look_area(ctx, px.obs(), scope.clone());
        if area.w() < 12 || area.h() < 12 {
            return Ok(Vec::new());
        }
        let boxes = find_looks(ctx, px, area, &hints);
        if boxes.is_empty() {
            return Ok(Vec::new());
        }
        let vocab = s.words();
        let mut out: Vec<Evidence> = Vec::with_capacity(boxes.len());
        let mut label_reads = 0;
        for b in &boxes {
            let fill = box_fill_rgb(px, b.rect);
            let mut details: HashMap<String, Value> = HashMap::new();
            details.insert("look".into(), Value::String("colour".into()));
            details.insert("color".into(), Value::String(b.color.clone()));
            details.insert("colorWord".into(), Value::String(b.color_word.clone()));
            details.insert("shape".into(), Value::String(b.shape.clone()));
            details.insert("lookScore".into(), Value::from(round(b.score, 2.0)));
            let fc = box_fill_color(px, b.rect);
            details.insert(
                "fill".into(),
                if fc.is_empty() {
                    Value::Null
                } else {
                    Value::Array(fc.iter().map(|n| Value::from(*n)).collect())
                },
            );
            details.insert("contentRect".into(), rect_details(b.rect));
            details.insert(
                "note".into(),
                Value::String(format!(
                    "a thing of the described look ({})",
                    describe_look(Some(&hints))
                )),
            );
            // The label written on the box names it ("the orange button
            // amd64"): read against the box's own fill colour, so the box the
            // request names is the one picked. An X or a round blob carries no
            // label. The letter reader is costly, so only boxes of a button's
            // size are read (a band of the colour is not a button whatever is
            // written on it), and at most a dozen of them per look.
            if b.shape != "x"
                && b.rect.w() >= 20
                && b.rect.w() <= 320
                && b.rect.h() >= 12
                && b.rect.h() <= 90
                && fill != Rgb::default()
                && label_reads < 12
            {
                label_reads += 1;
                let label = read_button_label(px, b.rect, fill, &vocab);
                if !label.is_empty() {
                    details.insert("text".into(), Value::String(label.clone()));
                    details.insert("word".into(), Value::String(label));
                }
            }
            // A box that fits the description better is believed more: the
            // recognizer picks the best-fitting region among the candidates.
            let conf = round(clamp(0.62 + 0.32 * b.score, 0.62, 0.94), 2.0);
            let mut ev = Evidence::new(&scope.concept_id, self.id(), conf, b.rect);
            ev.at = chrono::Utc::now();
            ev.details = details;
            out.push(ev);
        }
        Ok(out)
    }
}

/// `describeLook` is the description in words ("approximate small blue
/// rectangle").
pub fn describe_look(h: Option<&VisualHints>) -> String {
    let Some(h) = h else {
        return "look".to_string();
    };
    let s = h.summary();
    if !s.is_empty() {
        return s.strip_prefix("approximate ").unwrap_or(&s).to_string();
    }
    "look".to_string()
}

/// `lookArea` is where a described look is looked for: the scope's rectangle,
/// else the window the request named (or the active one), else the web page
/// shown when a browser page is the context, else the screen.
pub fn look_area(ctx: &Ctx, obs: &Arc<Observation>, scope: Scope) -> Rect {
    let r = scope.rect.clamp(obs.w, obs.h);
    if !r.is_empty() && r.area() < obs.w * obs.h * 85 / 100 {
        return r;
    }
    let mut kind = String::new();
    let mut win = String::new();
    if let Some(s) = scope.space.as_ref() {
        let (k, w) = s.look_scope();
        kind = k;
        win = w;
        if kind.is_empty()
            && let Some(h) = s.visual_hints()
            && h.container == "window"
        {
            kind = "window".to_string();
        }
    }
    if kind == "window" {
        let r = look_window_rect(obs, &win);
        if !r.is_empty() {
            return r;
        }
    }
    if kind != "screen"
        && let Some(s) = scope.space.as_ref()
    {
        let _ = s.ensure_evidence(ctx, obs, "web.page", 1);
        let mut page = Rect::default();
        for e in obs.evidence("web.page") {
            let r = e.rect.clamp(obs.w, obs.h);
            if r.is_empty() {
                continue;
            }
            if page.is_empty() {
                page = r;
            } else {
                page = union_rect(page, r);
            }
        }
        if page.w() >= 120 && page.h() >= 60 {
            return page;
        }
    }
    Rect {
        x0: 0,
        y0: 0,
        x1: obs.w,
        y1: obs.h,
    }
}

/// `lookWindowRect` is the rectangle of the window a look is scoped to: the
/// window whose class, instance or title names the program the request named
/// ("the browser window", "the terminal window"), else the active window, else
/// the topmost application window.
pub fn look_window_rect(obs: &Observation, name: &str) -> Rect {
    let needle = name.trim().to_lowercase();
    let mut active = Rect::default();
    let mut top = Rect::default();
    let mut top_rank: i32 = -1;
    for w in x11_windows_of(obs) {
        if !w.app() || w.minimized || w.width < 120 || w.height < 80 {
            continue;
        }
        let r = w.rect().clamp(obs.w, obs.h);
        if r.is_empty() {
            continue;
        }
        if !needle.is_empty() {
            let hay = format!("{} {} {}", w.class, w.instance, w.title).to_lowercase();
            if hay.contains(&needle) {
                return r;
            }
        }
        if w.active {
            active = r;
        }
        let mut rank = w.stack_rank;
        if rank == 0 {
            rank = 1;
        }
        if rank >= top_rank {
            top_rank = rank;
            top = r;
        }
    }
    if !active.is_empty() {
        return active;
    }
    top
}

/// `colourFlavours` are the colour families a described family accepts: the
/// family itself and its neighbours on the spectrum — an orange button may be
/// painted gold or yellow and still be called orange.
fn colour_flavours(family: &str) -> Vec<&'static str> {
    match family {
        "red" => vec!["red", "orange", "pink"],
        "orange" => vec!["orange", "yellow", "red"],
        "yellow" => vec!["yellow", "orange", "green"],
        "green" => vec!["green", "yellow", "cyan"],
        "cyan" => vec!["cyan", "green", "blue"],
        "blue" => vec!["blue", "cyan", "purple"],
        "purple" => vec!["purple", "blue", "pink"],
        "pink" => vec!["pink", "purple", "red"],
        "brown" => vec!["brown", "orange", "red"],
        "black" => vec!["black", "gray"],
        "white" => vec!["white", "gray"],
        "gray" => vec!["gray", "white", "black"],
        _ => Vec::new(),
    }
}

fn hue_in_range_q(h: f64, h0: f64, h1: f64, slack: f64) -> bool {
    if h0 <= h1 {
        return h >= h0 - slack && h <= h1 + slack;
    }
    // Wraps around 360 (red).
    h >= h0 - slack || h <= h1 + slack
}

/// `colourMatchesFamily` reports whether a pixel is of the family (any shade),
/// with the hue range widened by widen degrees ("try nearby colours").
pub fn colour_matches_family(c: Rgb, fam: &str, widen: f64) -> bool {
    let spec = color_family_spec(fam);
    let (h, s, v) = rgb_to_hsv(c);
    if spec.achromatic {
        if v < spec.a_v_min - 0.14 - widen / 100.0
            || v > spec.a_v_max + 0.14 + widen / 100.0
            || s > spec.a_s_max + 0.10 + widen / 200.0
        {
            return false;
        }
        return true;
    }
    if !hue_in_range_q(h, spec.h0, spec.h1, 8.0 + widen) {
        return false;
    }
    if s < spec.s_min * 0.5 || v < spec.v_min * 0.5 || (spec.v_max > 0.0 && v > spec.v_max * 1.15) {
        return false;
    }
    true
}

fn colour_matches_any(c: Rgb, fams: &[String], widen: f64) -> bool {
    fams.iter().any(|f| colour_matches_family(c, f, widen))
}

/// `findLooks` finds every thing in area that looks like the description: for
/// each colour family the colour staircase runs, each connected blob found is
/// grown to its bounding box and scored against the shape, kind and size
/// hints; only what fits them is kept, the best-fitting first.
pub fn find_looks(ctx: &Ctx, px: &Pixels, area: Rect, hints: &VisualHints) -> Vec<LookBox> {
    if hints.colors.is_empty() {
        return Vec::new();
    }
    let area = area.clamp(px.obs.w, px.obs.h);
    if area.w() < 8 || area.h() < 8 {
        return Vec::new();
    }
    let mut out: Vec<LookBox> = Vec::new();
    for h in &hints.colors {
        if h.family.is_empty() {
            continue;
        }
        for b in colour_blobs(ctx, px, area, h, Some(hints)) {
            if out.iter().any(|o| o.rect.iou(&b.rect) > 0.3) {
                continue;
            }
            out.push(b);
        }
    }
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

/// `colourStaircase` finds filled boxes of a colour family in area: sparse
/// jittered probes first (~100 over the area), re-randomised and denser on
/// each pass, and the hue widened along the spectrum when the family itself
/// finds nothing. It stops at the first pass that finds a box.
pub fn colour_staircase(
    ctx: &Ctx,
    px: &Pixels,
    area: Rect,
    hint: &VisualColorHint,
    hints: Option<&VisualHints>,
) -> Vec<Rect> {
    let hs: VisualHints = match hints {
        Some(h) => {
            let mut cp = h.clone();
            cp.colors = vec![hint.clone()];
            cp
        }
        None => VisualHints {
            colors: vec![hint.clone()],
            approx: true,
            ..Default::default()
        },
    };
    colour_blobs(ctx, px, area, hint, Some(&hs))
        .into_iter()
        .map(|b| b.rect)
        .collect()
}

struct StairPass {
    step: i32,
    widen: f64,
    fams: Vec<String>,
    phase: i32, // 0: the family itself, 1: its flavours, 2: the hue widened
}

/// `colourBlobs` is the staircase for one colour: it samples the area at ~100
/// jittered points, densifies where the colour turned up (a new phase each
/// pass) and grows each connected blob of the colour into a box graded by the
/// description.
pub fn colour_blobs(
    ctx: &Ctx,
    px: &Pixels,
    area: Rect,
    hint: &VisualColorHint,
    hints: Option<&VisualHints>,
) -> Vec<LookBox> {
    let area = area.clamp(px.obs.w, px.obs.h);
    if area.w() < 8 || area.h() < 8 || hint.family.is_empty() {
        return Vec::new();
    }
    let mut fams: Vec<String> = colour_flavours(&hint.family)
        .into_iter()
        .map(|s| s.to_string())
        .collect();
    if fams.is_empty() {
        fams = vec![hint.family.clone()];
    }
    let (mut max_w, mut max_h) = (560i32, 200i32);
    let (mut min_w, mut min_h) = (12i32, 8i32);
    if let Some(hints) = hints {
        for sz in &hints.sizes {
            match sz.size.as_str() {
                "small" | "little" | "tiny" | "mini" => {
                    max_w = max_w.min(260);
                    max_h = max_h.min(110);
                }
                "large" | "big" | "huge" | "giant" => {
                    max_w = max_w.max(900);
                    max_h = max_h.max(360);
                    min_w = min_w.max(24);
                    min_h = min_h.max(16);
                }
                _ => {}
            }
        }
    }
    // ~100 probes at 96 px spacing over a page-sized area; each pass is
    // re-randomised (a new phase) and denser. The family itself is looked for
    // first at every density; the neighbouring flavours of it (an orange look
    // takes yellow and gold, and as a last resort red) and then the hue
    // widened along the spectrum are tried only when the family itself found
    // nothing — on a page with gold buttons under a dark red navigation bar,
    // "the orange button" is a gold one, never a piece of the bar.
    let own = vec![hint.family.clone()];
    let mut passes: Vec<StairPass> = Vec::new();
    for st in [96, 72, 48, 32, 20, 14] {
        passes.push(StairPass {
            step: st,
            widen: 0.0,
            fams: own.clone(),
            phase: 0,
        });
    }
    if fams.len() > 1 {
        for st in [96, 48, 20, 14] {
            passes.push(StairPass {
                step: st,
                widen: 0.0,
                fams: fams.clone(),
                phase: 1,
            });
        }
    }
    passes.push(StairPass {
        step: 14,
        widen: 12.0,
        fams: fams.clone(),
        phase: 2,
    });
    passes.push(StairPass {
        step: 10,
        widen: 24.0,
        fams,
        phase: 2,
    });
    let mut boxes: Vec<LookBox> = Vec::new();
    // every blob grown (kept or not), so later probes skip it
    let mut covered: Vec<Rect> = Vec::new();
    let mut added;
    for ps in &passes {
        if ctx.err().is_some() {
            return boxes;
        }
        // The family (or an earlier phase) found them: the next phase is not
        // tried.
        if ps.phase > 0 && !boxes.is_empty() {
            break;
        }
        let mut ox = area.x0;
        let mut oy = area.y0;
        if ps.step > 1 {
            ox += px.rng_intn(ps.step);
            oy += px.rng_intn(ps.step);
        }
        let same = |c: Rgb| colour_matches_any(c, &ps.fams, ps.widen);
        added = 0;
        let mut y = oy;
        while y < area.y1 {
            let mut x = ox;
            while x < area.x1 {
                if !same(px.at(x, y)) {
                    x += ps.step;
                    continue;
                }
                let known = covered.iter().any(|b| b.contains_point(x, y));
                if known {
                    x += ps.step;
                    continue;
                }
                let (b, count, ok) = colour_blob_at(px, area, x, y, &same, max_w, max_h);
                if !ok {
                    x += ps.step;
                    continue;
                }
                covered.push(b.pad(2));
                if b.w() < min_w || b.h() < min_h || b.w() > max_w || b.h() > max_h {
                    x += ps.step;
                    continue;
                }
                // Not a page-wide band (a heading rule, a coloured page
                // band): a thing the person described is part of what is on
                // the page.
                if b.w() * 10 > area.w() * 8 && b.h() < 40 {
                    x += ps.step;
                    continue;
                }
                let dup = boxes.iter().any(|o| o.rect.iou(&b) > 0.3);
                if dup {
                    x += ps.step;
                    continue;
                }
                let (score, shape, fits) = look_fit(px, b, count, &same, hints);
                if !fits {
                    x += ps.step;
                    continue;
                }
                boxes.push(LookBox {
                    rect: b,
                    color: hint.family.clone(),
                    color_word: hint.word.clone(),
                    shape,
                    score,
                    fill: Rgb::default(),
                    text: String::new(),
                });
                added += 1;
                x += ps.step;
            }
            y += ps.step;
        }
        // Once boxes are found, the denser passes look for the neighbours the
        // sparse ones stepped over; two dense passes that add nothing mean the
        // area is covered.
        if !boxes.is_empty() && ps.step <= 20 && added == 0 {
            break;
        }
    }
    boxes.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    boxes
}

/// `colourBlobAt` grows the connected blob of the colour around (x,y) — a
/// scanline flood fill inside the area, the way a person's eye follows one
/// coloured shape — and returns its bounding box and how many pixels of the
/// colour it covers. A blob wider or taller than maxW/maxH (a band the size of
/// the page) is refused.
pub fn colour_blob_at(
    px: &Pixels,
    area: Rect,
    x: i32,
    y: i32,
    same: &dyn Fn(Rgb) -> bool,
    max_w: i32,
    max_h: i32,
) -> (Rect, i32, bool) {
    if !same(px.at(x, y)) {
        return (Rect::default(), 0, false);
    }
    // The window the blob may occupy around the seed: a page-wide fill never
    // allocates or scans further than a blob could be.
    let wx0 = area.x0.max(x - max_w + 1);
    let wy0 = area.y0.max(y - max_h + 1);
    let wx1 = area.x1.min(x + max_w);
    let wy1 = area.y1.min(y + max_h);
    let ww = wx1 - wx0;
    let wh = wy1 - wy0;
    if ww <= 0 || wh <= 0 {
        return (Rect::default(), 0, false);
    }
    let mut seen = vec![false; (ww * wh) as usize];
    let idx = |xx: i32, yy: i32| -> usize { ((yy - wy0) * ww + (xx - wx0)) as usize };
    let in_win = |xx: i32, yy: i32| -> bool { xx >= wx0 && xx < wx1 && yy >= wy0 && yy < wy1 };
    let mut stack: Vec<(i32, i32)> = vec![(x, y)];
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (x, x, y, y);
    let mut count = 0;
    while let Some((sx, sy)) = stack.pop() {
        if !in_win(sx, sy) || seen[idx(sx, sy)] || !same(px.at(sx, sy)) {
            continue;
        }
        let mut l = sx;
        while l - 1 >= wx0 && sx - l < max_w && !seen[idx(l - 1, sy)] && same(px.at(l - 1, sy)) {
            l -= 1;
        }
        let mut r = sx;
        while r + 1 < wx1 && r - sx < max_w && !seen[idx(r + 1, sy)] && same(px.at(r + 1, sy)) {
            r += 1;
        }
        for xx in l..=r {
            seen[idx(xx, sy)] = true;
        }
        count += r - l + 1;
        if l < min_x {
            min_x = l;
        }
        if r > max_x {
            max_x = r;
        }
        if sy < min_y {
            min_y = sy;
        }
        if sy > max_y {
            max_y = sy;
        }
        if max_x - min_x + 1 > max_w || max_y - min_y + 1 > max_h {
            return (Rect::default(), 0, false);
        }
        for dy in [-1i32, 1] {
            let ny = sy + dy;
            if ny < wy0 || ny >= wy1 {
                continue;
            }
            let mut in_run = false;
            for xx in l..=r {
                if seen[idx(xx, ny)] {
                    in_run = false;
                    continue;
                }
                if same(px.at(xx, ny)) {
                    if !in_run {
                        stack.push((xx, ny));
                        in_run = true;
                    }
                } else {
                    in_run = false;
                }
            }
        }
    }
    (
        Rect {
            x0: min_x,
            y0: min_y,
            x1: max_x + 1,
            y1: max_y + 1,
        },
        count,
        true,
    )
}

/// `lookFit` grades a blob's bounding box against the shape, kind and size the
/// description named: the fill share, how far the colour reaches the box's
/// border, the corners and the diagonals tell a rectangle from a round thing
/// or an X, and the box's size tells a little thing from a big one. It reports
/// whether the blob fits the description at all and how well (0..1).
pub fn look_fit(
    px: &Pixels,
    box_: Rect,
    count: i32,
    same: &dyn Fn(Rgb) -> bool,
    hints: Option<&VisualHints>,
) -> (f64, String, bool) {
    if box_.w() < 6 || box_.h() < 6 {
        return (0.0, String::new(), false);
    }
    let fill = count as f64 / box_.area().max(1) as f64;
    let (edge, corners, diag) = blob_edges(px, box_, same);
    let aspect = box_.w() as f64 / box_.h().max(1) as f64;
    let mut want = String::new();
    if let Some(h) = hints {
        if !h.shapes.is_empty() {
            want = h.shapes[0].shape.clone();
        } else {
            want = h.kind.clone();
        }
    }
    let mut shape_score = 0.0f64;
    let mut shape = String::new();
    let mut fits = false;
    match want.as_str() {
        "circle" => {
            shape = "circle".into();
            (shape_score, fits) = score_circle(fill, edge, corners, aspect);
        }
        "rectangle" | "square" => {
            shape = want.clone();
            (shape_score, fits) = score_rect(fill, edge);
            if fits && want == "square" {
                if !(0.62..=1.62).contains(&aspect) {
                    fits = false;
                } else {
                    shape_score = clamp01(shape_score * clamp01(1.0 - 0.7 * aspect.ln().abs()));
                }
            }
        }
        "button" => {
            let (mut rs, rok) = score_rect(fill, edge);
            let (mut cs, cok) = score_circle(fill, edge, corners, aspect);
            if rok {
                // A button is usually wider than tall: a square blob of the
                // colour is as likely an icon or a swatch as a button.
                rs *= 0.82 + 0.18 * clamp01((aspect - 1.0) / 1.5);
                if aspect < 0.5 {
                    rs -= 0.25; // a tall narrow strip is no button
                }
            }
            if cok {
                cs = clamp01(cs + 0.05);
            }
            if rok && (!cok || rs >= cs) && rs >= 0.35 {
                shape = "rectangle".into();
                shape_score = rs;
                fits = true;
            } else if cok && cs >= 0.5 {
                shape = "circle".into();
                shape_score = cs;
                fits = true;
            }
        }
        "icon" => {
            shape = "icon".into();
            (shape_score, fits) = score_icon(fill, diag, aspect);
        }
        "x" => {
            shape = "x".into();
            (shape_score, fits) = score_x(fill, edge, diag, aspect);
        }
        "" => {
            // No shape named: a filled thing, rectangular or round.
            shape = "rectangle".into();
            (shape_score, fits) = score_rect(fill, edge);
            let (cs, cok) = score_circle(fill, edge, corners, aspect);
            if cok && (!fits || cs > shape_score) {
                shape = "circle".into();
                shape_score = cs;
                fits = true;
            }
        }
        _ => {
            shape = want.clone();
            (shape_score, fits) = score_rect(fill, edge);
        }
    }
    if !fits {
        return (0.0, shape, false);
    }
    if let Some(h) = hints
        && !h.sizes.is_empty()
    {
        let (size_score, size_ok) = score_size(Some(h), box_.w(), box_.h());
        if !size_ok {
            return (0.0, shape, false);
        }
        return (clamp01(0.68 * shape_score + 0.32 * size_score), shape, true);
    }
    (clamp01(shape_score), shape, true)
}

/// `scoreRect` grades a filled box: the colour covers most of its interior (a
/// label's ink is the rest) and reaches all four sides.
pub fn score_rect(fill: f64, edge: f64) -> (f64, bool) {
    if edge < 0.32 || fill < 0.32 {
        return (0.0, false);
    }
    (clamp01(0.5 * clamp01(fill / 0.8) + 0.5 * edge), true)
}

/// `scoreCircle` grades a round thing: the middle is filled, the border is not
/// (the box's edges and corners are the background around a circle) and the
/// box is roughly square. A filled rectangle or a rounded square fails it.
pub fn score_circle(fill: f64, edge: f64, corners: f64, aspect: f64) -> (f64, bool) {
    if fill < 0.35 || fill > 0.96 || edge > 0.8 {
        return (0.0, false);
    }
    if !(0.62..=1.62).contains(&aspect) {
        return (0.0, false);
    }
    let s = 0.45 * clamp01((fill - 0.35) / 0.4)
        + 0.35 * (1.0 - clamp01(edge / 0.8))
        + 0.20 * (1.0 - corners);
    (clamp01(s), s >= 0.5)
}

/// `scoreX` grades an X (or a cross): two diagonal strokes, a low fill share
/// and the colour along both diagonals.
pub fn score_x(fill: f64, edge: f64, diag: f64, aspect: f64) -> (f64, bool) {
    if fill > 0.6 || diag < 0.5 {
        return (0.0, false);
    }
    if !(0.55..=1.8).contains(&aspect) {
        return (0.0, false);
    }
    let s = 0.55 * diag + 0.25 * (1.0 - clamp01(fill / 0.5)) + 0.20 * (1.0 - clamp01(edge / 0.5));
    (clamp01(s), s >= 0.5)
}

/// `scoreIcon` grades an icon: a compact picture, roughly square, filled (or
/// an X-like glyph), never a long strip.
pub fn score_icon(fill: f64, diag: f64, aspect: f64) -> (f64, bool) {
    if !(0.45..=2.2).contains(&aspect) {
        return (0.0, false);
    }
    if fill < 0.22 && diag < 0.5 {
        return (0.0, false);
    }
    let fillness = fill.max(diag * 0.75);
    let fit = clamp01(1.0 - aspect.ln().abs() / 2.2f64.ln());
    (clamp01(0.55 * fit + 0.45 * clamp01(fillness / 0.6)), true)
}

/// `scoreSize` grades a box's size against the size words of the description:
/// "little"/"small" keeps only small things, "big"/"large" only big ones.
pub fn score_size(hints: Option<&VisualHints>, w: i32, h: i32) -> (f64, bool) {
    let Some(hints) = hints else {
        return (1.0, true);
    };
    if hints.sizes.is_empty() {
        return (1.0, true);
    }
    let mut best = 0.0f64;
    let mut ok = false;
    for sz in &hints.sizes {
        match sz.size.as_str() {
            "small" | "little" | "tiny" | "mini" => {
                if w > 260 || h > 110 {
                    continue;
                }
                let m = w.max(h) as f64;
                ok = true;
                let s = clamp01(1.0 - (m - 90.0) / 170.0);
                if s > best {
                    best = s;
                }
            }
            "large" | "big" | "huge" | "giant" => {
                if w < 80 && h < 50 {
                    continue;
                }
                let m = w.max(h) as f64;
                ok = true;
                let s = clamp01(0.55 + (m - 90.0) / 240.0);
                if s > best {
                    best = s;
                }
            }
            "wide" => {
                if w >= 48 && w >= h * 2 {
                    best = 1.0;
                    ok = true;
                }
            }
            "narrow" | "tall" => {
                if h >= w {
                    best = 1.0;
                    ok = true;
                }
            }
            _ => {}
        }
    }
    if !ok {
        return (0.0, false);
    }
    (clamp01(best), true)
}

/// `blobEdges` measures a blob's box: the share of its border (1 px inside the
/// box) that is the colour, the share of its corners (at an inset inside any
/// rounding) and the share of its two diagonals. A filled rectangle has all
/// three; a round thing has the diagonals but neither the border nor the
/// corners; an X has the diagonals and low fill.
pub fn blob_edges(px: &Pixels, box_: Rect, same: &dyn Fn(Rgb) -> bool) -> (f64, f64, f64) {
    let mut n = 0;
    let mut hit = 0;
    for i in 0..16 {
        let x = box_.x0 + 1 + i * (box_.w() - 3) / 15;
        let y = box_.y0 + 1 + i * (box_.h() - 3) / 15;
        for (qx, qy) in [
            (x, box_.y0 + 1),
            (x, box_.y1 - 2),
            (box_.x0 + 1, y),
            (box_.x1 - 2, y),
        ] {
            n += 1;
            if same(px.at(qx, qy)) {
                hit += 1;
            }
        }
    }
    let edge = if n > 0 { hit as f64 / n as f64 } else { 0.0 };
    let ci = 2.max(box_.w().min(box_.h()) / 10);
    let mut cn = 0;
    let mut ch = 0;
    for (qx, qy) in [
        (box_.x0 + ci, box_.y0 + ci),
        (box_.x1 - 1 - ci, box_.y0 + ci),
        (box_.x0 + ci, box_.y1 - 1 - ci),
        (box_.x1 - 1 - ci, box_.y1 - 1 - ci),
    ] {
        cn += 1;
        if qx >= box_.x0 && qx < box_.x1 && qy >= box_.y0 && qy < box_.y1 && same(px.at(qx, qy)) {
            ch += 1;
        }
    }
    let corners = if cn > 0 { ch as f64 / cn as f64 } else { 0.0 };
    let mut dn = 0;
    let mut dh = 0;
    for i in 1..13 {
        let x1 = box_.x0 + i * box_.w() / 13;
        let y1 = box_.y0 + i * box_.h() / 13;
        let x2 = box_.x1 - 1 - i * box_.w() / 13;
        let y2 = box_.y0 + i * box_.h() / 13;
        for (qx, qy) in [(x1, y1), (x2, y2)] {
            dn += 1;
            if same(px.at(qx, qy)) {
                dh += 1;
            }
        }
    }
    let diag = if dn > 0 { dh as f64 / dn as f64 } else { 0.0 };
    (edge, corners, diag)
}

/// `boxFillRGB` is the mean colour of a box's samples (its fill) as a colour.
pub fn box_fill_rgb(px: &Pixels, r: Rect) -> Rgb {
    let cc = box_fill_color(px, r);
    if cc.len() < 3 {
        return Rgb::default();
    }
    Rgb::new(cc[0] as u8, cc[1] as u8, cc[2] as u8)
}

/// `boxFillColor` is the mean colour of a box's samples (its fill, for the
/// report).
pub fn box_fill_color(px: &Pixels, r: Rect) -> Vec<i32> {
    if r.w() <= 0 || r.h() <= 0 {
        return Vec::new();
    }
    let (mut sr, mut sg, mut sb, mut n) = (0i32, 0i32, 0i32, 0i32);
    for j in 0..3 {
        let y = r.y0 + (2 * j + 1) * r.h() / 6;
        for i in 0..5 {
            let x = r.x0 + (2 * i + 1) * r.w() / 10;
            let c = px.at(x, y);
            sr += c.r as i32;
            sg += c.g as i32;
            sb += c.b as i32;
            n += 1;
        }
    }
    if n == 0 {
        return Vec::new();
    }
    vec![sr / n, sg / n, sb / n]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    use std::time::Duration;

    const LOOK_BLUE: [u8; 4] = [40, 100, 220, 255];
    const LOOK_GREEN: [u8; 4] = [50, 170, 70, 255];
    const LOOK_RED: [u8; 4] = [220, 50, 50, 255];
    const LOOK_YELLOW: [u8; 4] = [240, 215, 60, 255];

    fn fill_circle(img: &mut Frame, cx: i32, cy: i32, r: i32, c: [u8; 4]) {
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                let (dx, dy) = (x - cx, y - cy);
                if dx * dx + dy * dy <= r * r {
                    img.set(x, y, c);
                }
            }
        }
    }

    /// Draws an X (two diagonal strokes) filling a square box.
    fn fill_x(img: &mut Frame, box_: Rect, thick: i32, c: [u8; 4]) {
        let w = box_.w();
        for y in box_.y0..box_.y1 {
            for x in box_.x0..box_.x1 {
                let dx = x - box_.x0;
                let dy = y - box_.y0;
                if (dx - dy).abs() < thick || (w - 1 - dx - dy).abs() < thick {
                    img.set(x, y, c);
                }
            }
        }
    }

    /// `lookImage` is a desktop screen (a panel along the top over a dark
    /// background) the colours of the described looks are drawn on.
    fn look_image(w: u32, h: u32) -> Frame {
        new_synth_screen(w, h).with_panel().img
    }

    fn hints_of(text: &str) -> VisualHints {
        parse_visual_hints(text).expect("visual hints")
    }

    /// The colour staircase finds a described colour family, and the size and
    /// shape kinds filter what it finds: two blue rectangles, one big and one
    /// small, and the description picks the one it described.
    #[test]
    fn look_picks_the_described_size() {
        let s = new_test_space();
        let mut img = look_image(800, 600);
        let big = Rect::new(60, 60, 380, 200); // 320x140
        let small = Rect::new(420, 420, 490, 452); // 70x32
        fill(&mut img, big, LOOK_BLUE);
        fill(&mut img, small, LOOK_BLUE);
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let px = Pixels::new(obs.clone(), "pixel.look");
        let area = Rect::new(0, 0, 800, 600);
        let ctx = Ctx::background();

        let boxes = find_looks(
            &ctx,
            &px,
            area,
            &hints_of("click the little blue rectangle"),
        );
        assert!(
            boxes.len() == 1 && boxes[0].rect.iou(&small) >= 0.9,
            "little blue rectangle = {boxes:?}, want only {small:?}"
        );
        let boxes = find_looks(&ctx, &px, area, &hints_of("click the big blue rectangle"));
        assert!(
            boxes.len() == 1 && boxes[0].rect.iou(&big) >= 0.9,
            "big blue rectangle = {boxes:?}, want only {big:?}"
        );
        // The family: orange accepts orange, gold and yellow tones, and no
        // other colour.
        for c in [
            [0xf0, 0xa0, 0x00, 255],
            [250, 204, 46, 255],
            [245, 220, 60, 255],
        ] {
            let mut oimg = look_image(600, 400);
            fill(&mut oimg, Rect::new(200, 150, 320, 190), c);
            let oobs = s.new_observation(
                Some(Arc::new(oimg)),
                "",
                Point::default(),
                false,
                Duration::ZERO,
            );
            let opx = Pixels::new(oobs.clone(), "pixel.look");
            let got = find_looks(
                &ctx,
                &opx,
                Rect::new(0, 0, 600, 400),
                &hints_of("press the orange button"),
            );
            assert!(
                got.len() == 1,
                "orange look for {c:?} found {got:?}, want the button"
            );
        }
        // A blue look does not find an orange button.
        let mut oimg = look_image(600, 400);
        fill(
            &mut oimg,
            Rect::new(200, 150, 320, 190),
            [0xd0, 0x70, 0x10, 255],
        );
        let oobs = s.new_observation(
            Some(Arc::new(oimg)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let opx = Pixels::new(oobs.clone(), "pixel.look");
        let got = find_looks(
            &ctx,
            &opx,
            Rect::new(0, 0, 600, 400),
            &hints_of("press the blue button"),
        );
        assert!(
            got.is_empty(),
            "blue look = {got:?}, want nothing on orange"
        );
    }

    /// The colour family of orange accepts yellow (gold) tones, but the orange
    /// button fits "the orange button" better than a yellow icon or circle:
    /// the best-fitting thing comes first.
    #[test]
    fn look_orange_button_beats_yellow_icon() {
        let s = new_test_space();
        let mut img = look_image(1920, 1080);
        let button = Rect::new(60, 330, 280, 386);
        fill(&mut img, button, [0xf0, 0xa0, 0x00, 255]);
        fill(&mut img, Rect::new(700, 500, 748, 548), LOOK_YELLOW);
        fill_circle(&mut img, 1000, 540, 40, LOOK_YELLOW);
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let px = Pixels::new(obs.clone(), "pixel.look");
        let boxes = find_looks(
            &Ctx::background(),
            &px,
            Rect::new(0, 0, 1920, 1080),
            &hints_of("press the orange button"),
        );
        assert!(
            boxes.len() >= 2,
            "boxes = {boxes:?}, want the orange button and the yellow shapes"
        );
        assert!(
            boxes[0].rect.iou(&button) >= 0.9,
            "best box = {:?}, want the orange button {button:?}",
            boxes[0].rect
        );
    }

    /// Shape hints filter the colour blobs: a green circle and a green square
    /// are told apart, and an X is told from a filled square.
    #[test]
    fn look_shapes_circle_square_and_x() {
        let s = new_test_space();
        let mut img = look_image(900, 600);
        let circle_box = Rect::new(100, 100, 180, 180);
        fill_circle(&mut img, 140, 140, 40, LOOK_GREEN);
        let square_box = Rect::new(300, 100, 380, 180);
        fill(&mut img, square_box, LOOK_GREEN);
        let x_box = Rect::new(500, 100, 580, 180);
        fill_x(&mut img, x_box, 8, LOOK_RED);
        let red_square = Rect::new(500, 300, 580, 380);
        fill(&mut img, red_square, LOOK_RED);
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let px = Pixels::new(obs.clone(), "pixel.look");
        let area = Rect::new(0, 0, 900, 600);
        let ctx = Ctx::background();

        let round = find_looks(&ctx, &px, area, &hints_of("click the green round button"));
        assert!(
            round.len() == 1 && round[0].rect.iou(&circle_box) >= 0.9,
            "green round button = {round:?}, want only the circle {circle_box:?}"
        );
        assert_eq!(round[0].shape, "circle", "green round button shape");
        let sq = find_looks(&ctx, &px, area, &hints_of("click the green square"));
        assert!(
            sq.len() == 1 && sq[0].rect.iou(&square_box) >= 0.9,
            "green square = {sq:?}, want only the square {square_box:?}"
        );
        let x = find_looks(&ctx, &px, area, &hints_of("click the red X"));
        assert!(
            x.len() == 1 && x[0].rect.iou(&x_box) >= 0.85,
            "red X = {x:?}, want only the X {x_box:?}"
        );
        assert_eq!(x[0].shape, "x", "red X shape");
    }

    /// The look is scoped by its context: the page's content when a page is
    /// shown, the named window when the request names one, else the whole
    /// screen.
    #[test]
    fn look_scope_page_window_screen() {
        let ctx = Ctx::background();
        let s = new_test_space();
        let mut img = look_image(1920, 1080);
        let in_page = Rect::new(200, 300, 320, 380);
        let page = Rect::new(100, 200, 1000, 1000);
        let outside = Rect::new(1300, 300, 1420, 380);
        fill(&mut img, in_page, LOOK_BLUE);
        fill(&mut img, outside, LOOK_BLUE);
        let hints = hints_of("click the blue rectangle");
        let obs_pre = s.new_observation(
            Some(Arc::new(img.clone())),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let px = Pixels::new(obs_pre, "pixel.look");

        // Page scope: the page's content is the area; the blue box outside it
        // is not looked at (even when the whole screen scope finds both).
        let obs = s.new_observation(
            Some(Arc::new(img.clone())),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let mut page_ev = Evidence::new("web.page", "pixel.browser", 0.75, page);
        page_ev.at = obs.at;
        obs.add(page_ev);
        s.set_look_scope("page", "");
        let area = look_area(
            &ctx,
            &obs,
            Scope {
                space: Some(s.clone()),
                ..Default::default()
            },
        );
        let boxes = find_looks(&ctx, &px, area, &hints);
        assert!(
            boxes.len() == 1 && boxes[0].rect.iou(&in_page) >= 0.9,
            "page-scoped look = {boxes:?}, want only the box on the page {in_page:?}"
        );
        s.set_look_scope("screen", "");
        let area = look_area(
            &ctx,
            &obs,
            Scope {
                space: Some(s.clone()),
                ..Default::default()
            },
        );
        let boxes = find_looks(&ctx, &px, area, &hints);
        assert_eq!(
            boxes.len(),
            2,
            "screen-scoped look = {boxes:?}, want both blue boxes"
        );

        // Window scope: only the window the request named.
        let wins = r#"{"windows":[{"id":1,"title":"Terminal","class":"Xfce4-terminal","instance":"xfce4-terminal","x":100,"y":100,"width":800,"height":600,"type":"normal","active":true}]}"#;
        let mut wimg = look_image(1920, 1080);
        let in_win = Rect::new(200, 200, 320, 280);
        fill(&mut wimg, in_win, LOOK_BLUE);
        fill(&mut wimg, Rect::new(1300, 200, 1420, 280), LOOK_BLUE);
        let wobs = s.new_observation(
            Some(Arc::new(wimg)),
            wins,
            Point::default(),
            false,
            Duration::ZERO,
        );
        let wpx = Pixels::new(wobs.clone(), "pixel.look");
        s.set_look_scope("window", "terminal");
        let area = look_area(
            &ctx,
            &wobs,
            Scope {
                space: Some(s.clone()),
                ..Default::default()
            },
        );
        let boxes = find_looks(&ctx, &wpx, area, &hints);
        assert!(
            boxes.len() == 1 && boxes[0].rect.iou(&in_win) >= 0.9,
            "window-scoped look = {boxes:?}, want only the box in the window {in_win:?}"
        );
        s.set_look_scope("", "");
    }

    /// "show me where you see the yellow circle": the described look is found
    /// and its box reported (the highlight box marks it on the screen).
    #[test]
    fn show_described_look_finds_the_yellow_circle() {
        let s = new_test_space();
        let mut img = look_image(1920, 1080);
        let circle = Rect::new(1200, 500, 1280, 580);
        fill_circle(&mut img, 1240, 540, 40, LOOK_YELLOW);
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let hints = hints_of("show me where you see the yellow circle");
        s.set_visual_hints(Some(hints.clone()));
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "show1".into(),
            ..Default::default()
        });
        let (rect, what) = r.look_on_screen(&Ctx::background(), &obs, &hints);
        assert!(
            rect.iou(&circle) >= 0.9,
            "look_on_screen = {rect:?} ({what}), want the yellow circle {circle:?}"
        );
        assert!(
            what.contains("circle") && what.contains("yellow"),
            "described = {what:?}, want the yellow circle"
        );
        s.set_visual_hints(None);
    }

    /// A described look resolves to the thing it describes in any context: a
    /// page element when a browser page is shown, a clickable thing of the
    /// window when a window is named, else the desktop's — with the colour,
    /// shape, size and scope as params.
    #[test]
    fn look_resolution_described_looks() {
        let g = seed_graph();
        let page = ResolveContext {
            site: "example.com".into(),
            ..Default::default()
        };
        let screen = ResolveContext::default();
        let cases: Vec<(&str, &ResolveContext, &str, &str, Vec<(&str, &str)>)> = vec![
            (
                "click the little blue rectangle",
                &screen,
                "desktop.button",
                "act.click",
                vec![
                    ("color", "blue"),
                    ("shape", "rectangle"),
                    ("size", "small"),
                    ("scope", "screen"),
                ],
            ),
            (
                "click the little blue rectangle",
                &page,
                "web.page.button",
                "act.click",
                vec![
                    ("color", "blue"),
                    ("shape", "rectangle"),
                    ("size", "small"),
                    ("scope", "page"),
                ],
            ),
            (
                "press the orange button",
                &screen,
                "desktop.button",
                "act.click",
                vec![("color", "orange"), ("kind", "button"), ("scope", "screen")],
            ),
            (
                "click the green round button",
                &screen,
                "desktop.actionable",
                "act.click",
                vec![("color", "green"), ("shape", "circle"), ("scope", "screen")],
            ),
            (
                "click the green round button",
                &page,
                "web.page.element",
                "act.click",
                vec![("color", "green"), ("shape", "circle"), ("scope", "page")],
            ),
            (
                "click the small yellow icon",
                &screen,
                "desktop.icon",
                "act.click",
                vec![
                    ("color", "yellow"),
                    ("kind", "icon"),
                    ("size", "small"),
                    ("scope", "screen"),
                ],
            ),
            (
                "click the red X",
                &screen,
                "desktop.actionable",
                "act.click",
                vec![("color", "red"), ("shape", "x"), ("scope", "screen")],
            ),
            (
                "open the blue square",
                &screen,
                "desktop.button",
                "act.open",
                vec![("color", "blue"), ("shape", "square"), ("scope", "screen")],
            ),
            (
                "click the blue button in the terminal window",
                &screen,
                "desktop.button",
                "act.click",
                vec![
                    ("color", "blue"),
                    ("kind", "button"),
                    ("scope", "window"),
                    ("window", "terminal"),
                ],
            ),
        ];
        for (text, rc, concept, action, params) in &cases {
            let Some(res) = resolve_local_ctx(&g, text, rc) else {
                panic!("{text:?} -> nil");
            };
            assert_eq!(
                (res.concept_id.as_str(), res.action_id.as_str()),
                (*concept, *action),
                "{text:?}"
            );
            for (k, want) in params {
                let got = res.params.get(*k).and_then(|v| v.as_str()).unwrap_or("");
                assert_eq!(got, *want, "{text:?} param {k} (params {:?})", res.params);
            }
            assert_eq!(res.act_on, *concept, "{text:?} actOn");
        }
        // "show me where you see the yellow circle" is a show question about
        // the described look.
        let res = resolve_local_ctx(&g, "show me where you see the yellow circle", &screen)
            .expect("show question");
        let q = res.question.as_ref().expect("question");
        assert_eq!(q.kind, "show", "show question = {res:?}");
        assert_eq!(
            res.params
                .get("color")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            "yellow"
        );
        assert_eq!(
            res.params
                .get("shape")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            "circle"
        );
        // A colour that is only a property value, a named program and a bare
        // key are not described looks.
        for (text, concept) in [
            ("change the background to blue", "background"),
            ("click the orange calculator", "app.calculator"),
            ("press x", "desktop.button-op-multiply"),
            ("open terminal", "desktop.terminal"),
        ] {
            let r = resolve_local(&g, text);
            let Some(r) = r else {
                panic!("{text:?} -> nil, want {concept}");
            };
            assert_eq!(r.concept_id, concept, "{text:?} -> {r:?}");
            assert!(
                !r.params.contains_key("look"),
                "{text:?} was taken for a described look: {:?}",
                r.params
            );
        }
    }

    // ---- the runner clicks the described look (Go: look_test.go) -----------

    /// What a click on a thing does: the screen changes (a panel opens, a
    /// page reloads its content) — a large area, as a dialog or a page is
    /// (Go's `changedCopy` in look_test.go).
    fn changed_copy(img: &Frame) -> Frame {
        let mut cp = img.clone();
        fill(&mut cp, Rect::new(0, 300, 1920, 1080), [240, 240, 240, 255]);
        cp
    }

    /// Runs a described-look request on a synthetic before/after screen,
    /// where acting changes the screen (Go's `runLookRequest`).
    fn run_look_request(
        request: &str,
        before: Frame,
        after: Frame,
        windows: &str,
    ) -> (Arc<FakeActuator>, Arc<FakeReporter>, Runner) {
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(before), Arc::new(after)]);
        act.set_advance({
            let src = src.clone();
            move || src.advance()
        });
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> = {
            let windows = windows.to_string();
            Arc::new(move |_ctx: &Ctx| Ok(windows.clone()))
        };
        let mut r = Runner::new(RunnerDeps {
            space: Some(s),
            task_id: "look1".to_string(),
            request: request.to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(10),
            ..Default::default()
        });
        if let Err(err) = r.run(&Ctx::background()) {
            panic!("{request:?}: {err}");
        }
        (act, rep, r)
    }

    /// "click the little blue rectangle": the engine clicks the small blue
    /// rectangle, not the big one beside it, and waits for the screen to
    /// change.
    #[test]
    fn runner_clicks_the_little_blue_rectangle() {
        let mut before = look_image(1920, 1080);
        let big = Rect::new(80, 80, 480, 300);
        let small = Rect::new(1000, 700, 1070, 732);
        fill(&mut before, big, LOOK_BLUE);
        fill(&mut before, small, LOOK_BLUE);
        let (act, rep, r) =
            run_look_request("click the little blue rectangle", before.clone(), changed_copy(&before), "");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed",
            rep.status(),
            rep.message()
        );
        let clicks = act.clicks();
        assert_eq!(clicks.len(), 1, "clicks = {clicks:?}, want one click");
        let (cx, cy) = clicks[0];
        assert!(
            small.contains_point(cx, cy),
            "clicked ({cx},{cy}), want the little blue rectangle {small:?}"
        );
        let ep = r.episode();
        let target = ep.target.as_ref();
        assert!(
            matches!(
                target.and_then(|t| t.params.get("look")),
                Some(serde_json::Value::Bool(true))
            ),
            "target = {target:?}, want the described look"
        );
    }

    /// "click the green round button": the circle is clicked, not the square.
    #[test]
    fn runner_clicks_the_green_round_button() {
        let mut before = look_image(1920, 1080);
        let circle = Rect::new(500, 300, 580, 380);
        fill_circle(&mut before, 540, 340, 40, LOOK_GREEN);
        let square = Rect::new(900, 300, 980, 380);
        fill(&mut before, square, LOOK_GREEN);
        let (act, rep, _r) =
            run_look_request("click the green round button", before.clone(), changed_copy(&before), "");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed",
            rep.status(),
            rep.message()
        );
        let clicks = act.clicks();
        assert_eq!(clicks.len(), 1, "clicks = {clicks:?}, want one click");
        let (cx, cy) = clicks[0];
        assert!(
            !(cx < circle.x0 - 4 || cx > circle.x1 + 4 || cy < circle.y0 - 4 || cy > circle.y1 + 4),
            "clicked ({cx},{cy}), want the green circle {circle:?} (not the square {square:?})"
        );
    }

    /// "click the red X": the X is clicked, not the filled red square.
    #[test]
    fn runner_clicks_the_red_x() {
        let mut before = look_image(1920, 1080);
        let x_box = Rect::new(800, 400, 880, 480);
        fill_x(&mut before, x_box, 8, LOOK_RED);
        fill(&mut before, Rect::new(200, 400, 280, 480), LOOK_RED);
        let (act, rep, _r) =
            run_look_request("click the red X", before.clone(), changed_copy(&before), "");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {} ({}), want completed",
            rep.status(),
            rep.message()
        );
        let clicks = act.clicks();
        assert_eq!(clicks.len(), 1, "clicks = {clicks:?}, want one click");
        let (cx, cy) = clicks[0];
        assert!(
            !(cx < x_box.x0 || cx > x_box.x1 || cy < x_box.y0 || cy > x_box.y1),
            "clicked ({cx},{cy}), want the red X {x_box:?}"
        );
    }
}
