//! Port of `backend/internal/execution-engine/concept-space/v1/visual_hints.go`.
//!
//! Visual hints are approximate visual qualities the user described of a
//! thing on screen ("the file system icon, it looks like a little blue
//! rectangle"). They feed the generic visual prober (`pixel.synth`) and
//! gently re-rank the evidence of the other probers: a hint can order
//! candidates and shift a confidence, never propose a thing that is not
//! there.

use crate::*;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, LazyLock};
use th_core::{Rect, Rgb};

/// VisualHints are approximate visual qualities the user described of a
/// thing on screen. They are hints of a family, never exact requirements:
/// "blue" is any shade of blue, "rectangle" may be a rounded square, "little"
/// only says a plausible small size. Every hint is therefore treated as
/// approximate (`approx` is always true for what a person describes); the
/// qualifiers ("looks like", "something like", "roughly") lower the
/// confidence further and widen the tolerance.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VisualHints {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shapes: Vec<VisualShapeHint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colors: Vec<VisualColorHint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sizes: Vec<VisualSizeHint>,
    /// left | right | top | bottom | center | top-left | ...
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub region: String,
    /// desktop | panel | window
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub container: String,
    /// button | icon: what kind of thing the description named
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// descriptions are approximations by nature
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approx: bool,
    /// the user said "looks like", "something like", "roughly"
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub qualified: bool,
    /// the phrase the hints were read from
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub words: String,
}

/// VisualShapeHint is an approximate shape ("rectangle", "circle", ...).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VisualShapeHint {
    pub shape: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub word: String,
    pub conf: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approx: bool,
}

/// VisualColorHint is an approximate color: a family ("blue") that any shade
/// of the family satisfies, optionally qualified ("light blue", "dark blue").
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VisualColorHint {
    pub family: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub modifier: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub word: String,
    #[serde(default, skip_serializing_if = "representative_is_zero")]
    pub representative: [i64; 3],
    pub conf: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approx: bool,
}

fn representative_is_zero(r: &[i64; 3]) -> bool {
    r.iter().all(|v| *v == 0)
}

/// VisualSizeHint is an approximate size ("small", "large", "wide", "thin").
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VisualSizeHint {
    pub size: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub word: String,
    pub conf: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approx: bool,
}

impl VisualHints {
    /// Empty reports whether there is nothing to go on.
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
            && self.colors.is_empty()
            && self.sizes.is_empty()
            && self.region.is_empty()
            && self.container.is_empty()
    }

    /// Summary is a short human-readable form of the hints ("approximate:
    /// small blue rectangle, on the desktop").
    pub fn summary(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        let mut parts: Vec<&str> = Vec::new();
        for s in &self.sizes {
            parts.push(&s.size);
        }
        for c in &self.colors {
            parts.push(&c.word);
        }
        for s in &self.shapes {
            parts.push(&s.shape);
        }
        if !self.kind.is_empty() {
            parts.push(&self.kind);
        }
        let mut desc = parts.join(" ");
        if desc.is_empty() {
            desc = "appearance".to_string();
        }
        if self.qualified || self.approx {
            desc = format!("approximate {desc}");
        }
        if !self.region.is_empty() {
            desc += &format!(" in the {}", self.region);
        }
        if !self.container.is_empty() {
            desc += &format!(" of the {}", self.container);
        }
        desc
    }
}

// ---- parsing -------------------------------------------------------------------

static RE_APPROX_CUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)\b(?:looks?\s+like|something\s+like|kind\s+of|kinda|sort\s+of|sorta|approximately|approx\.?|roughly|more\s+or\s+less|similar\s+to|seems?\s+like|appears?\s+(?:like|to\s+be)|resembles?|maybe|perhaps|probably|around|about)\b"#,
    )
    .expect("static regex")
});
static RE_SHAPE_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(rectangle|rectangular|rect|box|square|circle|circular|round|oval|ellipse|triangle|triangular|line|bar|strip|dot|diamond)\b")
        .expect("static regex")
});
static RE_COLOR_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[^a-z])((?:light|pale|dark|deep|bright|vivid|neon|pastel|faded|dim|sky|navy|royal|hot|cool|warm)[\s-]+)?(blue|red|green|yellow|orange|purple|violet|pink|magenta|cyan|teal|turquoise|brown|black|white|gr[ae]y|silver|gold|beige|maroon|lime|aqua|indigo)(?:$|[^a-z])",
    )
    .expect("static regex")
});
static RE_SIZE_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(little|tiny|mini|small|medium|normal|big|large|huge|giant|enormous|wide|broad|narrow|slim|tall|short|thin|long)\b")
        .expect("static regex")
});
static RE_KIND_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(button|btn|icon)\b").expect("static regex"));
static RE_X_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(x|cross)\b").expect("static regex"));
static RE_CONTAINER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:on|in|at)\s+(?:the\s+|my\s+)?(taskbar|task\s*bar|panel|dock|system\s+tray|systray|desktop|home\s+screen|wallpaper|window|browser|tab|menu)\b|\b(taskbar|task\s*bar|system\s+tray|systray|home\s+screen|wallpaper)\b",
    )
    .expect("static regex")
});

/// shapeFamily folds a shape word onto the family it names.
fn shape_family(word: &str) -> &str {
    match word {
        "rectangle" | "rectangular" | "rect" | "box" | "bar" | "strip" => "rectangle",
        "square" => "square",
        "circle" | "circular" | "round" | "oval" | "ellipse" | "dot" => "circle",
        "triangle" | "triangular" => "triangle",
        "line" => "line",
        "diamond" => "diamond",
        _ => "",
    }
}

/// sizeFamily folds a size word onto the family it names.
fn size_family(word: &str) -> &str {
    match word {
        "little" | "tiny" | "mini" | "small" => "small",
        "medium" | "normal" => "medium",
        "big" | "large" | "huge" | "giant" | "enormous" => "large",
        "wide" | "broad" | "long" => "wide",
        "narrow" | "slim" => "narrow",
        "tall" | "short" => "tall",
        "thin" => "thin",
        _ => "",
    }
}

/// colorFamilyOfWord folds a colour word onto the family it names.
fn color_family_of_word(word: &str) -> &str {
    match word {
        "blue" | "sky" | "navy" | "royal" => "blue",
        "red" | "maroon" | "hot" => "red",
        "green" | "lime" => "green",
        "yellow" | "gold" => "yellow",
        "orange" => "orange",
        "purple" | "violet" | "indigo" => "purple",
        "pink" | "magenta" => "pink",
        "cyan" | "teal" | "turquoise" | "aqua" => "cyan",
        "brown" | "beige" => "brown",
        "black" => "black",
        "white" => "white",
        "gray" | "grey" | "silver" => "gray",
        _ => "",
    }
}

/// modifierFamily folds a qualifier ("pale", "deep") onto light/dark/bright.
fn modifier_family(word: &str) -> &str {
    match word {
        "light" | "pale" | "pastel" | "sky" | "faded" => "light",
        "dark" | "deep" | "dim" | "navy" => "dark",
        "bright" | "vivid" | "neon" | "hot" => "bright",
        _ => "",
    }
}

/// parseVisualHints reads the appearance a message describes: shape, color
/// family, approximate size, where it is and in what container. It returns
/// `None` when the message describes no appearance.
pub fn parse_visual_hints(text: &str) -> Option<VisualHints> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let low = t.to_lowercase();
    let mut h = VisualHints { approx: true, qualified: RE_APPROX_CUE.is_match(&low), words: t.to_string(), ..Default::default() };
    let mut seen_shape = std::collections::HashSet::new();
    for m in RE_SHAPE_WORD.captures_iter(&low) {
        let word = m.get(1).map_or("", |g| g.as_str()).to_lowercase();
        let shape = shape_family(&word);
        if shape.is_empty() || seen_shape.contains(shape) {
            continue;
        }
        seen_shape.insert(shape.to_string());
        let conf = if h.qualified { 0.55 } else { 0.65 };
        h.shapes.push(VisualShapeHint { shape: shape.to_string(), word, conf, approx: true });
    }
    let mut seen_color = std::collections::HashSet::new();
    for m in RE_COLOR_WORD.captures_iter(&low) {
        let mut modifier = m.get(1).map_or("", |g| g.as_str()).trim().to_lowercase();
        let base = m.get(2).map_or("", |g| g.as_str()).to_lowercase();
        let fam = color_family_of_word(&base);
        if fam.is_empty() {
            continue;
        }
        if !modifier.is_empty() {
            modifier = modifier_family(&modifier).to_string();
        }
        let key = format!("{fam}|{modifier}");
        if seen_color.contains(&key) {
            continue;
        }
        seen_color.insert(key);
        let word = if modifier.is_empty() { base.clone() } else { format!("{modifier} {base}") };
        let conf = if h.qualified { 0.65 } else { 0.8 };
        let spec = color_family_spec(fam);
        h.colors.push(VisualColorHint {
            family: fam.to_string(),
            modifier,
            word,
            representative: [spec.rep.r as i64, spec.rep.g as i64, spec.rep.b as i64],
            conf,
            approx: true,
        });
    }
    // "the red X", "the red cross": an X is a shape only when the thing is
    // described by its colour too (a bare "x" is the letter key or the
    // multiply button, not a shape).
    if !h.colors.is_empty() {
        for m in RE_X_WORD.captures_iter(&low) {
            let word = m.get(1).map_or("", |g| g.as_str()).to_lowercase();
            if (word == "x" || word == "cross") && !seen_shape.contains("x") {
                seen_shape.insert("x".to_string());
                h.shapes.push(VisualShapeHint { shape: "x".to_string(), word, conf: 0.65, approx: true });
            }
        }
    }
    // What kind of thing it is ("the orange button", "small yellow icon").
    for m in RE_KIND_WORD.captures_iter(&low) {
        let mut word = m.get(1).map_or("", |g| g.as_str()).to_lowercase();
        if word == "btn" {
            word = "button".to_string();
        }
        if h.kind.is_empty() {
            h.kind = word;
        }
    }
    let mut seen_size = std::collections::HashSet::new();
    for m in RE_SIZE_WORD.captures_iter(&low) {
        let word = m.get(1).map_or("", |g| g.as_str()).to_lowercase();
        let sz = size_family(&word);
        if sz.is_empty() || seen_size.contains(sz) {
            continue;
        }
        seen_size.insert(sz.to_string());
        h.sizes.push(VisualSizeHint { size: sz.to_string(), word, conf: 0.6, approx: true });
    }
    h.region = visual_region_in_text(&low);
    if let Some(m) = RE_CONTAINER.captures(&low) {
        let mut word = m.get(1).map_or("", |g| g.as_str()).to_string();
        if word.is_empty() {
            word = m.get(2).map_or("", |g| g.as_str()).to_string();
        }
        h.container = match word.to_lowercase().as_str() {
            "taskbar" | "task bar" | "panel" | "dock" | "system tray" | "systray" => "panel",
            "desktop" | "home screen" | "wallpaper" => "desktop",
            _ => "window",
        }
        .to_string();
    }
    if h.is_empty() {
        return None;
    }
    Some(h)
}

/// reRegionPlace names where a thing is with a preposition ("on the top left
/// corner", "at the left side"): the same corner and side words the
/// resolver understands.
static RE_REGION_PLACE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:on|at|in)\s+(?:the\s+)?(top[\s-]?left|top[\s-]?right|bottom[\s-]?left|bottom[\s-]?right|upper[\s-]?left|upper[\s-]?right|lower[\s-]?left|lower[\s-]?right|left|right|top|bottom|middle|center)(?:\s+(?:side|corner|part|edge|half))?\b",
    )
    .expect("static regex")
});

/// visualRegionInText names where the user said the thing is ("the icon on
/// the desktop at the top left"): the place has to be said with a
/// preposition ("to the top-left" is a destination, not where the thing is).
pub fn visual_region_in_text(low: &str) -> String {
    if let Some(m) = RE_REGION_PLACE.captures(low) {
        let place = m.get(1).map_or("", |g| g.as_str()).to_lowercase();
        let place = place.replace(' ', "-").replace('_', "-").replace("upper", "top").replace("lower", "bottom");
        return match place.as_str() {
            "middle" | "center" => "center",
            "top-left" | "left-top" => "top-left",
            "top-right" | "right-top" => "top-right",
            "bottom-left" | "left-bottom" => "bottom-left",
            "bottom-right" | "right-bottom" => "bottom-right",
            _ => &place,
        }
        .to_string();
    }
    if low.contains("left side") {
        return "left".to_string();
    }
    if low.contains("right side") {
        return "right".to_string();
    }
    if low.contains("centered") || low.contains("centred") {
        return "center".to_string();
    }
    String::new()
}

// ---- colors --------------------------------------------------------------------

/// colorSpec is a colour family: the hue range (degrees; `h0 > h1` wraps
/// around 360), the saturation and value floors, or — for an achromatic
/// family — the value range and the maximum saturation, and a representative
/// colour.
#[derive(Clone, Copy, Debug)]
pub struct ColorSpec {
    pub family: &'static str,
    /// hue range in degrees; h0 > h1 wraps around 360
    pub h0: f64,
    pub h1: f64,
    pub s_min: f64,
    pub v_min: f64,
    /// 0 = no upper bound
    pub v_max: f64,
    pub achromatic: bool,
    /// achromatic: value range and max saturation
    pub a_v_min: f64,
    pub a_v_max: f64,
    pub a_s_max: f64,
    pub rep: Rgb,
}

const fn spec(family: &'static str, h0: f64, h1: f64, s_min: f64, v_min: f64, rep: (u8, u8, u8)) -> ColorSpec {
    ColorSpec { family, h0, h1, s_min, v_min, v_max: 0.0, achromatic: false, a_v_min: 0.0, a_v_max: 0.0, a_s_max: 0.0, rep: Rgb::new(rep.0, rep.1, rep.2) }
}

const fn aspec(family: &'static str, a_v_min: f64, a_v_max: f64, a_s_max: f64, rep: (u8, u8, u8)) -> ColorSpec {
    ColorSpec { family, h0: 0.0, h1: 0.0, s_min: 0.0, v_min: 0.0, v_max: 0.0, achromatic: true, a_v_min, a_v_max, a_s_max, rep: Rgb::new(rep.0, rep.1, rep.2) }
}

/// colorSpecs are the colour families a hint names, in a fixed order so
/// the nearest family of a pixel is read deterministically.
pub static COLOR_SPECS: &[ColorSpec] = &[
    spec("red", 340.0, 16.0, 0.30, 0.22, (220, 45, 45)),
    spec("orange", 16.0, 44.0, 0.35, 0.35, (240, 140, 30)),
    spec("yellow", 44.0, 68.0, 0.30, 0.45, (240, 220, 50)),
    spec("green", 78.0, 160.0, 0.22, 0.18, (60, 180, 70)),
    spec("cyan", 160.0, 198.0, 0.18, 0.25, (40, 190, 200)),
    spec("blue", 200.0, 258.0, 0.16, 0.12, (50, 110, 220)),
    spec("purple", 258.0, 300.0, 0.18, 0.18, (150, 70, 200)),
    spec("pink", 300.0, 342.0, 0.18, 0.28, (240, 130, 190)),
    ColorSpec { v_max: 0.68, ..spec("brown", 12.0, 44.0, 0.25, 0.14, (140, 90, 50)) },
    aspec("black", 0.0, 0.22, 0.45, (15, 15, 15)),
    aspec("white", 0.82, 1.0, 0.16, (245, 245, 245)),
    aspec("gray", 0.22, 0.82, 0.16, (128, 128, 128)),
];

/// colorFamilySpec is the spec of a colour family (gray when unknown).
pub fn color_family_spec(family: &str) -> ColorSpec {
    for s in COLOR_SPECS {
        if s.family == family {
            return *s;
        }
    }
    color_family_spec("gray")
}

/// rgbToHSV converts a color to hue (degrees 0..360), saturation and value
/// (0..1).
pub fn rgb_to_hsv(c: Rgb) -> (f64, f64, f64) {
    let (r, g, b) = (f64::from(c.r) / 255.0, f64::from(c.g) / 255.0, f64::from(c.b) / 255.0);
    let mx = r.max(g.max(b));
    let mn = r.min(g.min(b));
    let v = mx;
    let mut s = 0.0;
    if mx > 0.0 {
        s = (mx - mn) / mx;
    }
    if mx == mn {
        return (0.0, s, v);
    }
    let d = mx - mn;
    let mut h = if mx == r {
        (g - b) / d % 6.0
    } else if mx == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h *= 60.0;
    if h < 0.0 {
        h += 360.0;
    }
    (h, s, v)
}

impl VisualColorHint {
    /// matches reports whether a color is of the hinted family (any shade,
    /// with the modifier's preference when one was given) and how well it
    /// fits (0..1).
    pub fn matches(&self, c: Rgb) -> (bool, f64) {
        let spec = color_family_spec(&self.family);
        let (hue, sat, val) = rgb_to_hsv(c);
        if spec.achromatic {
            if val < spec.a_v_min - spec_slack(spec.a_v_min, self.approx)
                || val > spec.a_v_max + spec_slack(1.0 - spec.a_v_max, self.approx)
                || sat > spec.a_s_max + 0.05
            {
                return (false, 0.0);
            }
            let mut score = 0.75;
            if self.modifier == "dark" && val <= 0.35 {
                score += 0.2;
            }
            if self.modifier == "light" && val >= 0.65 {
                score += 0.2;
            }
            return (true, clamp01(score));
        }
        let slack = if self.approx { 14.0 } else { 8.0 };
        if !hue_in_range(hue, spec.h0, spec.h1, slack) {
            return (false, 0.0);
        }
        // A family covers every shade: light and dark, muted and vivid.
        if sat < spec.s_min * 0.5 || val < spec.v_min * 0.5 || (spec.v_max > 0.0 && val > spec.v_max * 1.15) {
            return (false, 0.0);
        }
        let mut score = 0.7;
        let (center, half) = hue_center(spec.h0, spec.h1);
        let d = angle_distance(hue, center);
        if half > 0.0 {
            score += 0.2 * (1.0 - clamp01(d / (half + slack)));
        } else {
            score += 0.2;
        }
        match self.modifier.as_str() {
            "light" => {
                if val >= 0.62 {
                    score += 0.15;
                } else if val < 0.45 {
                    score -= 0.15;
                }
            }
            "dark" => {
                if val <= 0.62 {
                    score += 0.15;
                } else if val > 0.8 {
                    score -= 0.15;
                }
            }
            "bright" => {
                if sat >= 0.55 {
                    score += 0.15;
                } else if sat < 0.3 {
                    score -= 0.15;
                }
            }
            _ => {}
        }
        (true, clamp01(score))
    }
}

fn spec_slack(_x: f64, approx: bool) -> f64 {
    if approx {
        0.12
    } else {
        0.05
    }
}

fn hue_in_range(h: f64, h0: f64, h1: f64, slack: f64) -> bool {
    if h0 <= h1 {
        return h >= h0 - slack && h <= h1 + slack;
    }
    // Wraps around 360 (red).
    h >= h0 - slack || h <= h1 + slack
}

fn hue_center(h0: f64, h1: f64) -> (f64, f64) {
    if h0 <= h1 {
        return ((h0 + h1) / 2.0, (h1 - h0) / 2.0);
    }
    let span = (360.0 - h0) + h1;
    ((h0 + span / 2.0) % 360.0, span / 2.0)
}

fn angle_distance(a: f64, b: f64) -> f64 {
    let mut d = (a - b).abs();
    if d > 180.0 {
        d = 360.0 - d;
    }
    d
}

/// nearestColorFamily names the color family a pixel belongs to ("" when it
/// is too neutral to name).
pub fn nearest_color_family(c: Rgb) -> String {
    let mut best = String::new();
    let mut best_score = 0.0;
    for s in COLOR_SPECS {
        let (ok, score) = VisualColorHint { family: s.family.to_string(), approx: true, ..Default::default() }.matches(c);
        if ok && score > best_score {
            best = s.family.to_string();
            best_score = score;
        }
    }
    best
}

// ---- scoring a rectangle against the hints ------------------------------------

/// HintResult is how a rectangle fits the user's visual hints.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HintResult {
    /// how much the rectangle's confidence moves
    pub adjustment: f64,
    /// fit of the rectangle to the hints (0..1, 0.5 = neutral)
    pub score: f64,
    pub notes: Vec<String>,
}

/// hintScoreRect measures a candidate rectangle against the user's visual
/// hints: the share of its pixels in the hinted color family (any shade),
/// its aspect and corner fill for the hinted shape, and its size. The
/// adjustment is a soft prior: matching raises confidence, contradicting
/// lowers it only a little (the user's description is an approximation, not
/// a requirement).
pub fn hint_score_rect(obs: &Observation, px: &Pixels, rect: Rect, hints: Option<&VisualHints>) -> HintResult {
    let mut res = HintResult { score: 0.5, ..Default::default() };
    let hints = match hints {
        Some(h) if !h.is_empty() => h,
        _ => return res,
    };
    let (obs_w, obs_h) = (obs.w as i32, obs.h as i32);
    let rect = rect.clamp(obs_w, obs_h);
    if rect.w() < 4 || rect.h() < 4 {
        return res;
    }
    const COLS: i32 = 5;
    const ROWS: i32 = 4;
    let mut samples: Vec<Rgb> = Vec::with_capacity((COLS * ROWS) as usize);
    for gy in 0..ROWS {
        let y = rect.y0 + (gy * 2 + 1) * rect.h() / (ROWS * 2);
        for gx in 0..COLS {
            let x = rect.x0 + (gx * 2 + 1) * rect.w() / (COLS * 2);
            samples.push(px.at(x, y));
        }
    }
    // The mode color is the background of the rectangle (the desktop, the
    // panel, the window around the thing); the rest is the thing itself.
    let mut mode = samples[0];
    let mut mode_count = -1;
    for a in &samples {
        let mut cnt = 0;
        for b in &samples {
            if similar(*a, *b, 36) {
                cnt += 1;
            }
        }
        if cnt > mode_count {
            mode_count = cnt;
            mode = *a;
        }
    }
    let mut fg: Vec<Rgb> = Vec::new();
    for c in &samples {
        if !similar(*c, mode, 36) {
            fg.push(*c);
        }
    }
    let pend = |amount: f64, approx: bool| if approx { -amount * 0.5 } else { -amount };
    // Colors: any of the hinted families present is a match. A hint with a
    // modifier prefers the matching shade but still accepts the family.
    if !hints.colors.is_empty() && !samples.is_empty() {
        let mut matched_any = false;
        let mut best_share = 0.0;
        let mut matched_word = String::new();
        for hc in &hints.colors {
            let mut all = 0;
            let mut fgn = 0;
            for c in &samples {
                if hc.matches(*c).0 {
                    all += 1;
                }
            }
            for c in &fg {
                if hc.matches(*c).0 {
                    fgn += 1;
                }
            }
            let share_all = all as f64 / samples.len() as f64;
            let mut share_fg = 0.0;
            if fg.len() >= 2 {
                share_fg = fgn as f64 / fg.len() as f64;
            }
            // The family is what has to be there: "light blue" is still
            // satisfied by blue — the modifier prefers a shade in the score.
            let is_match = share_all >= 0.18 || share_fg >= 0.42;
            if is_match {
                matched_any = true;
                if share_all > best_share {
                    best_share = share_all;
                }
                if share_fg > best_share {
                    best_share = share_fg;
                }
                matched_word = hc.word.clone();
            }
        }
        if matched_any {
            res.adjustment += 0.08 + 0.12 * best_share;
            res.notes.push(format!("color {matched_word} present"));
        } else {
            // Color is the strongest hint a person gives: a contradicted color
            // outweighs the generic shape and size fit (and "looks like" only
            // softens the contradiction a little).
            let pen = if hints.qualified { 0.09 } else { 0.12 };
            res.adjustment -= pen;
            res.notes.push(format!("color {} not seen", hints.colors[0].word));
        }
    }
    let (w, h) = (rect.w(), rect.h());
    let aspect = w as f64 / 1.max(h) as f64;
    for sh in &hints.shapes {
        let approx = hints.approx || sh.approx;
        match sh.shape.as_str() {
            "rectangle" => {
                if (0.3..=3.3).contains(&aspect) {
                    res.adjustment += 0.02;
                    res.notes.push("rectangle-shaped".to_string());
                } else {
                    res.adjustment += pend(0.05, approx);
                }
            }
            "square" => {
                if (0.75..=1.35).contains(&aspect) {
                    res.adjustment += 0.03;
                    res.notes.push("square-shaped".to_string());
                } else {
                    res.adjustment += pend(0.04, approx);
                }
            }
            "circle" => {
                if corner_filled(obs, px, rect, mode) < 0.35 && fg.len() >= 3 {
                    res.adjustment += 0.05;
                    res.notes.push("round shape (corners empty)".to_string());
                } else {
                    res.adjustment += pend(0.04, approx);
                }
            }
            "triangle" => {
                let top = band_fill(obs, px, rect, mode, 0, 20);
                let bottom = band_fill(obs, px, rect, mode, 80, 100);
                if bottom > top + 0.15 {
                    res.adjustment += 0.05;
                    res.notes.push("wider at the bottom like a triangle".to_string());
                } else {
                    res.adjustment += pend(0.04, approx);
                }
            }
            "line" => {
                if w.min(h) <= 16 || aspect >= 4.0 {
                    res.adjustment += 0.03;
                    res.notes.push("line-thin".to_string());
                } else {
                    res.adjustment += pend(0.04, approx);
                }
            }
            _ => {}
        }
    }
    let longest = w.max(h);
    for sz in &hints.sizes {
        let approx = hints.approx || sz.approx;
        match sz.size.as_str() {
            "small" => {
                if longest <= 96 {
                    res.adjustment += 0.02;
                    res.notes.push("small-sized".to_string());
                } else if longest >= 200 {
                    res.adjustment += pend(0.05, approx);
                }
            }
            "medium" => {
                if longest >= 40 && longest <= 220 {
                    res.adjustment += 0.03;
                }
            }
            "large" => {
                if longest >= 96 {
                    res.adjustment += 0.02;
                    res.notes.push("large-sized".to_string());
                } else if longest <= 40 {
                    res.adjustment += pend(0.05, approx);
                }
            }
            "wide" => {
                if aspect >= 1.4 {
                    res.adjustment += 0.04;
                } else {
                    res.adjustment += pend(0.03, approx);
                }
            }
            "tall" => {
                if aspect <= 0.72 {
                    res.adjustment += 0.04;
                } else {
                    res.adjustment += pend(0.03, approx);
                }
            }
            "thin" => {
                if w.min(h) <= 16 || aspect >= 4.0 {
                    res.adjustment += 0.04;
                } else {
                    res.adjustment += pend(0.03, approx);
                }
            }
            "narrow" => {
                if aspect <= 0.8 {
                    res.adjustment += 0.03;
                }
            }
            _ => {}
        }
    }
    if !hints.region.is_empty() {
        // The region orders candidates in the recognizer already; a rectangle
        // that is at the hinted side of the screen fits a little better.
        let (cx, cy) = rect.center();
        if region_fits(&hints.region, cx, cy, obs_w, obs_h) {
            res.adjustment += 0.03;
        }
    }
    if res.adjustment > 0.22 {
        res.adjustment = 0.22;
    }
    if res.adjustment < -0.18 {
        res.adjustment = -0.18;
    }
    res.score = clamp01(0.5 + res.adjustment * 2.0);
    res
}

/// cornerFilled is the share of the rectangle's corners that are not
/// background: a circle leaves its corners empty.
pub fn corner_filled(obs: &Observation, px: &Pixels, r: Rect, bg: Rgb) -> f64 {
    let (obs_w, obs_h) = (obs.w as i32, obs.h as i32);
    let pts = [
        (r.x0 + r.w() / 8, r.y0 + r.h() / 8),
        (r.x1 - 1 - r.w() / 8, r.y0 + r.h() / 8),
        (r.x0 + r.w() / 8, r.y1 - 1 - r.h() / 8),
        (r.x1 - 1 - r.w() / 8, r.y1 - 1 - r.h() / 8),
    ];
    let mut filled = 0;
    for p in pts {
        let x = (obs_w - 1).min(p.0.max(0));
        let y = (obs_h - 1).min(p.1.max(0));
        if !similar(px.at(x, y), bg, 36) {
            filled += 1;
        }
    }
    filled as f64 / pts.len() as f64
}

/// bandFill is the share of non-background pixels in a horizontal band of the
/// rectangle (from..to per cent of its height).
pub fn band_fill(obs: &Observation, px: &Pixels, r: Rect, bg: Rgb, from_pct: i32, to_pct: i32) -> f64 {
    let (obs_w, obs_h) = (obs.w as i32, obs.h as i32);
    let y0 = r.y0 + r.h() * from_pct / 100;
    let mut y1 = r.y0 + r.h() * to_pct / 100;
    if y1 <= y0 {
        y1 = y0 + 1;
    }
    let (mut total, mut ink) = (0, 0);
    let mut y = y0;
    while y < y1 && y < obs_h {
        for gx in 0..6 {
            let x = r.x0 + (2 * gx + 1) * r.w() / 12;
            if x < 0 || x >= obs_w || y < 0 {
                continue;
            }
            total += 1;
            if !similar(px.at(x, y), bg, 36) {
                ink += 1;
            }
        }
        y += 1.max((y1 - y0) / 3);
    }
    if total == 0 {
        return 0.0;
    }
    ink as f64 / total as f64
}

/// regionFits reports whether a point lies in the named region of a
/// `w` x `h` screen.
pub fn region_fits(region: &str, x: i32, y: i32, w: i32, h: i32) -> bool {
    let (cx, cy) = (w / 2, h / 2);
    match region {
        "left" => x < cx,
        "right" => x >= cx,
        "top" => y < cy,
        "bottom" => y >= cy,
        "center" | "middle" => abs64(x - cx) < w / 4 && abs64(y - cy) < h / 4,
        "top-left" => x < cx && y < cy,
        "top-right" => x >= cx && y < cy,
        "bottom-left" => x < cx && y >= cy,
        "bottom-right" => x >= cx && y >= cy,
        _ => false,
    }
}

/// hintsApplyToConcept reports whether visual hints should adjust the
/// confidence of evidence for a concept: text, digits and symbols are read
/// by their own probers and describe themselves; color concepts are the
/// answer of the color prober and must not be steered by a color hint.
pub fn hints_apply_to_concept(concept_id: &str) -> bool {
    if matches!(concept_id, "" | "desktop.label" | "desktop.cursor" | "background" | "desktop" | "display" | "screen" | "desktop.workspace" | "de.panel-clock") {
        return false;
    }
    for p in ["text.", "digit.", "number.", "symbol.", "letter.", "color.", "desktop.button-digit-", "desktop.number-pad", "desktop.display-area"] {
        if concept_id.starts_with(p) {
            return false;
        }
    }
    true
}

/// applyHintsToEvidence adjusts a piece of evidence by the task's visual hints
/// and records what the hints said in its details. It reports whether the
/// evidence was adjusted (so a prober that already did it is not adjusted
/// twice).
pub fn apply_hints_to_evidence(obs: &Observation, px: &Pixels, e: &mut Evidence, hints: Option<&VisualHints>) -> bool {
    let hints = match hints {
        Some(h) if !h.is_empty() => h,
        _ => return false,
    };
    if !hints_apply_to_concept(&e.concept_id) {
        return false;
    }
    if e.details.get("hintApplied").and_then(|v| v.as_bool()).unwrap_or(false) {
        return false;
    }
    let res = hint_score_rect(obs, px, e.rect, Some(hints));
    if res.notes.is_empty() && res.adjustment == 0.0 {
        return false;
    }
    e.conf = round(clamp(e.conf + res.adjustment, 0.05, 0.97), 2.0);
    e.details.insert("hintApplied".to_string(), serde_json::Value::Bool(true));
    e.details.insert("hintScore".to_string(), serde_json::Value::from(round(res.score, 2.0)));
    e.details.insert("hintNotes".to_string(), serde_json::Value::String(res.notes.join("; ")));
    e.details.insert("hintAdjust".to_string(), serde_json::Value::from(round(res.adjustment, 3.0)));
    true
}

/// applyHintsToHypothesis narrows a generic visual hypothesis by the user's
/// hints: the container and region it named, the shape and a plausible size.
/// It never makes the hypothesis stricter than the hints: each bound is one a
/// family of things satisfies.
pub fn apply_hints_to_hypothesis(h: &mut VisualHypothesis, hints: Option<&VisualHints>) {
    let hints = match hints {
        Some(h) if !h.is_empty() => h,
        _ => return,
    };
    match hints.container.as_str() {
        "panel" => {
            if h.container_id.is_empty() {
                h.container_id = C_PANEL.to_string();
            }
        }
        "window" => {
            if h.container_id.is_empty() {
                h.container_id = C_WINDOW.to_string();
            }
        }
        _ => {}
    }
    if h.region.is_empty() && !hints.region.is_empty() {
        h.region = match hints.region.as_str() {
            "top-left" | "bottom-left" | "left" => "left",
            "top-right" | "bottom-right" | "right" => "right",
            "top" => "top",
            "bottom" => "bottom",
            "center" | "middle" => "center",
            _ => "",
        }
        .to_string();
    }
    if h.shape.is_empty() && !hints.shapes.is_empty() {
        h.shape = hints.shapes[0].shape.clone();
    }
    for sz in &hints.sizes {
        match sz.size.as_str() {
            "small" => {
                if h.max_w > 128 {
                    h.max_w = 128;
                }
                if h.max_h > 128 {
                    h.max_h = 128;
                }
            }
            "large" => {
                if h.min_w < 64 {
                    h.min_w = 64;
                }
                if h.min_h < 64 {
                    h.min_h = 64;
                }
            }
            "wide" => {
                if h.min_w < 48 {
                    h.min_w = 48;
                }
            }
            "thin" => {
                if h.min_h < 6 {
                    h.min_h = 6;
                }
            }
            _ => {}
        }
    }
}

/// hintOrderBoxes sorts candidate boxes by how well they fit the hints (the
/// best first), keeping their order when there are no hints to tell them
/// apart.
pub fn hint_order_boxes(obs: &Observation, px: &Pixels, boxes: &[Rect], hints: Option<&VisualHints>) -> Vec<Rect> {
    let Some(hints) = hints.filter(|h| !h.is_empty()) else {
        return boxes.to_vec();
    };
    if boxes.len() < 2 {
        return boxes.to_vec();
    }
    let scores: Vec<f64> = boxes.iter().map(|b| hint_score_rect(obs, px, *b, Some(hints)).score).collect();
    let mut idx: Vec<usize> = (0..boxes.len()).collect();
    idx.sort_by(|&i, &j| scores[i].partial_cmp(&scores[j]).unwrap_or(std::cmp::Ordering::Equal).reverse());
    idx.iter().map(|&k| boxes[k]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use th_core::Frame;

    /// A black 240x160 screen with a blue rectangle and a red rectangle.
    fn test_hint_screen() -> Observation {
        let mut img = Frame::new(240, 160);
        for px in img.data.chunks_exact_mut(4) {
            px.copy_from_slice(&[0, 0, 0, 255]);
        }
        fn fill(img: &mut Frame, r: Rect, c: [u8; 4]) {
            for y in r.y0..r.y1 {
                for x in r.x0..r.x1 {
                    img.set(x, y, c);
                }
            }
        }
        fill(&mut img, Rect::new(40, 40, 100, 80), [50, 110, 220, 255]); // blue
        fill(&mut img, Rect::new(140, 40, 200, 80), [220, 45, 45, 255]); // red
        Observation::new(1, Some(Arc::new(img)), None)
    }

    fn rgb(r: u8, g: u8, b: u8) -> Rgb {
        Rgb::new(r, g, b)
    }

    fn hypothesis() -> VisualHypothesis {
        VisualHypothesis { concept_id: String::new(), container_id: String::new(), region: String::new(), shape: String::new(), pattern: String::new(), min_w: 12, max_w: 1600, min_h: 8, max_h: 1000, prior: 0.0 }
    }

    #[test]
    fn parse_visual_hints_cases() {
        let h = parse_visual_hints("click on the file system icon, it looks like little blue rectangle").expect("hints parsed");
        assert!(!h.is_empty());
        assert_eq!(h.shapes.len(), 1);
        assert_eq!(h.shapes[0].shape, "rectangle");
        assert_eq!(h.colors.len(), 1);
        assert_eq!(h.colors[0].family, "blue");
        assert_eq!(h.sizes.len(), 1);
        assert_eq!(h.sizes[0].size, "small");
        assert!(h.approx && h.qualified, "approx={} qualified={}", h.approx, h.qualified);
        let summary = h.summary();
        assert!(summary.contains("blue") && summary.contains("rectangle"), "summary = {summary:?}");

        let h = parse_visual_hints("the red circle on the left").expect("hints");
        assert!(h.colors.is_empty() || h.colors[0].family == "red");
        assert_eq!(h.shapes[0].shape, "circle");
        assert_eq!(h.region, "left");
        assert!(h.approx && !h.qualified, "a plain description is still approximate");

        let h = parse_visual_hints("a big dark blue square in the taskbar").expect("hints");
        assert_eq!(h.colors[0].family, "blue");
        assert_eq!(h.colors[0].modifier, "dark");
        assert_eq!(h.sizes[0].size, "large");
        assert_eq!(h.shapes[0].shape, "square");
        assert_eq!(h.container, "panel");

        // A destination is not where the thing is, and "the window" a target
        // is not a container.
        if let Some(h) = parse_visual_hints("move the window to the top-left corner") {
            assert!(h.region.is_empty() && h.container.is_empty(), "destination read as appearance: {h:?}");
        }
        assert!(parse_visual_hints("open terminal").is_none(), "a plain command has visual hints");
    }

    #[test]
    fn color_family_matching() {
        let blue = VisualColorHint { family: "blue".to_string(), approx: true, ..Default::default() };
        for c in [rgb(50, 110, 220), rgb(150, 200, 255), rgb(20, 40, 120), rgb(0, 170, 240)] {
            assert!(blue.matches(c).0, "blue family should match {c:?}");
        }
        for c in [rgb(220, 45, 45), rgb(60, 180, 70), rgb(240, 220, 50), rgb(245, 245, 245)] {
            assert!(!blue.matches(c).0, "blue family must not match {c:?}");
        }
        // Light and dark blues are the same family; the modifier only prefers a shade.
        let light_blue = VisualColorHint { family: "blue".to_string(), modifier: "light".to_string(), approx: true, ..Default::default() };
        assert!(light_blue.matches(rgb(150, 200, 255)).0, "light blue should match light blue");
        assert!(light_blue.matches(rgb(50, 110, 220)).0, "light blue hint must still accept blue");
        let white = VisualColorHint { family: "white".to_string(), approx: true, ..Default::default() };
        assert!(white.matches(rgb(245, 245, 245)).0, "white should match white");
        assert!(!white.matches(rgb(50, 110, 220)).0, "white must not match blue");
        let black = VisualColorHint { family: "black".to_string(), approx: true, ..Default::default() };
        assert!(black.matches(rgb(12, 12, 12)).0, "black should match black");
        assert_eq!(nearest_color_family(rgb(50, 110, 220)), "blue");
    }

    #[test]
    fn hint_score_rect_and_evidence_adjustment() {
        let obs = Arc::new(test_hint_screen());
        let px = Pixels::new(obs.clone(), "test");
        let blue_hints = parse_visual_hints("a little blue rectangle").unwrap();
        let red_hints = parse_visual_hints("a little red rectangle").unwrap();
        let blue_box = Rect::new(40, 40, 100, 80);
        let red_box = Rect::new(140, 40, 200, 80);

        let sb = hint_score_rect(&obs, &px, blue_box, Some(&blue_hints));
        let sr = hint_score_rect(&obs, &px, blue_box, Some(&red_hints));
        let rr = hint_score_rect(&obs, &px, red_box, Some(&red_hints));
        assert!(rr.adjustment > 0.0, "red box with red hint should gain: {rr:?}");
        assert!(sb.adjustment > 0.0, "blue box with blue hint should gain: {sb:?}");
        assert!(sr.adjustment < 0.0, "blue box with red hint should lose: {sr:?}");
        assert!(sr.adjustment >= -0.18, "hint penalty too harsh for an approximation: {}", sr.adjustment);
        // A hint orders and nudges; it never removes evidence.
        let mut ev = Evidence { concept_id: "desktop.icon".to_string(), conf: 0.7, rect: blue_box, ..Default::default() };
        assert!(apply_hints_to_evidence(&obs, &px, &mut ev, Some(&blue_hints)), "hints not applied");
        assert!(ev.conf > 0.7 && ev.details.get("hintApplied") == Some(&serde_json::Value::Bool(true)), "blue hint on blue icon: conf={} details={:?}", ev.conf, ev.details);
        let mut ev_red = Evidence { concept_id: "desktop.icon".to_string(), conf: 0.7, rect: blue_box, ..Default::default() };
        apply_hints_to_evidence(&obs, &px, &mut ev_red, Some(&red_hints));
        assert!(ev_red.conf < 0.7 && ev_red.conf >= 0.5, "red hint on blue icon should nudge down gently: conf={}", ev_red.conf);
        // A second call does not adjust twice.
        let before = ev.conf;
        assert!(!apply_hints_to_evidence(&obs, &px, &mut ev, Some(&blue_hints)), "hints applied twice (conf {before} -> {})", ev.conf);
        // Text and digit evidence are not steered by a color hint.
        let mut label = Evidence { concept_id: "desktop.label".to_string(), conf: 0.7, rect: blue_box, ..Default::default() };
        assert!(!apply_hints_to_evidence(&obs, &px, &mut label, Some(&red_hints)), "a label must not be re-scored by a visual hint");
        assert!(!hints_apply_to_concept("desktop.button-digit-1") && !hints_apply_to_concept("text.word") && hints_apply_to_concept("desktop.icon"), "hint applicability wrong");
    }

    #[test]
    fn apply_hints_to_hypothesis_and_order() {
        let mut h = hypothesis();
        apply_hints_to_hypothesis(&mut h, parse_visual_hints("a big blue circle on the right in the panel").as_ref());
        assert!(h.container_id == C_PANEL && h.region == "right" && h.shape == "circle", "hypothesis not narrowed: {h:?}");
        assert!(h.min_w >= 64 && h.min_h >= 64, "large size did not raise the bounds: {h:?}");
        let mut h2 = hypothesis();
        apply_hints_to_hypothesis(&mut h2, parse_visual_hints("a little blue rectangle").as_ref());
        assert!(h2.max_w <= 128 && h2.max_h <= 128, "small size did not cap the bounds: {h2:?}");

        let obs = Arc::new(test_hint_screen());
        let px = Pixels::new(obs.clone(), "test");
        let boxes = [Rect::new(140, 40, 200, 80), Rect::new(40, 40, 100, 80)];
        let ordered = hint_order_boxes(&obs, &px, &boxes, parse_visual_hints("a little blue rectangle").as_ref());
        assert_eq!(ordered[0], boxes[1], "blue hint did not put the blue box first: {ordered:?}");
        let same = hint_order_boxes(&obs, &px, &boxes, None);
        assert_eq!(same[0], boxes[0], "no hints must keep the order: {same:?}");
    }
}

/// The visual_hints_test.go round-trip case of the space's stored hints.
#[cfg(test)]
mod visual_hints_space_tests {
    use super::*;

    /// Hints set on the space read back; an empty or nil set clears them.
    ///
    /// Go: `TestSpaceVisualHintsRoundTrip` (visual_hints_test.go).
    #[test]
    fn test_space_visual_hints_round_trip() {
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        let h = parse_visual_hints("the blue rectangle").expect("visual hints");
        s.set_visual_hints(Some(h.clone()));
        let got = s.visual_hints().expect("visual hints not stored");
        assert_eq!(got.colors.first().map(|c| c.family.clone()).unwrap_or_default(), "blue");
        s.set_visual_hints(Some(VisualHints::default()));
        assert!(s.visual_hints().is_none(), "empty hints should clear: {:?}", s.visual_hints());
        s.set_visual_hints(Some(h));
        s.set_visual_hints(None);
        assert!(s.visual_hints().is_none(), "nil hints should clear");
    }
}
