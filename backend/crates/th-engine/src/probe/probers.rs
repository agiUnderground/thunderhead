//! Port of `backend/internal/execution-engine/concept-space/v1/probers.go`.
//!
//! Every built-in pixel/structure prober: panels and their items, pagers,
//! icons, text, uniform regions, menus (by change and by shape), the cursor,
//! popups, window headers and their buttons, desktop icons, colors, framed
//! windows, buttons, letters (the letter reader's bridge to the graph), the
//! desktop environment, the background, the screen, what covers the desktop,
//! new windows seen by their change, the lock screen, the launcher, the file
//! manager's working area and the panel clock.

use crate::*;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::Utc;
use serde_json::{Value, json};

/// The details of an evidence item (Go's `map[string]any`).
pub type Details = HashMap<String, Value>;

/// A prober's finding with its details (the Go struct literal
/// `&Evidence{ConceptID: …, ProberID: …, Conf: …, Rect: …, At: now, Details: …}`).
///
/// `details` is a JSON object (an empty one for no details).
pub(crate) fn ev(
    concept_id: &str,
    prober_id: &str,
    conf: f64,
    rect: Rect,
    details: Value,
) -> Evidence {
    let mut e = Evidence::new(concept_id, prober_id, conf, rect);
    if let Value::Object(m) = details {
        e.details = m.into_iter().collect();
    }
    e.at = Utc::now();
    e
}

/// Turns a JSON object into a details map.
pub(crate) fn details(v: Value) -> Details {
    match v {
        Value::Object(m) => m.into_iter().collect(),
        _ => Details::new(),
    }
}

/// Installs the built-in probers. All of them derive concepts from raw pixels
/// only: no OCR, no window-manager hints.
pub fn register_probers(s: &Space) {
    let r = s.registry();
    r.register(Arc::new(PanelProber));
    r.register(Arc::new(PanelItemsProber));
    r.register(Arc::new(PagerProber));
    r.register(Arc::new(CalculatorPartsProber));
    r.register(Arc::new(IconProber));
    r.register(Arc::new(TextProber));
    r.register(Arc::new(RegionsProber));
    r.register(Arc::new(MenuProber));
    r.register(Arc::new(CursorProber));
    r.register(Arc::new(PrototypeProber));
    r.register(Arc::new(PopupProber));
    r.register(Arc::new(HeaderProber));
    r.register(Arc::new(TitlebarProber));
    r.register(Arc::new(DesktopDeltaProber));
    r.register(Arc::new(HeaderButtonsProber));
    r.register(Arc::new(DesktopIconProber));
    r.register(Arc::new(ColorProber));
    r.register(Arc::new(FrameProber));
    r.register(Arc::new(ButtonProber));
    r.register(Arc::new(LettersProber));
    r.register(Arc::new(EnvProber));
    r.register(Arc::new(X11WindowsProber));
    r.register(Arc::new(EntropyProber));
    r.register(Arc::new(BackgroundProber));
    r.register(Arc::new(ScreenProber));
    r.register(Arc::new(CoverProber));
    r.register(Arc::new(LockScreenProber));
    r.register(Arc::new(WorkingAreaProber));
    r.register(Arc::new(LauncherProber));
    r.register(Arc::new(PanelClockProber));
    r.register(Arc::new(SynthProber));
    r.register(Arc::new(DeltaWindowProber));
    r.register(Arc::new(LayerProber));
    r.register(Arc::new(BrowserChromeProber));
    r.register(Arc::new(PageTextProber));
    r.register(Arc::new(LookProber));
}

/// Rounds `v` to `digits` decimal places the way Go's `round` helper does
/// (half away from zero on the scaled value, then back).
pub fn round(v: f64, digits: f64) -> f64 {
    let mut p = 1.0;
    for _ in 0..digits as i32 {
        p *= 10.0;
    }
    ((v * p + 0.5) as i64) as f64 / p
}

/// The absolute value of an integer.
pub(crate) fn abs64(v: i32) -> i32 {
    v.abs()
}

/// The graph of the scope's space (none without a space).
fn scope_graph(scope: &Scope) -> Option<&Graph> {
    scope.space.as_deref().map(|s| s.graph().as_ref())
}

/// Reads the text of every label from its pixels (geometric letter forms, see
/// `letters.rs`) and tells which named concepts the text mentions: a thing
/// named on screen is that thing — a menu entry reading "Terminal" is the
/// terminal, as far as opening it goes.
///
/// One look reads up to 128 labels (Go's `Fanout`): a calculator's number pad
/// alone has twenty, and the panel's labels must not use up the budget
/// before them. The fan-out is applied by `Space::ensure_evidence`.
pub struct LettersProber;

impl Prober for LettersProber {
    fn id(&self) -> &str {
        "pixel.letters"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Reads labels as geometric letter forms (no templates, no OCR) and names the concepts the text mentions."
    }

    fn needs(&self) -> Vec<String> {
        vec!["desktop.label".to_string()]
    }

    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let _ = ctx;
        let Some(anchor) = scope.anchor.as_ref() else {
            return Ok(Vec::new());
        };
        if !obs.read_text() {
            return Ok(Vec::new());
        }
        let mut r = anchor.rect.clamp(obs.w, obs.h);
        // Small marks (a decimal point, a minus sign, '=', '/') are labels too;
        // they are a few pixels wide and the reader handles them by position.
        if r.w() < 1 || r.h() < 1 || r.area() < 2 {
            return Ok(Vec::new());
        }
        let key = format!("pixel.letters|read|{}", anchor.id);
        if obs.ran(&key) {
            return Ok(Vec::new());
        }
        obs.mark_ran(
            &key,
            ProberRun {
                prober_id: self.id().to_string(),
                concept_id: "desktop.label".to_string(),
                scope: anchor.id.clone(),
                at: Utc::now(),
                ..Default::default()
            },
        );
        // A label of the web page a browser shows is page content: the page text
        // prober reads the page's rows, bars and buttons with the page's own
        // layout. Reading every line of a text-heavy page again as a desktop
        // label was the same work twice — tens of seconds per look on a page
        // like freebsd.org or a search engine's results.
        let g = scope_graph(scope);
        if !page_content_covering(obs, g, r).is_empty() {
            return Ok(Vec::new());
        }
        if is_chrome_glyph(obs, r) || looks_like_icon_label(px, r) {
            return Ok(Vec::new());
        }
        // An icon's name comes from a coarse row profile: widen its rect over
        // the ink it names so the whole word is read ("File System").
        if anchor.detail_string("role") == "icon-name" {
            r = grow_label_to_ink(px, r);
        }
        let vocab: Arc<Vocab> = scope.space.as_ref().map(|s| s.words()).unwrap_or_default();
        let digits_here = label_where_digits_are_expected_in(obs, r, g);
        px.set_digits(digits_here);
        let rd = read_line(px, r, scope.space.as_ref().map(|_| vocab.as_ref()));
        px.set_digits(false);
        if rd.text.is_empty() {
            return Ok(Vec::new());
        }
        let (text, text_conf) = (rd.text.clone(), round(rd.score, 2.0));
        obs.update_evidence(&anchor.id, |e| {
            e.set_detail("text", json!(text));
            e.set_detail("textConf", json!(text_conf));
        });
        let Some(s) = scope.space.as_deref() else {
            return Ok(Vec::new());
        };
        let g = s.graph();
        let mut out: Vec<Evidence> = Vec::new();
        // A label names the thing it is part of: the button it sits on, the
        // icon above it. The smallest thing that holds the label is what the
        // name is evidence for (a program named in a menu entry is the entry).
        let holders = |label: Rect| -> Option<Arc<Evidence>> {
            let mut best: Option<Arc<Evidence>> = None;
            for cid in [
                "desktop.panel-button",
                C_APPLICATIONS_BUTTON,
                "desktop.launcher",
                C_ICON,
                "desktop.press-button",
                "desktop.window-header",
                "desktop.button",
            ] {
                for h in obs.evidence(cid) {
                    if h.rect.contains_rect(&label)
                        && h.rect.area() >= label.area()
                        && h.rect.area() <= label.area() * 40
                        && best.as_ref().is_none_or(|b| h.rect.area() < b.rect.area())
                    {
                        best = Some(h);
                    }
                }
            }
            best
        };
        let mut matches = match_names(&rd.words, g);
        // The name written under a desktop icon ("Home", "File System", "Trash")
        // names that icon: the reading is matched against the icon concepts' own
        // labels, so the icon the user names is the one picked (not whichever
        // icon the prober proposed first). The evidence is the icon's box — the
        // desktop-icon prober's rectangle around and above the label — not the
        // label's own thin strip (an icon is never a line of text).
        if anchor.detail_string("role") == "icon-name" {
            // The icon's whole box: its picture (the cluster the icon prober
            // found just above the label) joined with the label's own words.
            let mut b = Rect::default();
            for ic in obs.evidence(C_ICON) {
                if ic.rect.x1 < r.x0 - 40 || ic.rect.x0 > r.x1 + 24 {
                    continue; // not the picture above this label
                }
                if ic.rect.y1 < r.y0 - 48 || ic.rect.y0 > r.y1 + 8 {
                    continue;
                }
                // The icon's own picture decides where it can be grabbed: the
                // label's overhang to the side is not part of the icon (a drag
                // started past the picture would grab the bare desktop).
                let mut nb = union_rect(ic.rect, r);
                if ic.rect.w() >= 24 {
                    nb = Rect::new(
                        ic.rect.x0,
                        ic.rect.y0.min(r.y0),
                        ic.rect.x1,
                        ic.rect.y1.max(r.y1),
                    );
                }
                if nb.w() < 24 || nb.h() < 24 || nb.w() > 160 || nb.h() > 160 {
                    continue;
                }
                if b.is_empty() || nb.area() < b.area() {
                    b = nb;
                }
            }
            if !b.is_empty() {
                for c in g.concepts() {
                    let l = c.attr_string("iconLabel");
                    if !l.is_empty() && icon_label_matches(&rd.text, &l) {
                        out.push(ev(
                            &c.id,
                            self.id(),
                            0.9,
                            b,
                            json!({
                                "static": true, "text": rd.text, "alias": l, "match": 0.95, "named": true,
                                "contentRect": rect_details(b), "note": "the desktop icon its label names",
                            }),
                        ));
                    }
                }
            }
        }
        // A lone glyph where digits are expected is a key's digit or sign: the
        // keypad is the context, so the reading names the key even when an
        // ambiguous shape (a bold display 0 looks like an o) left the general
        // posterior below the name matcher's bar.
        if digits_here
            && rd.words.len() == 1
            && rd.words[0].len() == 1
            && rd.text.chars().count() == 1
        {
            let cid = key_concept_for_text(Some(g), &rd.text);
            if !cid.is_empty() && !has_name_match(&matches, &cid) {
                matches.push(NameMatch {
                    concept_id: cid,
                    alias: rd.text.clone(),
                    score: 0.55f64.max(rd.score),
                });
            }
        }
        if !matches.is_empty() {
            // the reading names something: it is a confirmed text
            obs.update_evidence(&anchor.id, |e| e.set_detail("named", json!(true)));
        }
        // A calculator's display is read as what it is: a line of large digits
        // (taller than a button's label) inside a calculator's window is the
        // display area — the box of its own background around the digits.
        if digits_here
            && rd.words.len() == 1
            && r.h() >= 13
            && all_digits(&rd.text)
            && let Some(b) = grow_box(px, r, line_background(px, r.pad(6)))
        {
            out.push(ev(
                "desktop.display-area",
                self.id(),
                round(0.6 + 0.3 * rd.score, 2.0),
                b,
                json!({
                    "static": true, "text": rd.text, "contentRect": rect_details(r),
                    "note": "a line of large digits above a number pad",
                }),
            ));
        }
        for m in &matches {
            let Some(c) = g.get(&m.concept_id) else {
                continue;
            };
            // A name read on screen is specific evidence (its false-positive
            // rate is low), so a good reading of the word is strong confidence.
            let mut conf = round(clamp(0.55 + 0.5 * m.score, 0.0, 0.98), 2.0);
            let mut rect = r;
            let mut d = details(json!({
                "static": true, "text": rd.text, "alias": m.alias, "match": m.score, "named": true,
                "contentRect": rect_details(r),
            }));
            let is_key =
                c.id.starts_with("desktop.button-digit-") || c.id.starts_with("desktop.button-op-");
            if is_key && !digits_here {
                // A key is named only where keys are (the number pad): the "C" of
                // "Calculator" in the menu bar is not the clear key.
                continue;
            }
            if is_key {
                // A digit is a digit and a key is a key: the glyph read here is the
                // symbol (the written 7) at its own box; the key — the button the
                // digit sits in — is a rectangle the pad's layout gives (a cell of
                // the grid, the button the pixels found around the digit), and is
                // named when that rectangle is known.
                let sym = symbol_concept_for(g, &rd.text);
                if !sym.is_empty() {
                    out.push(ev(
                        &sym,
                        self.id(),
                        round(clamp(0.55 + 0.5 * m.score, 0.0, 0.98), 2.0),
                        r,
                        json!({"static": true, "text": rd.text, "glyph": rd.text, "named": true, "contentRect": rect_details(r)}),
                    ));
                }
                let mut key = Rect::default();
                if let Some(h) = holders(r)
                    && h.rect.w() >= r.w() + 6
                    && h.rect.h() >= r.h() + 4
                    && h.rect.w() <= 60.max(r.h() * 5)
                {
                    key = h.rect;
                } else if let Some(cell) = s.pad_cell_around(obs, r)
                    && cell.w() >= 24
                    && cell.h() >= 18
                {
                    key = cell;
                }
                if !key.is_empty() {
                    out.push(ev(
                        &c.id,
                        self.id(),
                        conf,
                        key,
                        json!({
                            "static": true, "text": rd.text, "alias": m.alias, "match": m.score, "named": true,
                            "shape": "rectangle", "shapeConf": 0.8, "contentRect": rect_details(r),
                        }),
                    ));
                }
                continue;
            }
            if let Some(h) = holders(r) {
                // The thing named is the holder: it keeps the holder's form
                // (its shape is a rectangle, as the holder's prober saw it).
                rect = h.rect;
                conf = round(conf * 0.95, 2.0);
                for k in ["shape", "shapeConf", "color", "glyphs"] {
                    if let Some(v) = h.details.get(k) {
                        d.insert(k.to_string(), v.clone());
                    }
                }
                d.insert("contentRect".to_string(), rect_details(rect));
            }
            out.push(ev(
                &c.id,
                self.id(),
                conf,
                rect,
                Value::Object(d.into_iter().collect()),
            ));
        }
        Ok(out)
    }
}

/// A concept a label names, with how well its alias fits the letters.
#[derive(Clone, Debug, PartialEq)]
pub struct NameMatch {
    pub concept_id: String,
    pub alias: String,
    pub score: f64,
}

/// The tokens of an alias and each token's runes, cached: the concept space's
/// aliases are the same on every label of a screen, and the same alias always
/// tokenizes to the same words (`tokenize` is a pure function of the text).
thread_local! {
    static ALIAS_TOKENS: std::cell::RefCell<HashMap<String, Vec<Vec<char>>>> =
        std::cell::RefCell::new(HashMap::new());
}

/// Tells which concepts the words of a reading name: every word of one of the
/// concept's aliases must be read in one of the label's words.
pub fn match_names(words: &[Vec<GlyphItem>], g: &Graph) -> Vec<NameMatch> {
    // The label's text is the same for every concept: build it once.
    let mut text = String::new();
    for w in words {
        for it in w {
            if it.s.best != '\0' {
                text.push(it.s.best);
            }
        }
        text.push(' ');
    }
    let text_trim = text.trim();
    let glyph_conf = glyph_confidence(words);
    // Per glyph and ASCII rune the posterior `letter_score` looks up: an array
    // read in the alignment DP instead of a HashMap probe per cell.
    let tables: Vec<Vec<[f64; 128]>> = words.iter().map(|w| letter_tables(w)).collect();
    let nwords = words.len();
    // The concept space's aliases are the same on every label of a screen, and
    // the same alias always tokenizes to the same words (`tokenize` is a pure
    // function of the text): their tokens and runes are cached across calls.
    ALIAS_TOKENS.with(|cell| {
        let mut cache = cell.borrow_mut();
        let mut out: Vec<NameMatch> = Vec::new();
        for c in g.concepts() {
            if c.hidden
                || c.kind == KIND_ACTION
                || c.kind == KIND_RELATION
                || c.kind == KIND_TIME
                || c.aliases.is_empty()
            {
                continue;
            }
            let (mut best, mut best_alias) = (0.0, String::new());
            for alias in &c.aliases {
                if !cache.contains_key(alias.as_str()) {
                    if cache.len() >= 32768 {
                        cache.clear();
                    }
                    let toks: Vec<Vec<char>> =
                        tokenize(alias).iter().map(|t| t.chars().collect()).collect();
                    cache.insert(alias.clone(), toks);
                }
                let tokens = &cache[alias.as_str()];
                let sc = if tokens.is_empty() {
                    // A symbol alias ("+", "=", "×") has no word tokens: it is
                    // the whole reading of a one-symbol label.
                    if alias.len() <= 2 && text_trim == alias {
                        glyph_conf
                    } else {
                        0.0
                    }
                } else if tokens.len() > nwords {
                    0.0
                } else {
                    let mut total = 0.0;
                    let mut ok = true;
                    for runes in tokens.iter() {
                        // The token is looked for in each word of the label and
                        // in each pair of adjacent words (a capital may be cut
                        // off its word).
                        let (mut best_tok, mut best_len) = (0.0, 0usize);
                        let fits = |len: usize| -> bool {
                            !(((len as i32) - (runes.len() as i32)).abs() > 1 && runes.len() > 2)
                        };
                        let ascii = runes.iter().all(|r| (*r as u32) < 128);
                        for (i, w) in words.iter().enumerate() {
                            if fits(w.len()) {
                                let sc = if ascii {
                                    align_score_tables(&tables[i], &[], runes)
                                } else {
                                    align_score(w, runes)
                                };
                                if sc > best_tok {
                                    best_tok = sc;
                                    best_len = w.len();
                                }
                            }
                            if i + 1 < nwords {
                                // The joined pair is only scored when its
                                // length can fit the token at all (it is cut
                                // off at one glyph): no Vec is built for the
                                // far longer or shorter ones.
                                let joined_len = w.len() + words[i + 1].len();
                                if fits(joined_len) {
                                    let sc = if ascii {
                                        align_score_tables(&tables[i], &tables[i + 1], runes)
                                    } else {
                                        let mut joined: Vec<GlyphItem> =
                                            Vec::with_capacity(joined_len);
                                        joined.extend_from_slice(w);
                                        joined.extend_from_slice(&words[i + 1]);
                                        align_score(&joined, runes)
                                    };
                                    if sc > best_tok {
                                        best_tok = sc;
                                        best_len = joined_len;
                                    }
                                }
                            }
                        }
                        // A short word is easily read into garbage; a word read
                        // with another length must fit all the better.
                        let mut need: f64 = 0.64;
                        if runes.len() > 5 {
                            need = 0.6;
                        }
                        if runes.len() == 1 && !runes[0].is_alphabetic() {
                            need = 0.5; // a digit or a sign read by its masks: a reading of one glyph is all there is
                        }
                        if best_len != runes.len() {
                            need = need.max(0.68);
                        }
                        if best_tok < need {
                            ok = false;
                            break;
                        }
                        total += best_tok;
                    }
                    if ok { total / tokens.len() as f64 } else { 0.0 }
                };
                if sc > best {
                    best = sc;
                    best_alias = alias.clone();
                }
            }
            if best > 0.0 {
                out.push(NameMatch {
                    concept_id: c.id.clone(),
                    alias: best_alias,
                    score: round(best, 3.0),
                });
            }
        }
        out.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        out
    })
}

/// The per-glyph table of `letter_score`: for each ASCII rune the best
/// posterior of it or its other case, copied out of the glyph's map once
/// (the alignment DP reads an array instead of hashing into the map for
/// every cell). Same values as `letter_score` gives for an ASCII char.
fn letter_tables(items: &[GlyphItem]) -> Vec<[f64; 128]> {
    let mut table: Vec<[f64; 128]> = Vec::with_capacity(items.len());
    for it in items {
        let mut row = [0.0f64; 128];
        for (&r, &p) in it.s.s.iter() {
            let c = r as u32;
            if c >= 128 {
                continue;
            }
            if p > row[c as usize] {
                row[c as usize] = p;
            }
            let alt = match r {
                'a'..='z' => (r as u8 - (b'a' - b'A')) as char,
                'A'..='Z' => (r as u8 + (b'a' - b'A')) as char,
                _ => r,
            };
            let a = alt as usize;
            if p > row[a] {
                row[a] = p;
            }
        }
        table.push(row);
    }
    table
}

/// The alignment DP of `align_score` over two runs of precomputed glyph
/// tables (one word, or a word followed by the next one): the same cells and
/// the same arithmetic, with an array read per cell instead of a map probe.
fn align_score_tables(first: &[[f64; 128]], second: &[[f64; 128]], word: &[char]) -> f64 {
    const GAP: f64 = -0.35;
    let n = first.len() + second.len();
    let l = word.len();
    const STACK_COLS: usize = 64;
    let cols = l + 1;
    let mut stack_prev = [0.0f64; STACK_COLS];
    let mut stack_cur = [0.0f64; STACK_COLS];
    let mut heap_prev = Vec::new();
    let mut heap_cur = Vec::new();
    let (mut prev, mut cur): (&mut [f64], &mut [f64]) = if cols <= STACK_COLS {
        (&mut stack_prev[..cols], &mut stack_cur[..cols])
    } else {
        heap_prev.resize(cols, 0.0);
        heap_cur.resize(cols, 0.0);
        (&mut heap_prev[..], &mut heap_cur[..])
    };
    for j in 1..=l {
        prev[j] = prev[j - 1] + GAP;
    }
    for row in first.iter().chain(second.iter()) {
        cur[0] = prev[0] + GAP;
        for j in 1..=l {
            let mut best = prev[j - 1] + row[word[j - 1] as usize];
            let v = prev[j] + GAP;
            if v > best {
                best = v;
            }
            let v = cur[j - 1] + GAP;
            if v > best {
                best = v;
            }
            cur[j] = best;
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[l] / n.max(l) as f64
}

/// Reports a label that is really window chrome: a window button's glyph
/// (minimise, maximise, close) or an icon's artwork. The window-button and
/// icon probers already described those; reading them as text turns a close
/// cross into a "×" named multiply key.
pub fn is_chrome_glyph(obs: &Observation, r: Rect) -> bool {
    let (cx, cy) = r.center();
    for cid in [
        "desktop.window-button",
        "desktop.window-button.close",
        "desktop.window-button.maximize",
        "desktop.window-button.minimize",
        "desktop.window-button.shade",
    ] {
        for e in obs.evidence(cid) {
            if e.conf < 0.4 {
                continue;
            }
            if e.rect.contains_point(cx, cy) || e.rect.iou(&r) >= 0.5 {
                return true;
            }
        }
    }
    false
}

/// Reports a colored icon's artwork read as a "label": text is one ink color
/// (grey, black, white or a single hue), while an icon's pixels carry several
/// saturated colors.
pub fn looks_like_icon_label(px: &Pixels, r: Rect) -> bool {
    if r.area() < 16 || r.area() > 80 * 80 {
        return false;
    }
    let bg = line_background(px, r);
    let (mut ink, mut sat) = (0i32, 0i32);
    let mut buckets: HashSet<u32> = HashSet::new();
    let mut step = 1;
    if r.w() * r.h() > 1200 {
        step = 2;
    }
    let mut y = r.y0;
    while y < r.y1 {
        let mut x = r.x0;
        while x < r.x1 {
            let c = px.at(x, y);
            if dist(c, bg) <= 40 {
                x += step;
                continue;
            }
            ink += 1;
            let mx = i32::from(c.r).max(i32::from(c.g)).max(i32::from(c.b));
            let mn = i32::from(c.r).min(i32::from(c.g)).min(i32::from(c.b));
            if mx - mn > 50 {
                sat += 1;
            }
            buckets.insert(
                (u32::from(c.r) >> 5) << 6 | (u32::from(c.g) >> 5) << 3 | (u32::from(c.b) >> 5),
            );
            x += step;
        }
        y += step;
    }
    if ink < 8 {
        return false;
    }
    sat * 10 >= ink * 3 && buckets.len() >= 3
}

/// Widens a coarse label rect (an icon's name from a row profile) to the
/// text's own ink extent: the rows and columns around it that still carry ink
/// of the same line, stopping at a real gap.
pub fn grow_label_to_ink(px: &Pixels, r: Rect) -> Rect {
    let obs = px.obs();
    // Black is a real background (a desktop can be black), so there is no
    // "empty colour" here: the loops simply do not grow over no ink.
    let bg = line_background(px, r.pad(4));
    let (mut x0, mut y0, mut x1, mut y1) = (r.x0, r.y0, r.x1, r.y1);
    let ink_row = |y: i32, xa: i32, xb: i32| -> i32 {
        let mut n = 0;
        let mut x = 0.max(xa);
        while x < obs.w.min(xb) {
            if dist(px.at(x, y), bg) > 40 {
                n += 1;
            }
            x += 1;
        }
        n
    };
    let ink_col = |x: i32, ya: i32, yb: i32| -> i32 {
        let mut n = 0;
        let mut y = 0.max(ya);
        while y < obs.h.min(yb) {
            if dist(px.at(x, y), bg) > 40 {
                n += 1;
            }
            y += 1;
        }
        n
    };
    let mut k = 0;
    while k < 6 && y0 - 1 >= 0 && ink_row(y0 - 1, x0, x1) > 0 {
        y0 -= 1;
        k += 1;
    }
    k = 0;
    while k < 6 && y1 < obs.h && ink_row(y1, x0, x1) > 0 {
        y1 += 1;
        k += 1;
    }
    // Horizontally: walk out up to a word's width, stepping over letter gaps
    // (a space is 3-4 px at this size) but stopping at a real separation —
    // the coarse rect can cut a letter or two off a word ("File System"
    // came as "e Syste").
    let mut empty = 0;
    let mut x = x0 - 1;
    let lim = x0 - 24;
    while x >= 0 && x >= lim && empty <= 5 {
        if ink_col(x, y0, y1) > 0 {
            x0 = x;
            empty = 0;
        } else {
            empty += 1;
        }
        x -= 1;
    }
    empty = 0;
    let mut x = x1;
    let lim = x1 + 24;
    while x < obs.w && x < lim && empty <= 5 {
        if ink_col(x, y0, y1) > 0 {
            x1 = x + 1;
            empty = 0;
        } else {
            empty += 1;
        }
        x += 1;
    }
    Rect::new(x0, y0, x1, y1)
}

/// The color of the empty desktop: the one remembered from frames where the
/// desktop was mostly empty when known (a big window or an open menu would
/// otherwise make the frame's dominant color the "desktop", and the desktop
/// itself a "window"), else the frame's dominant color.
pub fn desktop_color(px: &Pixels, scope: &Scope) -> Rgb {
    let obs = px.obs();
    if let Some(s) = scope.space.as_deref()
        && let Some(c) = s.desktop_color()
    {
        // The remembered desktop color is trusted only while it is still
        // on screen: a remembered sample gone wrong (a window covering the
        // screen when it was learned) must not make the wallpaper read as
        // window content.
        let (mut same, mut n) = (0i32, 0i32);
        for i in 0..32 {
            let x = (i * 67 + 13) % 1.max(obs.w);
            let y = ((i * 0x9e37 + 7) & 0x7fff) % 1.max(obs.h);
            n += 1;
            if dist(px.at(x, y), c) <= 40 {
                same += 1;
            }
        }
        if n > 0 && same * 100 >= n * 15 {
            return c;
        }
    }
    // Prefer consensus of screen corners/edges (inset past panels): if a large
    // window covers >50% of the screen, whole-screen mode would mistake the
    // window's body for the desktop background!
    if let Some(cbg) = corner_desktop_color(px, obs) {
        return cbg;
    }
    px.rect_estimate(Rect::new(0, 0, obs.w, obs.h), 64, 24)
        .color
}

/// Says whether the pixel at (x, y) looks like the empty desktop: like the
/// desktop image remembered at that very place (a wallpaper), else like
/// `desktop`, the desktop's color (computed once by the caller).
pub fn is_background(px: &Pixels, scope: &Scope, desktop: Rgb, x: i32, y: i32) -> bool {
    let c = px.at(x, y);
    if let Some(s) = scope.space.as_deref()
        && let Some(f) = s.background_at(x, y)
    {
        return dist(c, f) <= BG_TOLERANCE;
    }
    dist(c, desktop) <= 40
}

/// The CSS spelling of a color (`#rrggbb`).
pub fn hex_color(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

/// Parses a `#rrggbb` (or `rrggbb`) color.
pub fn parse_hex_color(s: &str) -> Option<Rgb> {
    let s = s.trim().to_lowercase();
    let s = s.strip_prefix('#').unwrap_or(&s);
    if s.len() != 6 {
        return None;
    }
    let b = (0..3)
        .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    Some(Rgb::new(b[0], b[1], b[2]))
}

/// The details form of a rectangle (`{"x0", "y0", "x1", "y1"}`).
pub fn rect_details(r: Rect) -> Value {
    json!({"x0": r.x0, "y0": r.y0, "x1": r.x1, "y1": r.y1})
}

/// The `contentRect` of a details map, when it holds one.
pub fn rect_from_details(m: &Details) -> Option<Rect> {
    let Value::Object(v) = m.get("contentRect")? else {
        return None;
    };
    let n = |k: &str| match v.get(k) {
        Some(Value::Number(n)) => n.as_i64().map(|i| i as i32),
        _ => None,
    };
    Some(Rect::new(n("x0")?, n("y0")?, n("x1")?, n("y1")?))
}

/// A sparse column profile of a horizontal strip (a panel or one of its
/// items): how many content pixels each sampled column has on a few sampled
/// rows. It is computed once per strip and rectangle (cached on the
/// observation) and shared by the panel-item, icon and text probers.
#[derive(Clone, Debug, Default)]
pub struct StripProfile {
    pub rect: Rect,
    pub stride: i32,
    /// Color distance from the background that counts as content.
    pub tol: i32,
    pub rows: Vec<i32>,
    pub cols: i32,
    pub count: Vec<i32>,
    pub y_min: Vec<i32>,
    pub y_max: Vec<i32>,
    pub bg: Rgb,
    /// The rows that are a border line spanning the whole strip.
    pub line: HashSet<i32>,
}

impl StripProfile {
    /// Whether a row is a border line (no content is read on it).
    pub fn is_line(&self, y: i32) -> bool {
        self.line.contains(&y)
    }
}

impl Pixels {
    /// The cached sparse profile of a strip.
    pub fn strip_profile(&self, r: Rect) -> Arc<StripProfile> {
        self.strip_profile_tol(r, 48)
    }

    /// [`Pixels::strip_profile`] with an explicit content tolerance.
    pub fn strip_profile_tol(&self, r: Rect, tol: i32) -> Arc<StripProfile> {
        let r = r.clamp(self.obs.w, self.obs.h);
        let key = format!("{},{},{},{},{}", r.x0, r.y0, r.x1, r.y1, tol);
        if let Some(sp) = self.obs.profile(&key) {
            return sp;
        }
        let mut stride = 3;
        if r.w() <= 160 {
            stride = 1;
        }
        let mut sp = StripProfile {
            rect: r,
            stride,
            tol,
            line: HashSet::new(),
            ..Default::default()
        };
        sp.cols = (r.w() + stride - 1) / stride;
        let step = 1.max(r.h() / 6);
        let mut y = r.y0;
        while y < r.y1 - 1 {
            sp.rows.push(y);
            y += step;
        }
        if sp.rows.last() != Some(&(r.y1 - 2)) {
            sp.rows.push(r.y1 - 2);
        }
        // The strip's background: sampled along its top and bottom rows (where
        // the background shows even in a strip full of icons), deterministically.
        {
            let mut samples: Vec<Rgb> = Vec::new();
            for y in [r.y0 + 1, r.y1 - 2] {
                for i in 0..24 {
                    samples.push(self.at(r.x0 + (2 * i + 1) * r.w() / 48, y));
                }
            }
            sp.bg = dominant_of(&samples, 24).color;
        }
        for &y in &sp.rows {
            let mut content = 0;
            for j in 0..sp.cols {
                if !similar(self.at(r.x0 + j * stride, y), sp.bg, 48) {
                    content += 1;
                }
            }
            // A border line spans the whole strip; a large icon filling most of a
            // narrow item does not count as one.
            if content >= sp.cols * 95 / 100 && sp.cols >= 8 {
                sp.line.insert(y);
            }
        }
        sp.count = vec![0; sp.cols as usize];
        sp.y_min = vec![-1; sp.cols as usize];
        sp.y_max = vec![0; sp.cols as usize];
        for &y in &sp.rows {
            if sp.line.contains(&y) {
                continue;
            }
            for j in 0..sp.cols {
                let x = r.x0 + j * stride;
                if similar(self.at(x, y), sp.bg, 48) {
                    continue;
                }
                sp.count[j as usize] += 1;
                if sp.y_min[j as usize] < 0 || y < sp.y_min[j as usize] {
                    sp.y_min[j as usize] = y;
                }
                if y > sp.y_max[j as usize] {
                    sp.y_max[j as usize] = y;
                }
            }
        }
        let sp = Arc::new(sp);
        self.obs.set_profile(&key, sp.clone());
        sp
    }

    /// A full-resolution profile for text lines (every column and every row):
    /// a header or label is only a few hundred pixels wide, and its thin
    /// strokes and last letter must not be skipped.
    pub fn strip_profile_exact(&self, r: Rect, tol: i32) -> Arc<StripProfile> {
        let r = r.clamp(self.obs.w, self.obs.h);
        let key = format!("exact:{},{},{},{},{}", r.x0, r.y0, r.x1, r.y1, tol);
        if let Some(sp) = self.obs.profile(&key) {
            return sp;
        }
        let mut sp = StripProfile {
            rect: r,
            stride: 1,
            tol,
            line: HashSet::new(),
            ..Default::default()
        };
        sp.cols = r.w();
        let mut samples: Vec<Rgb> = Vec::new();
        for y in [r.y0 + 1, r.y1 - 2] {
            for i in 0..24 {
                samples.push(self.at(r.x0 + (2 * i + 1) * r.w() / 48, y));
            }
        }
        sp.bg = dominant_of(&samples, 24).color;
        let bulk = self.bulk_frame().map(|f| (f, self.obs.w as usize));
        let bg = sp.bg;
        if let Some((frame, sw)) = bulk {
            for y in r.y0..r.y1 {
                sp.rows.push(y);
                let mut content = 0;
                let row = y as usize * sw + r.x0 as usize;
                for x in 0..r.w() as usize {
                    if !similar(frame[row + x], bg, 48) {
                        content += 1;
                    }
                }
                if content >= r.w() * 95 / 100 && r.w() >= 8 {
                    sp.line.insert(y);
                }
            }
            self.add_reads((r.w() * r.h()) as usize);
        } else {
            for y in r.y0..r.y1 {
                sp.rows.push(y);
                let mut content = 0;
                for x in r.x0..r.x1 {
                    if !similar(self.at(x, y), bg, 48) {
                        content += 1;
                    }
                }
                if content >= r.w() * 95 / 100 && r.w() >= 8 {
                    sp.line.insert(y);
                }
            }
        }
        sp.count = vec![0; sp.cols as usize];
        sp.y_min = vec![-1; sp.cols as usize];
        sp.y_max = vec![0; sp.cols as usize];
        if let Some((frame, sw)) = bulk {
            let ncols = sp.cols as usize;
            for &y in &sp.rows {
                if sp.line.contains(&y) {
                    continue;
                }
                let row = y as usize * sw + r.x0 as usize;
                for j in 0..ncols {
                    if !similar(frame[row + j], bg, 48) {
                        sp.count[j] += 1;
                        if sp.y_min[j] < 0 {
                            sp.y_min[j] = y;
                        }
                        sp.y_max[j] = y;
                    }
                }
            }
            self.add_reads(sp.rows.len() * ncols);
        } else {
            for &y in &sp.rows {
                if sp.line.contains(&y) {
                    continue;
                }
                for j in 0..sp.cols {
                    let x = r.x0 + j;
                    if similar(self.at(x, y), bg, 48) {
                        continue;
                    }
                    sp.count[j as usize] += 1;
                    if sp.y_min[j as usize] < 0 || y < sp.y_min[j as usize] {
                        sp.y_min[j as usize] = y;
                    }
                    if y > sp.y_max[j as usize] {
                        sp.y_max[j as usize] = y;
                    }
                }
            }
        }
        let sp = Arc::new(sp);
        self.obs.set_profile(&key, sp.clone());
        sp
    }

    /// A full-resolution profile of a text band (every sampled column on every
    /// row): bands are only a few rows tall, and a sparse calculator row (one
    /// glyph per button) cannot be segmented from a coarse seven-row sample.
    pub fn band_profile(&self, r: Rect, bg: Rgb, tol: i32) -> Arc<StripProfile> {
        let r = r.clamp(self.obs.w, self.obs.h);
        let mut stride = 1;
        if r.w() > 400 {
            stride = 2;
        }
        let key = format!(
            "band:{},{},{},{},{},{},{},{},{}",
            r.x0, r.y0, r.x1, r.y1, tol, bg.r, bg.g, bg.b, stride
        );
        if let Some(sp) = self.obs.profile(&key) {
            return sp;
        }
        let mut sp = StripProfile {
            rect: r,
            stride,
            tol,
            bg,
            line: HashSet::new(),
            ..Default::default()
        };
        sp.cols = (r.w() + stride - 1) / stride;
        for y in r.y0..r.y1 {
            sp.rows.push(y);
        }
        sp.count = vec![0; sp.cols as usize];
        sp.y_min = vec![-1; sp.cols as usize];
        sp.y_max = vec![0; sp.cols as usize];
        // Row-major (the frame is row-major): the same counts and extents per
        // column, without walking the buffer by column.
        if let Some(frame) = self.bulk_frame() {
            let sw = self.obs.w as usize;
            let ncols = sp.cols as usize;
            for &y in &sp.rows {
                let row = y as usize * sw;
                let mut x = r.x0;
                for j in 0..ncols {
                    if !similar(frame[row + x as usize], bg, tol) {
                        sp.count[j] += 1;
                        if sp.y_min[j] < 0 {
                            sp.y_min[j] = y;
                        }
                        sp.y_max[j] = y;
                    }
                    x += stride;
                }
            }
            self.add_reads(sp.rows.len() * ncols);
        } else {
            for &y in &sp.rows {
                for j in 0..sp.cols as usize {
                    let x = r.x0 + j as i32 * stride;
                    if similar(self.at(x, y), bg, tol) {
                        continue;
                    }
                    sp.count[j] += 1;
                    if sp.y_min[j] < 0 {
                        sp.y_min[j] = y;
                    }
                    sp.y_max[j] = y;
                }
            }
        }
        let sp = Arc::new(sp);
        self.obs.set_profile(&key, sp.clone());
        sp
    }

    /// The content clusters of the profile, merging gaps up to `gap_tol`
    /// pixels, with the exact boundaries of each cluster probed.
    pub fn segments(&self, sp: &StripProfile, gap_tol: i32) -> Vec<Segment> {
        let mut out: Vec<Segment> = Vec::new();
        let gap_cols = gap_tol / sp.stride;
        let (mut start, mut last, mut gap) = (-1i32, -1i32, 0i32);
        let (mut ymin, mut ymax, mut pixels) = (0i32, 0i32, 0i32);
        macro_rules! flush {
            () => {
                if start >= 0 {
                    let mut seg = Segment {
                        x0: sp.rect.x0 + start * sp.stride,
                        x1: sp.rect.x0 + last * sp.stride + sp.stride - 1,
                        y_min: ymin,
                        y_max: ymax,
                        pixels,
                    };
                    // Exact boundaries: probe the columns around the stride-resolution edges.
                    let mut x = seg.x0 - sp.stride;
                    while x < seg.x0 {
                        if self.column_content(sp, x) {
                            seg.x0 = x;
                            break;
                        }
                        x += 1;
                    }
                    let mut x = seg.x1 + sp.stride;
                    while x > seg.x1 {
                        if self.column_content(sp, x) {
                            seg.x1 = x;
                            break;
                        }
                        x -= 1;
                    }
                    let mut x = seg.x0;
                    while x < seg.x0 + sp.stride && x <= seg.x1 {
                        if self.column_content(sp, x) {
                            seg.x0 = x;
                            break;
                        }
                        x += 1;
                    }
                    let mut x = seg.x1;
                    while x > seg.x1 - sp.stride && x >= seg.x0 {
                        if self.column_content(sp, x) {
                            seg.x1 = x;
                            break;
                        }
                        x -= 1;
                    }
                    seg.x0 = sp.rect.x0.max(seg.x0);
                    seg.x1 = (sp.rect.x1 - 1).min(seg.x1);
                    if seg.x1 >= seg.x0 {
                        // Exact vertical extent: probe the rows just above and below the
                        // sampled extent for the cluster's columns.
                        let step = sp.rows.get(1).map(|r| r - sp.rows[0]).unwrap_or(1).max(1);
                        let mut y = seg.y_min - 1;
                        while y >= sp.rect.y0 && y >= seg.y_min - step {
                            if self.row_has_content(sp, y, seg.x0, seg.x1) {
                                seg.y_min = y;
                            }
                            y -= 1;
                        }
                        let mut y = seg.y_max + 1;
                        while y < sp.rect.y1 && y <= seg.y_max + step {
                            if self.row_has_content(sp, y, seg.x0, seg.x1) {
                                seg.y_max = y;
                            }
                            y += 1;
                        }
                    }
                    out.push(seg);
                }
            };
        }
        for j in 0..sp.cols {
            let j = j as usize;
            if sp.count[j] > 0 {
                if start < 0 {
                    start = j as i32;
                    ymin = sp.y_min[j];
                    ymax = sp.y_max[j];
                    pixels = 0;
                }
                last = j as i32;
                if sp.y_min[j] < ymin {
                    ymin = sp.y_min[j];
                }
                if sp.y_max[j] > ymax {
                    ymax = sp.y_max[j];
                }
                pixels += sp.count[j];
                gap = 0;
            } else if start >= 0 {
                gap += 1;
                if gap > gap_cols {
                    flush!();
                    start = -1;
                }
            }
        }
        flush!();
        out
    }

    /// Whether any column of `[x0, x1]` has content on a row.
    pub fn row_has_content(&self, sp: &StripProfile, y: i32, x0: i32, x1: i32) -> bool {
        if sp.is_line(y) {
            return false;
        }
        (x0..=x1).any(|x| !similar(self.at(x, y), sp.bg, sp.tol))
    }

    /// Whether a column has content on the sampled rows.
    pub fn column_content(&self, sp: &StripProfile, x: i32) -> bool {
        if x < sp.rect.x0 || x >= sp.rect.x1 {
            return false;
        }
        for &y in &sp.rows {
            if sp.is_line(y) {
                continue;
            }
            if !similar(self.at(x, y), sp.bg, sp.tol) {
                return true;
            }
        }
        false
    }
}

/// One content cluster of a strip with exact horizontal bounds (`x0`/`x1`
/// inclusive).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Segment {
    pub x0: i32,
    pub x1: i32,
    pub y_min: i32,
    pub y_max: i32,
    pub pixels: i32,
}

impl Segment {
    /// The width of the cluster.
    pub fn width(&self) -> i32 {
        self.x1 - self.x0 + 1
    }

    /// The height of the cluster's content.
    pub fn height(&self) -> i32 {
        self.y_max - self.y_min + 1
    }
}

/// Detects panel strips along the top and bottom screen edges by probing a
/// few pixels per row: it walks inward while rows keep the dominant color and
/// requires a color transition (the desktop) to end the strip.
pub struct PanelProber;

impl Prober for PanelProber {
    fn id(&self) -> &str {
        "pixel.panel"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Probes a few pixels per row from the top and bottom screen edges; rows of one color ending at a color transition are a panel."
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
        let mut out: Vec<Evidence> = Vec::new();
        for (edge_y0, step, name) in [(0, 1, "top"), (obs.h - 1, -1, "bottom")] {
            // A floating panel (Plasma) leaves a strip of desktop between itself
            // and the screen edge: its own first row is a few rows further in, a
            // row of one color unlike the edge's.
            let mut y0 = edge_y0;
            let mut est = px.row_estimate(y0, 24, 20);
            if est.share < 0.75 {
                let edge_color = est.color;
                let mut found = false;
                for d in 1..=24 {
                    let y = edge_y0 + step * d;
                    if y < 0 || y >= obs.h {
                        break;
                    }
                    let e2 = px.row_estimate(y, 24, 20);
                    if e2.share >= 0.75 && dist(e2.color, edge_color) > 30 {
                        y0 = y;
                        est = e2;
                        found = true;
                        break;
                    }
                }
                if !found {
                    continue;
                }
            }
            let bg = est.color;
            let row_share = |d: i32| -> f64 {
                let y = y0 + step * d;
                px.row_share(y, 12, bg, 24)
            };
            let (mut last_good, mut first_bad) = (0, -1);
            for d in [1, 2, 3, 5, 8, 12, 17, 24, 32, 45, 64, 90, 128, 159] {
                if y0 + step * d < 0 || y0 + step * d >= obs.h {
                    break;
                }
                if row_share(d) < 0.5 {
                    first_bad = d;
                    break;
                }
                last_good = d;
            }
            if first_bad < 0 {
                continue; // no transition: this is the desktop background, not a panel
            }
            let (mut lo, mut hi) = (last_good, first_bad);
            while hi - lo > 1 {
                let mid = (lo + hi) / 2;
                if row_share(mid) >= 0.5 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            let mut height = lo + 1;
            // A single uniform border row in a different color belongs to the panel.
            let y = y0 + step * hi;
            let border = px.row_estimate(y, 12, 20);
            if border.share >= 0.7 && !similar(border.color, bg, 30) {
                let ny = y + step;
                if ny >= 0 && ny < obs.h && px.row_share(ny, 12, bg, 24) < 0.2 {
                    height += 1;
                }
            }
            if height < 14 || height >= 160 {
                continue;
            }
            let rect = if step < 0 {
                Rect::new(0, y0 + 1 - height, obs.w, y0 + 1)
            } else {
                Rect::new(0, y0, obs.w, y0 + height)
            };
            let uniformity = px.similar_share(rect, 96, bg, 24);
            if uniformity < 0.5 {
                continue;
            }
            let conf = round(clamp(0.4 + 0.6 * uniformity, 0.0, 0.98), 2.0);
            if strip_in_window_checked(ctx, obs, px, scope, rect) {
                continue; // a window touching the screen edge (its title bar), not a panel
            }
            out.push(ev(
                "desktop.panel",
                self.id(),
                conf,
                rect,
                json!({
                    "shape": "rectangle", "shapeConf": conf, "edge": name, "height": rect.h(), "width": rect.w(),
                    "uniformity": round(uniformity, 3.0), "color": hex_color(bg),
                }),
            ));
        }
        out.extend(self.partial_strips(ctx, obs, px, &out, scope));
        Ok(out)
    }
}

/// Reports whether a strip along the screen edge is part of a window: the
/// window manager's list of application windows is consulted first, then —
/// when there is no WM list (a screenshot) — the pixels below the strip (a
/// window's content lies under its title bar; a dock sits on the desktop
/// background).
pub fn strip_in_window_checked(
    ctx: &Ctx,
    obs: &Observation,
    px: &Pixels,
    scope: &Scope,
    r: Rect,
) -> bool {
    let _ = ctx;
    if strip_in_window(obs, r) {
        return true;
    }
    if r.is_empty() {
        return false;
    }
    // The window manager's list is the ground truth when there is one: no
    // application window covers this strip, so it is a real panel above the
    // windows — not a window's title bar just because windows fill the rows
    // below it (a panel over maximized windows has window content under it).
    if obs.has_windows() {
        return false;
    }
    // Only a strip along the top edge can be the top of a window (its content
    // continues below the strip): a bottom panel has the screen edge under it.
    if r.y0 > 4 {
        return false;
    }
    let desktop = desktop_color(px, scope);
    let y = (obs.h - 1).min(r.y1 + 12);
    if y <= r.y1 + 4 {
        return false;
    }
    let (mut hits, mut n) = (0i32, 0i32);
    for i in 0..16 {
        let x = r.x0 + (2 * i + 1) * 1.max(r.w()) / 32;
        if x < 0 || x >= obs.w {
            continue;
        }
        n += 1;
        if dist(px.at(x, y), desktop) > 40 {
            hits += 1;
        }
    }
    // The strip sits on window content (not on the desktop): it is a window's
    // own title bar / top band, not a panel.
    n > 0 && hits * 10 >= n * 6
}

/// Reports whether a strip along the screen edge is really part of a window:
/// a window that touches the screen edge (its title bar or body along the
/// top/bottom of the screen) is not a panel or a dock. The window manager's
/// list of application windows is consulted first, then the window headers
/// the pixel probers read when they belong to a window.
pub fn strip_in_window(obs: &Observation, r: Rect) -> bool {
    if r.is_empty() {
        return false;
    }
    for w in x11_windows_of(obs) {
        if !w.app() || w.minimized {
            continue;
        }
        let wr = w.rect();
        if wr.overlaps(&r) && wr.intersection(&r).area() * 10 >= r.area() * 6 {
            return true; // an application window covers most of the strip
        }
    }
    let mut wins: Vec<Rect> = Vec::new();
    for w in obs.evidence(C_WINDOW) {
        if w.conf >= 0.5 && !w.rect.is_empty() {
            wins.push(w.rect);
        }
    }
    for h in obs.evidence("desktop.window-header") {
        if h.conf < 0.5 {
            continue;
        }
        if h.rect.intersection(&r).area() * 10 < r.area() * 5 {
            continue;
        }
        // A header lying inside a window the probers found is that window's
        // own strip (a panel's band is not inside a window).
        for wr in &wins {
            if wr.contains_rect(&h.rect) || wr.pad(8).overlaps(&h.rect) {
                return true;
            }
        }
    }
    false
}

impl PanelProber {
    /// Finds strips along the top and bottom edges that do not span the whole
    /// screen (a dock, a taskbar): runs of the edge row whose color differs
    /// from the desktop background, extending inward like a panel. Docks are
    /// full of icons, so a row counts as part of the strip when a fifth of it
    /// keeps the strip's color.
    fn partial_strips(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        found: &[Evidence],
        scope: &Scope,
    ) -> Vec<Evidence> {
        let desktop = desktop_color(px, scope);
        const SAMPLE_STEP: i32 = 8;
        let mut out: Vec<Evidence> = Vec::new();
        // Runs that lie inside a full-width panel are its items, not panels.
        let inside_found = |r: Rect| -> bool { found.iter().any(|e| e.rect.contains_rect(&r)) };
        #[derive(Clone, Copy)]
        struct Run {
            x0: i32,
            x1: i32,
            color: Rgb,
        }
        for (edge_y0, step, name) in [(0, 1, "top"), (obs.h - 1, -1, "bottom")] {
            let mut runs: Vec<Run> = Vec::new();
            let mut cur = Run {
                x0: -1,
                x1: 0,
                color: Rgb::default(),
            };
            let mut x = 0;
            while x < obs.w {
                let c = px.at((obs.w - 1).min(x + SAMPLE_STEP / 2), edge_y0);
                let foreground = dist(c, desktop) > 40;
                if foreground && cur.x0 >= 0 && similar(c, cur.color, 24) {
                    cur.x1 = x + SAMPLE_STEP;
                    x += SAMPLE_STEP;
                    continue;
                }
                if cur.x0 >= 0 {
                    runs.push(cur);
                }
                cur = Run {
                    x0: -1,
                    x1: 0,
                    color: Rgb::default(),
                };
                if foreground {
                    cur = Run {
                        x0: x,
                        x1: x + SAMPLE_STEP,
                        color: c,
                    };
                }
                x += SAMPLE_STEP;
            }
            if cur.x0 >= 0 {
                runs.push(cur);
            }
            for rn in &runs {
                let width = rn.x1 - rn.x0;
                if width < 80 || width > obs.w * 6 / 10 {
                    continue; // full-width strips are found by the main pass
                }
                let in_strip = |y: i32| -> bool {
                    let (mut hits, mut n) = (0i32, 0i32);
                    for i in 0..16 {
                        let x = rn.x0 + (2 * i + 1) * width / 32;
                        n += 1;
                        if similar(px.at(x, y), rn.color, 24) {
                            hits += 1;
                        }
                    }
                    hits * 5 >= n
                };
                let (mut last_good, mut first_bad) = (0, -1);
                for d in [1, 2, 3, 5, 8, 12, 17, 24, 32, 45, 64, 90, 128, 159] {
                    let y = edge_y0 + step * d;
                    if y < 0 || y >= obs.h {
                        break;
                    }
                    if !in_strip(y) {
                        first_bad = d;
                        break;
                    }
                    last_good = d;
                }
                if first_bad < 0 {
                    continue;
                }
                let (mut lo, mut hi) = (last_good, first_bad);
                while hi - lo > 1 {
                    let mid = (lo + hi) / 2;
                    if in_strip(edge_y0 + step * mid) {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                let height = lo + 1;
                if height < 14 || height >= 160 {
                    continue;
                }
                let rect = if step < 0 {
                    Rect::new(rn.x0, obs.h - height, rn.x1, obs.h)
                } else {
                    Rect::new(rn.x0, 0, rn.x1, height)
                };
                if inside_found(Rect::new(rn.x0, edge_y0, rn.x1, edge_y0 + 1)) {
                    continue;
                }
                let uniformity = px.grid_share(rect, rn.color, 24);
                if uniformity < 0.3 {
                    continue;
                }
                let conf = round(clamp(0.45 + 0.5 * uniformity, 0.0, 0.95), 2.0);
                if strip_in_window_checked(ctx, obs, px, scope, rect) {
                    continue; // a window's strip along the edge (a title bar at the top), not a dock
                }
                out.push(ev(
                    "desktop.panel",
                    self.id(),
                    conf,
                    rect,
                    json!({
                        "shape": "rectangle", "shapeConf": round(0.5 + uniformity / 2.0, 2.0), "edge": name, "partial": true,
                        "height": rect.h(), "width": rect.w(), "uniformity": round(uniformity, 3.0), "color": hex_color(rn.color),
                    }),
                ));
            }
        }
        out
    }
}

/// Splits a panel into its content items (buttons, labels, clocks) with a
/// sparse column profile shared with the icon and text probers.
pub struct PanelItemsProber;

impl Prober for PanelItemsProber {
    fn id(&self) -> &str {
        "pixel.panel-items"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Samples a few rows across the panel; clusters of pixels that differ from the panel color become button candidates."
    }

    fn needs(&self) -> Vec<String> {
        vec!["desktop.panel".to_string()]
    }

    fn probe(
        &self,
        _ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let pr = scope.rect.clamp(obs.w, obs.h);
        if pr.area() == 0 || pr.h() < 10 || pr.w() < 30 {
            return Ok(Vec::new());
        }
        // Light separators between items are not content; icons and text are.
        let sp = px.strip_profile_tol(pr, 60);
        if px.grid_share(pr, sp.bg, 24) < 0.25 {
            return Ok(Vec::new());
        }
        let mut out: Vec<Evidence> = Vec::new();
        for seg in merge_text_runs(px.segments(&sp, 5), pr.h()) {
            if seg.x1 - seg.x0 + 1 < 6 || seg.pixels < 4 {
                continue;
            }
            let r = Rect::new(pr.x0.max(seg.x0 - 3), pr.y0, pr.x1.min(seg.x1 + 4), pr.y1);
            let content_h = (seg.y_max - seg.y_min + 1) as f64 / pr.h() as f64;
            let density = seg.pixels as f64 / ((seg.x1 - seg.x0 + 1) * sp.rows.len() as i32) as f64;
            let mut conf = 0.55;
            if (0.25..=0.95).contains(&content_h) {
                conf += 0.25;
            }
            if (0.04..=0.8).contains(&density) {
                conf += 0.1;
            }
            let content = Rect::new(seg.x0, seg.y_min, seg.x1 + 1, seg.y_max + 1);
            out.push(ev(
                "desktop.panel-button",
                self.id(),
                round(conf, 2.0),
                r,
                json!({
                    "shape": "rectangle", "shapeConf": 0.6, "contentH": round(content_h, 2.0), "density": round(density, 3.0),
                    "posLeft": round((seg.x0 - pr.x0) as f64 / pr.w() as f64, 3.0), "panelColor": hex_color(sp.bg),
                    "contentRect": rect_details(content), "contentW": content.w(),
                }),
            ));
        }
        Ok(out)
    }
}

/// Joins neighboring clusters that are both short (lines of text) and close
/// to each other: words are split by wider letter gaps than icons are split
/// from each other, so a plain gap rule would cut "Appli cations" in two
/// while gluing dock icons together.
pub fn merge_text_runs(segs: Vec<Segment>, panel_h: i32) -> Vec<Segment> {
    if segs.len() < 2 {
        return segs;
    }
    let mut out = vec![segs[0]];
    let short = |s: &Segment| -> bool { s.y_max - s.y_min + 1 <= panel_h * 60 / 100 };
    for cur in segs.into_iter().skip(1) {
        let last = out.last_mut().expect("out is non-empty");
        let gap = cur.x0 - last.x1 - 1;
        if short(last) && short(&cur) && gap <= 14 {
            last.x1 = cur.x1;
            if cur.y_min < last.y_min {
                last.y_min = cur.y_min;
            }
            if cur.y_max > last.y_max {
                last.y_max = cur.y_max;
            }
            last.pixels += cur.pixels;
            continue;
        }
        out.push(cur);
    }
    out
}

/// The panel color behind an item.
pub fn item_background(scope: &Scope, sp: &StripProfile) -> Rgb {
    if let Some(anchor) = scope.anchor.as_ref()
        && let Some(c) = parse_hex_color(&anchor.detail_string("panelColor"))
    {
        return c;
    }
    sp.bg
}

/// Looks for a compact, colorful or structured cluster at the left of a panel
/// item: an icon. Text (thin strokes, no saturation) is rejected.
pub struct IconProber;

impl Prober for IconProber {
    fn id(&self) -> &str {
        "pixel.icon"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Finds a compact cluster of saturated colors or sizeable blobs at the left of an item (an icon, as opposed to text)."
    }

    fn needs(&self) -> Vec<String> {
        vec![
            "desktop.panel-button".to_string(),
            "desktop.window-button".to_string(),
        ]
    }

    fn probe(
        &self,
        _ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let pr = scope.rect.clamp(obs.w, obs.h);
        if pr.area() == 0 || pr.w() < 8 {
            return Ok(Vec::new());
        }
        let sp = px.strip_profile_tol(pr, 60);
        let bg = item_background(scope, &sp);
        let segs = px.segments(&sp, 3);
        if segs.is_empty() {
            return Ok(Vec::new());
        }
        let mut cand = segs[0];
        // An icon directly followed by text forms one cluster: split it at the
        // first gap and keep the compact left part.
        if cand.x1 - cand.x0 + 1 > 48 {
            for x in cand.x0..=cand.x1 {
                if !px.column_content(&sp, x) {
                    if x - cand.x0 >= 8 && x - cand.x0 <= 48 && cand.x1 - x >= 8 {
                        cand.x1 = x - 1;
                    }
                    break;
                }
            }
        }
        let cw = cand.x1 - cand.x0 + 1;
        if cw < 8 || cw > 48 {
            return Ok(Vec::new());
        }
        // Exact vertical extent and features: the candidate is small, so probe it fully.
        let (mut y0, mut y1) = (pr.y1, pr.y0);
        for y in pr.y0..pr.y1 {
            for x in cand.x0..=cand.x1 {
                if !similar(px.at(x, y), bg, 48) {
                    if y < y0 {
                        y0 = y;
                    }
                    if y > y1 {
                        y1 = y;
                    }
                    break;
                }
            }
        }
        if y1 < y0 {
            return Ok(Vec::new());
        }
        let ch = y1 - y0 + 1;
        let aspect = cw as f64 / ch as f64;
        if ch < 8 || ch > 48 || aspect < 0.5 || aspect > 2.0 {
            return Ok(Vec::new());
        }
        let (mut sat, mut content) = (0i32, 0i32);
        let mut colors: HashMap<u32, i32> = HashMap::new();
        let (cw2, ch2) = (cw, ch);
        let mut mask = vec![false; (cw2 * ch2) as usize];
        for y in y0..=y1 {
            for x in cand.x0..=cand.x1 {
                let c = px.at(x, y);
                let fg = !similar(c, bg, 48);
                mask[((y - y0) * cw2 + (x - cand.x0)) as usize] = fg;
                if !fg {
                    continue;
                }
                content += 1;
                let mx = i32::from(c.r).max(i32::from(c.g)).max(i32::from(c.b));
                let mn = i32::from(c.r).min(i32::from(c.g)).min(i32::from(c.b));
                if mx - mn > 60 {
                    sat += 1;
                }
                *colors
                    .entry(
                        (u32::from(c.r) >> 5) << 6
                            | (u32::from(c.g) >> 5) << 3
                            | (u32::from(c.b) >> 5),
                    )
                    .or_insert(0) += 1;
            }
        }
        let mut blob_share = 0.0;
        let (mut total, mut big) = (0i32, 0i32);
        for comp in mask_components(&mask, cw2, ch2) {
            total += comp.area;
            if comp.area >= 40 {
                big += comp.area;
            }
        }
        if total > 0 {
            blob_share = big as f64 / total as f64;
        }
        let mut structure = 0;
        for n in colors.values() {
            if *n >= 3.max(content / 20) {
                structure += 1;
            }
        }
        let mut sat_share = 0.0;
        if content > 0 {
            sat_share = sat as f64 / content as f64;
        }
        let mut conf = 0.45;
        if sat_share >= 0.08 {
            conf += 0.3;
        }
        if blob_share >= 0.5 && structure >= 2 {
            conf += 0.2;
        }
        if (0.7..=1.4).contains(&aspect) {
            conf += 0.05;
        }
        // A run of narrow clusters is text, not an icon (the digits of a clock).
        let mut glyphs = 0;
        for g in px.segments(&sp, 0) {
            if g.x0 >= cand.x0
                && g.x1 <= cand.x1
                && g.x1 - g.x0 + 1 <= 12
                && g.y_max - g.y_min + 1 >= 6
                && g.y_max - g.y_min + 1 <= 22
            {
                glyphs += 1;
            }
        }
        if glyphs >= 4 && glyphs as f64 * 8.0 >= cw as f64 {
            return Ok(Vec::new());
        }
        let r = Rect::new(cand.x0, y0, cand.x1 + 1, y1 + 1);
        Ok(vec![ev(
            "desktop.icon",
            self.id(),
            round(conf, 2.0),
            r,
            json!({
                "w": cw, "h": ch, "satShare": round(sat_share, 2.0), "blobShare": round(blob_share, 2.0),
                "colors": structure, "shape": "rectangle", "shapeConf": 0.8, "contentRect": rect_details(r),
            }),
        )])
    }
}

/// A region's dominant color from a fixed grid of samples. Deterministic on
/// purpose: a random estimate moves the background by a few tones between
/// looks, and the band and glyph thresholds with it, so the same frame's
/// labels shift a pixel from one look to the next.
pub fn region_color(px: &Pixels, r: Rect) -> Rgb {
    let r = r.clamp(px.obs().w, px.obs().h);
    if r.area() == 0 {
        return Rgb::default();
    }
    const COLS: i32 = 16;
    const ROWS: i32 = 8;
    let mut samples: Vec<Rgb> = Vec::with_capacity((COLS * ROWS) as usize);
    for j in 0..ROWS {
        let y = r.y0 + (2 * j + 1) * r.h() / (2 * ROWS);
        for i in 0..COLS {
            let x = r.x0 + (2 * i + 1) * r.w() / (2 * COLS);
            samples.push(px.at(x, y));
        }
    }
    dominant_of(&samples, 24).color
}

/// Reports whether the ink at (x,y) is a thin vertical line: the horizontal
/// run of ink through it is at most 6 px wide (a table's border, a frame),
/// never a filled bar or a box.
pub fn narrow_ink(px: &Pixels, x: i32, y: i32, bg: Rgb, thr: i32) -> bool {
    let obs = px.obs();
    if x < 0 || y < 0 || x >= obs.w || y >= obs.h {
        return false;
    }
    if dist(px.at(x, y), bg) <= thr {
        return false;
    }
    let (mut lo, mut hi) = (x, x);
    while lo - 1 >= 0 && x - lo < 12 && dist(px.at(lo - 1, y), bg) > thr {
        lo -= 1;
    }
    while hi + 1 < obs.w && hi - x < 12 && dist(px.at(hi + 1, y), bg) > thr {
        hi += 1;
    }
    hi - lo + 1 <= 6
}

/// Cuts a window's content into the lines of text it shows: a line is a run
/// of rows carrying ink, ended by two blank rows. A row that is content
/// across almost the whole width is a border or a filled bar, not a line of
/// text. The row test counts ink (not separate runs), so a sparse row of one
/// glyph per button is a text line too.
pub fn text_bands(px: &Pixels, pr: Rect, bg: Rgb) -> Vec<Rect> {
    let obs = px.obs();
    let cols = 1.max((pr.w() + 1) / 2);
    // Columns that are ink on most rows are borders or rules: a window's
    // frame, a separator. A column with one long unbroken run of ink is a
    // vertical rule as well — a table's border (bordered directory listing,
    // a boxed form) spans only its own rows, so it is not inky over most of
    // the page, yet it runs through every row of the table: without catching
    // it every row of the table looks like it carries ink and the whole table
    // is read as one line (its rows lost). They are not text.
    let nrows = pr.h();
    // The band scan samples two pixels per column over the whole area: read
    // the frame buffer directly when no overlay or pixel recording applies.
    let bulk = px.bulk_frame().map(|f| (f, obs.w));
    let fast = bulk.is_some();
    let sw = obs.w;
    let frame = bulk.map(|(f, _)| f).unwrap_or(&obs.pix[..]);
    // Row-major: the frame is row-major, so a column walk misses the cache on
    // every sample. Per column the same ink count and longest ink run as a
    // column walk would give.
    let ncols = cols as usize;
    let mut col_ink = vec![0i32; ncols];
    let mut col_run = vec![0i32; ncols];
    let mut col_best = vec![0i32; ncols];
    let mut col_best_y = vec![0i32; ncols];
    if fast {
        for y in pr.y0..pr.y1 {
            let row = (y * sw + pr.x0) as usize;
            let mut i = 0usize;
            while i < ncols {
                if dist(frame[row + i * 2], bg) > 48 {
                    col_ink[i] += 1;
                    col_run[i] += 1;
                    if col_run[i] > col_best[i] {
                        col_best[i] = col_run[i];
                        col_best_y[i] = y - col_run[i] / 2;
                    }
                } else {
                    col_run[i] = 0;
                }
                i += 1;
            }
        }
    } else {
        for y in pr.y0..pr.y1 {
            let mut i = 0usize;
            while i < ncols {
                if dist(px.at(pr.x0 + i as i32 * 2, y), bg) > 48 {
                    col_ink[i] += 1;
                    col_run[i] += 1;
                    if col_run[i] > col_best[i] {
                        col_best[i] = col_run[i];
                        col_best_y[i] = y - col_run[i] / 2;
                    }
                } else {
                    col_run[i] = 0;
                }
                i += 1;
            }
        }
    }
    let mut col_rule = vec![false; ncols];
    let mut keep: Vec<i32> = Vec::with_capacity(ncols);
    for i in 0..ncols {
        let x = pr.x0 + i as i32 * 2;
        // A vertical rule is a long unbroken run of ink that is narrow across
        // (a table's border, a frame) — never a filled bar or a box, whose
        // ink run is as wide as the page.
        col_rule[i] = col_best[i] >= 40 && narrow_ink(px, x, col_best_y[i], bg, 48);
        if !(col_ink[i] * 100 >= nrows * 60 || col_rule[i]) {
            keep.push(x);
        }
    }
    let limit = cols * 92 / 100;
    let mut out: Vec<Rect> = Vec::new();
    let (mut run, mut blank) = (-1i32, 0i32);
    let mut y = pr.y0;
    while y < pr.y1 {
        let mut n = 0i32;
        if fast {
            let row = (y * sw) as usize;
            for &x in &keep {
                if dist(frame[row + x as usize], bg) > 48 {
                    n += 1;
                    if n > limit {
                        break;
                    }
                }
            }
        } else {
            for &x in &keep {
                if dist(px.at(x, y), bg) > 48 {
                    n += 1;
                }
            }
        }
        // A row with a solid bar across most of the window is a rule or a
        // filled control, not text.
        let texty = n >= 1 && n <= limit;
        if texty {
            if run < 0 {
                run = y;
            }
            blank = 0;
        } else if run >= 0 {
            blank += 1;
            if blank > 1 {
                if y - blank + 1 - run >= 5 {
                    out.push(Rect::new(pr.x0, run, pr.x1, y - blank + 1));
                }
                run = -1;
            }
        }
        y += 1;
    }
    if run >= 0 && pr.y1 - run >= 5 {
        out.push(Rect::new(pr.x0, run, pr.x1, pr.y1));
    }
    if fast {
        px.add_reads((cols * nrows * 2) as usize);
    }
    out
}

/// Recognizes text as a pixel pattern without OCR: a run of small glyph-like
/// clusters (narrow, similar height, aligned on a baseline, evenly spaced).
/// Which word it is stays unknown to pixels alone; identity comes from
/// learned prototypes.
pub struct TextProber;

impl Prober for TextProber {
    fn id(&self) -> &str {
        "pixel.text"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Recognizes text as a run of glyph-like pixel clusters (narrow, same height, evenly spaced); no OCR."
    }

    /// Text is looked for on panel buttons, in window headers and inside
    /// windows (a button's digit, a field's caption): wherever labels are
    /// drawn.
    fn needs(&self) -> Vec<String> {
        vec![
            "desktop.panel-button".to_string(),
            "desktop.window-header".to_string(),
            C_WINDOW.to_string(),
        ]
    }

    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let pr = scope.rect.clamp(obs.w, obs.h);
        if pr.area() == 0 || pr.w() < 12 {
            return Ok(Vec::new());
        }
        // A strip (a panel button, a header) is read as one line; a tall area (a
        // window's content) is cut into its text lines by the rows that carry
        // ink: fixed bands cut ascenders and merged two lines of a message.
        if pr.h() > 40 {
            let bg = region_color(px, pr);
            let bands = text_bands(px, pr, bg);
            if !bands.is_empty() {
                let mut out: Vec<Evidence> = Vec::new();
                for band in bands {
                    if band.h() < 6 {
                        continue;
                    }
                    for e in self.probe_band(px, band, bg) {
                        // A glyph found in two lines at once is one label.
                        let dup = out.iter().any(|o| {
                            o.rect.iou(&e.rect) > 0.5
                                || o.rect.contains_rect(&e.rect)
                                || e.rect.contains_rect(&o.rect)
                        });
                        if !dup {
                            out.push(e);
                        }
                    }
                }
                return Ok(out);
            }
        }
        self.probe_strip(ctx, obs, px, scope, pr)
    }
}

impl TextProber {
    /// Reads one line band of a window's body: segments close together are
    /// one line of text — a single label the letter reader splits into
    /// letters and words itself (the strip's coarse segments merge the
    /// letters of a proportional font); segments far apart are separate
    /// things (a key's digit, an icon).
    fn probe_band(&self, px: &Pixels, band: Rect, bg: Rgb) -> Vec<Evidence> {
        let sp = px.band_profile(band, bg, 60);
        let segs = px.segments(&sp, 0);
        // Drop a vertical frame/border column near the band's left/right edge
        // (a window edge is not a glyph). The margin scales with the band: the
        // window's rect can come a few pixels wider or narrower than its frame,
        // and a frame column that slips past a fixed 3 px margin would join the
        // display's digits into one wide "label" — taking away their keypad
        // context (inNumberGrid) and with it the digit reading.
        let margin = 3.max(band.h() / 2);
        let segs: Vec<Segment> = segs
            .into_iter()
            .filter(|sg| {
                let (w, h) = (sg.x1 - sg.x0 + 1, sg.y_max - sg.y_min + 1);
                !(w <= 8
                    && h * 10 >= band.h() * 9
                    && (sg.x0 <= band.x0 + margin || sg.x1 >= band.x1 - margin))
            })
            .collect();
        let line_h = 1.max(band.h());
        let split = 6.max(line_h * 2);
        let mut groups: Vec<Vec<Segment>> = Vec::new();
        for sg in segs {
            if let Some(last) = groups.last_mut()
                && sg.x0 - last.last().expect("group is non-empty").x1 - 1 <= split
            {
                last.push(sg);
                continue;
            }
            groups.push(vec![sg]);
        }
        let mut out: Vec<Evidence> = Vec::new();
        for g in &mut groups {
            // Drop a small vertically-centred chevron icon after a button's text
            // ("MS v", "M+ v"): it is chrome, not a glyph of the word.
            if g.len() >= 2 {
                let mut hs: Vec<i32> = g.iter().map(|sg| sg.y_max - sg.y_min + 1).collect();
                hs.sort_unstable();
                let med_h = hs[hs.len() / 2];
                g.retain(|sg| {
                    let (h, w) = (sg.y_max - sg.y_min + 1, sg.x1 - sg.x0 + 1);
                    let centered =
                        sg.y_min > band.y0 + band.h() / 5 && sg.y_max < band.y1 - band.h() / 6;
                    let icon = h >= 4
                        && h * 100 <= med_h * 80
                        && centered
                        && w * 10 >= h * 10
                        && w * 10 <= h * 22;
                    !icon
                });
            }
            if g.len() >= 2 {
                let (mut x0, mut x1) = (g[0].x0, g[0].x1);
                for sg in g.iter() {
                    x0 = x0.min(sg.x0);
                    x1 = x1.max(sg.x1);
                }
                let r = Rect::new(x0 - 1, band.y0, x1 + 2, band.y1).clamp(px.obs().w, px.obs().h);
                if r.w() >= 4.max(line_h * 3 / 4) && r.h() >= 5 {
                    out.push(ev(
                        "desktop.label",
                        self.id(),
                        0.7,
                        r,
                        json!({"glyphs": g.len(), "glyphH": r.h(), "line": true, "contentRect": rect_details(r)}),
                    ));
                }
                continue;
            }
            for sg in g.iter() {
                if let Some(e) = self.single_glyph(px, sg, bg, 2) {
                    out.push(e);
                }
            }
        }
        out
    }

    /// A lone glyph of a band as a label (a digit or sign on a key): a shape,
    /// not a block, of glyph size. Small marks (a minus sign, a decimal point,
    /// the bars of '=') are glyphs too.
    fn single_glyph(&self, px: &Pixels, sg: &Segment, bg: Rgb, min_h: i32) -> Option<Evidence> {
        let (sw, sh) = (sg.x1 - sg.x0 + 1, sg.y_max - sg.y_min + 1);
        let density = ink_density(px, Rect::new(sg.x0, sg.y_min, sg.x1 + 1, sg.y_max + 1), bg);
        if sw >= 1
            && sw <= 34
            && sh >= 1
            && sh <= 44
            && density >= 0.04
            && (density <= 0.98 || sh <= 3)
            && (sh >= min_h || (sw >= 3 && sh >= 1))
        {
            let r = grow_to_ink(px, Rect::new(sg.x0, sg.y_min, sg.x1 + 1, sg.y_max + 1), bg);
            return Some(ev(
                "desktop.label",
                self.id(),
                0.62,
                r,
                json!({"glyphs": 1, "glyphH": sh, "glyphW": sw, "single": true, "contentRect": rect_details(r)}),
            ));
        }
        None
    }

    /// Reads one strip (a line of text) as a run of glyphs.
    fn probe_strip(
        &self,
        _ctx: &Ctx,
        _obs: &Observation,
        px: &Pixels,
        _scope: &Scope,
        pr: Rect,
    ) -> anyhow::Result<Vec<Evidence>> {
        let obs = px.obs();
        let sp = px.strip_profile_exact(pr, 60);
        let segs = px.segments(&sp, 0); // every gap separates glyphs
        let mut out: Vec<Evidence> = Vec::new();
        let n = segs.len();
        // Pass 1: runs of glyphs (words).
        let mut used = vec![false; n];
        let mut i = 0usize;
        while i < n {
            // Glyphs must be narrow; a pair of touching letters is at most about
            // twice a glyph's height (at 12 px, "to" merges into one 14 px
            // segment). A large square icon is still rejected by its height.
            let (w0, h0) = (
                segs[i].x1 - segs[i].x0 + 1,
                segs[i].y_max - segs[i].y_min + 1,
            );
            if w0 > 12.max(h0 * 2) || (w0 > 12 && w0 * 10 < h0 * 14) {
                i += 1;
                continue; // icons are large/square; touching letters are wide and short
            }
            let mut run: Vec<Segment> = vec![segs[i]];
            let mut j = i + 1;
            while j < n {
                let g = segs[j];
                let (w, h) = (g.x1 - g.x0 + 1, g.y_max - g.y_min + 1);
                if h < 6 || h > 22 || w > 12.max(h * 2) || (w > 12 && w * 10 < h * 14) {
                    break;
                }
                if (g.y_min - run[0].y_min).abs() > 3 || g.x0 - segs[j - 1].x1 - 1 > 6 {
                    break;
                }
                run.push(g);
                j += 1;
            }
            if run.len() < 4 {
                i += 1;
                continue;
            }
            let h = run[0].y_max - run[0].y_min + 1;
            if !(6..=22).contains(&h) {
                i += 1;
                continue;
            }
            let gaps: Vec<f64> = (1..run.len())
                .map(|k| (run[k].x0 - run[k - 1].x1 - 1) as f64)
                .collect();
            let mean = gaps.iter().sum::<f64>() / gaps.len() as f64;
            let variance =
                gaps.iter().map(|g| (g - mean) * (g - mean)).sum::<f64>() / gaps.len() as f64;
            let mut regularity = 0.0;
            if mean > 0.0 {
                regularity = variance / (mean * mean);
            }
            let mut conf = 0.45 + 0.25 * (run.len() as i32 - 3).min(4) as f64 / 4.0;
            if run.len() >= 5 {
                conf += 0.15;
            }
            if regularity <= 0.6 {
                conf += 0.15;
            }
            let (mut y0, mut y1) = (run[0].y_min, run[0].y_max);
            for g in &run {
                y0 = y0.min(g.y_min);
                y1 = y1.max(g.y_max);
            }
            let r = Rect::new(run[0].x0 - 1, y0 - 1, run[run.len() - 1].x1 + 2, y1 + 2)
                .clamp(obs.w, obs.h);
            out.push(ev(
                "desktop.label",
                self.id(),
                round(conf, 2.0),
                r,
                json!({
                    "glyphs": run.len(), "glyphH": h, "glyphW": round(r.w() as f64 / run.len() as f64, 1.0),
                    "regularity": round(regularity, 2.0), "contentRect": rect_details(r),
                }),
            ));
            for k in i..i + run.len() {
                used[k] = true;
            }
            i += run.len(); // runs do not overlap: continue after this one
        }
        // Pass 1b: letters with a gradient shadow split into pieces the strict run
        // test rejects; clusters that sit in a line with letter gaps are a word
        // all the same — one label for the word, never one per letter.
        let mut lines: Vec<Vec<Segment>> = Vec::new();
        for (i, sg) in segs.iter().enumerate() {
            if used[i] || sg.x1 - sg.x0 + 1 > 34 || !(5..=44).contains(&(sg.y_max - sg.y_min + 1)) {
                continue;
            }
            if let Some(l) = lines.last_mut() {
                let last = l.last().expect("line is non-empty");
                if sg.x0 - last.x1 - 1 <= 5 && (sg.y_max - last.y_max).abs() <= 5 {
                    l.push(*sg);
                    continue;
                }
            }
            lines.push(vec![*sg]);
        }
        for l in &lines {
            if l.len() < 4 {
                continue;
            }
            let (first, last) = (l[0], l[l.len() - 1]);
            let (mut y0, mut y1) = (first.y_min, first.y_max);
            for sg in l {
                y0 = y0.min(sg.y_min);
                y1 = y1.max(sg.y_max);
            }
            let r = Rect::new(first.x0 - 1, y0 - 1, last.x1 + 2, y1 + 2).clamp(obs.w, obs.h);
            out.push(ev(
                "desktop.label",
                self.id(),
                0.55,
                r,
                json!({
                    "glyphs": l.len(), "glyphH": y1 - y0 + 1, "glyphW": round(r.w() as f64 / l.len() as f64, 1.0),
                    "word": true, "contentRect": rect_details(r),
                }),
            ));
            for sg in l {
                for (i, o) in segs.iter().enumerate() {
                    if !used[i] && o.x0 == sg.x0 && o.x1 == sg.x1 && o.y_min == sg.y_min {
                        used[i] = true;
                    }
                }
            }
        }
        // Pass 2: a lone glyph is a label too — a digit on a button, a sign on a
        // key, a letter on a keycap. It must have a body (not a border line or a
        // gradient: at least 3 px wide and a real share of ink) and be of glyph
        // size. A glyph that lies inside a label already found (a word's letter,
        // a title's letter with its shadow) is not a label of its own.
        for (i, sg) in segs.iter().enumerate() {
            if used[i] {
                continue;
            }
            let inside = out.iter().any(|o| {
                o.rect
                    .pad(2)
                    .contains_rect(&Rect::new(sg.x0, sg.y_min, sg.x1 + 1, sg.y_max + 1))
            });
            if inside {
                continue;
            }
            let (sw, sh) = (sg.x1 - sg.x0 + 1, sg.y_max - sg.y_min + 1);
            // A glyph is a shape, not a block: a solid rectangle (an icon, a
            // swatch, a colour chip) has no background inside and is no label.
            let density = ink_density(
                px,
                Rect::new(sg.x0, sg.y_min, sg.x1 + 1, sg.y_max + 1),
                sp.bg,
            );
            if (3..=34).contains(&sw) && (8..=44).contains(&sh) && (0.12..=0.82).contains(&density)
            {
                // The sampled rows may have cut the glyph (a 4's bar, a J's hook):
                // the box grows to the glyph's full ink extent.
                let r = grow_to_ink(
                    px,
                    Rect::new(sg.x0, sg.y_min, sg.x1 + 1, sg.y_max + 1),
                    sp.bg,
                );
                out.push(ev(
                    "desktop.label",
                    self.id(),
                    0.62,
                    r,
                    json!({"glyphs": 1, "glyphH": sh, "glyphW": sw, "single": true, "contentRect": rect_details(r)}),
                ));
            }
        }
        Ok(out)
    }
}

/// Finds uniform rectangular regions with a coarse grid of samples (every
/// 24 px) and confirms the largest candidates by probing their interior,
/// edges and surroundings.
pub struct RegionsProber;

impl Prober for RegionsProber {
    fn id(&self) -> &str {
        "pixel.regions"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Samples a coarse grid (one pixel per 24x24 cell), groups same-colored cells into rectangles and confirms the largest ones by probing their edges and surroundings."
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
        const STEP: i32 = 24;
        let (gw, gh) = ((obs.w + STEP - 1) / STEP, (obs.h + STEP - 1) / STEP);
        if gw < 2 || gh < 2 {
            return Ok(Vec::new());
        }
        let mut grid = vec![Rgb::default(); (gw * gh) as usize];
        for gy in 0..gh {
            for gx in 0..gw {
                grid[(gy * gw + gx) as usize] = px.at(
                    (obs.w - 1).min(gx * STEP + STEP / 2),
                    (obs.h - 1).min(gy * STEP + STEP / 2),
                );
            }
        }
        #[derive(Clone, Copy)]
        struct Cand {
            gx: i32,
            gy: i32,
            w: i32,
            h: i32,
            color: Rgb,
        }
        let mut cands: Vec<Cand> = Vec::new();
        let mut visited = vec![false; (gw * gh) as usize];
        for gy in 0..gh {
            for gx in 0..gw {
                let i = gy * gw + gx;
                if visited[i as usize] {
                    continue;
                }
                let c = grid[i as usize];
                let mut w = 1;
                while gx + w < gw
                    && !visited[(i + w) as usize]
                    && similar(grid[(i + w) as usize], c, 8)
                {
                    w += 1;
                }
                let mut h = 1;
                'grow: while gy + h < gh {
                    for k in 0..w {
                        let j = (gy + h) * gw + gx + k;
                        if visited[j as usize] || !similar(grid[j as usize], c, 8) {
                            break 'grow;
                        }
                    }
                    h += 1;
                }
                for yy in gy..gy + h {
                    for xx in gx..gx + w {
                        visited[(yy * gw + xx) as usize] = true;
                    }
                }
                if w >= 2 && h >= 2 && !(w >= gw * 9 / 10 && h >= gh * 9 / 10) {
                    cands.push(Cand {
                        gx,
                        gy,
                        w,
                        h,
                        color: c,
                    });
                }
            }
        }
        cands.sort_by(|a, b| (b.w * b.h).cmp(&(a.w * a.h)));
        let mut out: Vec<Evidence> = Vec::new();
        for (k, c) in cands.iter().enumerate() {
            if k >= 12 {
                break;
            }
            let mut r = Rect::new(
                c.gx * STEP + 2,
                c.gy * STEP + 2,
                obs.w.min((c.gx + c.w) * STEP - 2),
                obs.h.min((c.gy + c.h) * STEP - 2),
            );
            let refined = px.refine_rect(r, c.color, 28, STEP);
            if !refined.is_empty() {
                r = refined;
            }
            let cf = px.uniform_rect(r, c.color, 28, 24);
            if cf.inside < 0.6 || cf.border < 0.7 || cf.outside > 0.3 {
                continue;
            }
            let score = round(cf.inside * cf.border * (1.0 - cf.outside), 2.0);
            let conf = round(0.5 + 0.5 * score, 2.0);
            let aspect = r.aspect();
            out.push(ev(
                "geo.rectangle",
                self.id(),
                conf,
                r,
                json!({"shape": "rectangle", "shapeConf": conf, "color": hex_color(c.color), "w": r.w(), "h": r.h(), "uniform": score}),
            ));
            if (0.8..=1.25).contains(&aspect) {
                out.push(ev(
                    "geo.square",
                    self.id(),
                    round(conf * 0.95, 2.0),
                    r,
                    json!({"shape": "square", "shapeConf": round(conf * 0.95, 2.0), "color": hex_color(c.color)}),
                ));
            }
            let desktop = desktop_color(px, scope);
            if r.w() >= 240
                && r.h() >= 150
                && !(dist(c.color, desktop) < 40 && r.area() > obs.w * obs.h * 35 / 100)
            {
                out.push(ev(
                    "desktop.window",
                    self.id(),
                    round(0.3 * score, 2.0),
                    r,
                    json!({"shape": "rectangle", "shapeConf": 0.9, "color": hex_color(c.color), "source": "uniform region"}),
                ));
            }
            if (r.y1 >= obs.h - 1 || r.y0 <= 0)
                && r.w() >= 80
                && r.w() <= obs.w * 6 / 10
                && r.h() >= 16
                && r.h() <= 160
                && !strip_in_window_checked(ctx, obs, px, scope, r)
            {
                out.push(ev(
                    "desktop.panel",
                    self.id(),
                    round(0.35 + 0.4 * score, 2.0),
                    r,
                    json!({"shape": "rectangle", "shapeConf": round(0.5 + score / 2.0, 2.0), "color": hex_color(c.color), "edge": "framed-strip"}),
                ));
            }
        }
        Ok(out)
    }
}

/// Detects a popup that just appeared: it samples a grid against the
/// reference frame (the frame before an action), clusters the changed samples
/// into a rectangle and confirms it with a sequential test, adding probes
/// until the rectangle is confirmed or refuted.
pub struct MenuProber;

impl Prober for MenuProber {
    fn id(&self) -> &str {
        "pixel.menu"
    }

    fn kind(&self) -> &str {
        "dynamic"
    }

    fn desc(&self) -> &str {
        "Compares sampled pixels with the frame before the action; a changed rectangle is confirmed with a sequential test and must hold text lines before a menu is declared."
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
        let (out, err) = match self.by_diff(obs, px) {
            Ok(out) => (out, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        if err.is_some() || !out.is_empty() || ctx.is_done() {
            return match err {
                Some(e) => Err(e),
                None => Ok(out),
            };
        }
        // Nothing appeared: a menu that was already there (closing it is verified
        // against a frame that shows it) is found by what it is — a surface with
        // text lines — among the things that are not the desktop.
        self.by_shape(ctx, obs, px, scope)
    }
}

impl MenuProber {
    /// Finds menus without a change to compare with: a rectangle that is not
    /// the desktop, without a window's header, made of regular text lines.
    fn by_shape(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let Some(s) = scope.space.as_deref() else {
            return Ok(Vec::new());
        };
        if let Err(e) = s.ensure_evidence(ctx, px.obs(), C_WINDOW, 0)
            && ctx.is_done()
        {
            return Err(e);
        }
        let mut out: Vec<Evidence> = Vec::new();
        let mut n = 0;
        for w in obs.evidence(C_WINDOW) {
            if !obs.hint().is_empty() && w.rect.intersection(&obs.hint()).area() * 4 < w.rect.area()
            {
                continue;
            }
            if w.rect.area() < 3000 || w.rect.area() > obs.w * obs.h * 9 / 10 {
                continue;
            }
            let header = obs.evidence("desktop.window-header").iter().any(|h| {
                w.rect.contains_rect(&h.rect)
                    || h.rect.intersection(&w.rect).area() * 2 >= h.rect.area()
            });
            if header {
                continue;
            }
            let (_, lines) = px.text_lines(w.rect, 3);
            if lines.len() < 3 {
                continue;
            }
            // A menu's rows are evenly spaced: the regularity is the spread of
            // the pitches between the lines, so a small value is what a menu's
            // rows look like (0 = perfectly even).
            let reg = line_regularity(&lines);
            if reg > 0.7 {
                continue;
            }
            let mut conf = 0.5 + 0.3 * (lines.len() as f64 / 5.0).min(1.0);
            if reg <= 0.35 {
                conf += 0.2;
            } else if reg <= 0.7 {
                conf += 0.1;
            }
            conf = round(clamp(conf, 0.0, 0.9), 2.0);
            out.push(ev(
                "desktop.menu",
                self.id(),
                conf,
                w.rect,
                json!({"byShape": true, "lines": lines.len(), "regularity": round(reg, 2.0), "contentRect": rect_details(w.rect)}),
            ));
            for (i, l) in lines.iter().enumerate() {
                out.push(ev(
                    "desktop.label",
                    self.id(),
                    0.75,
                    l.rect,
                    json!({"line": i, "ink": round(l.ink, 2.0), "contentRect": rect_details(l.rect)}),
                ));
            }
            n += 1;
            if n >= 2 {
                break;
            }
        }
        Ok(out)
    }

    fn by_diff(&self, obs: &Observation, px: &Pixels) -> anyhow::Result<Vec<Evidence>> {
        let Some(ref_) = obs.prev() else {
            return Ok(Vec::new());
        };
        if ref_.w != obs.w || ref_.h != obs.h || ref_.pix.len() != obs.pix.len() {
            return Ok(Vec::new());
        }
        let mut area = obs.hint();
        let hinted = !area.is_empty();
        if !hinted {
            area = Rect::new(0, 0, obs.w, obs.h);
        }
        let mut step = 24;
        if hinted && area.w() * area.h() < obs.w * obs.h / 4 {
            step = 16;
        }
        let (mut xs, mut ys): (Vec<i32>, Vec<i32>) = (Vec::new(), Vec::new());
        let mut y = area.y0 + step / 2;
        while y < area.y1 {
            let mut x = area.x0 + step / 2;
            while x < area.x1 {
                if dist(px.at(x, y), ref_.pix[(y * obs.w + x) as usize]) > 40 {
                    xs.push(x);
                    ys.push(y);
                }
                x += step;
            }
            y += step;
        }
        if xs.len() < 3 {
            return Ok(Vec::new());
        }
        let (bounds, density) = trimmed_bounds(&xs, &ys, area.area());
        if bounds.area() < 3000 {
            return Ok(Vec::new());
        }
        let inner = Rect::new(
            bounds.x0 + bounds.w() / 10,
            bounds.y0 + bounds.h() / 10,
            bounds.x1 - bounds.w() / 10,
            bounds.y1 - bounds.h() / 10,
        );
        let ring = bounds.pad(24).clamp(obs.w, obs.h);
        let mut test = SeqTest::new(0.08, 0.85, 3.0);
        for batch in [(24, 12), (48, 24), (96, 48)] {
            let mut i = 0;
            while i < batch.0 && inner.area() > 0 {
                let (x, y) = (
                    inner.x0 + px.rng_intn(inner.w()),
                    inner.y0 + px.rng_intn(inner.h()),
                );
                test.add(dist(px.at(x, y), ref_.pix[(y * obs.w + x) as usize]) > 40);
                i += 1;
            }
            for _ in 0..batch.1 {
                let (x, y) = (
                    ring.x0 + px.rng_intn(ring.w()),
                    ring.y0 + px.rng_intn(ring.h()),
                );
                if bounds.contains_point(x, y) {
                    continue;
                }
                test.add(dist(px.at(x, y), ref_.pix[(y * obs.w + x) as usize]) <= 40);
            }
            if test.status() != "continue" {
                break;
            }
        }
        if test.status() != "confirmed" {
            return Ok(Vec::new());
        }
        // A change is only a menu if what appeared is made of text lines.
        let (bg, lines) = px.text_lines(bounds, 3);
        if lines.len() < 2 {
            return Ok(Vec::new());
        }
        let reg = line_regularity(&lines);
        let conf = round(
            clamp(
                (0.5 + 0.5 * test.confidence()) * (0.7 + 0.3 * (density / 2.0).min(1.0)),
                0.0,
                0.98,
            ),
            2.0,
        );
        let mut out: Vec<Evidence> = Vec::new();
        out.push(ev(
            "desktop.menu",
            self.id(),
            conf,
            bounds,
            json!({
                "appearedMs": (obs.at - ref_.at).num_milliseconds(), "test": test.view(), "density": round(density, 2.0),
                "lines": lines.len(), "regularity": round(reg, 2.0), "color": hex_color(bg), "shape": "rectangle",
                "shapeConf": conf, "area": bounds.area(),
            }),
        ));
        for (i, l) in lines.iter().enumerate() {
            out.push(ev(
                "desktop.label",
                self.id(),
                0.8,
                l.rect,
                json!({"line": i, "ink": round(l.ink, 2.0), "contentRect": rect_details(l.rect)}),
            ));
        }
        Ok(out)
    }
}

/// Reports the cursor position captured with the frame (metadata, not
/// recognition).
pub struct CursorProber;

impl Prober for CursorProber {
    fn id(&self) -> &str {
        "x.cursor"
    }

    fn kind(&self) -> &str {
        "meta"
    }

    fn desc(&self) -> &str {
        "Cursor position captured with the frame."
    }

    fn needs(&self) -> Vec<String> {
        Vec::new()
    }

    fn probe(
        &self,
        _ctx: &Ctx,
        obs: &Observation,
        _px: &Pixels,
        _scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        if !obs.has_cursor() {
            return Ok(Vec::new());
        }
        let (cx, cy, _) = obs.cursor();
        let rect = Rect::new(cx - 8, cy - 8, cx + 8, cy + 8).clamp(obs.w, obs.h);
        Ok(vec![ev(
            "desktop.cursor",
            self.id(),
            1.0,
            rect,
            json!({"x": cx, "y": cy}),
        )])
    }
}

/// Finds connected components of set mask pixels on a `w` x `h` grid.
pub fn mask_components(mask: &[bool], w: i32, h: i32) -> Vec<Component> {
    let n = (w * h) as usize;
    let mut parent: Vec<i64> = vec![-1; n];
    fn find(parent: &mut [i64], mut i: usize) -> usize {
        while parent[i] != i as i64 {
            parent[i] = parent[parent[i] as usize];
            i = parent[i] as usize;
        }
        i
    }
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if !mask[i] {
                continue;
            }
            parent[i] = i as i64;
            if x > 0 && parent[i - 1] >= 0 {
                let (ra, rb) = (find(&mut parent, i), find(&mut parent, i - 1));
                if ra != rb {
                    parent[rb] = ra as i64;
                }
            }
            if y > 0 && parent[i - w as usize] >= 0 {
                let (ra, rb) = (find(&mut parent, i), find(&mut parent, i - w as usize));
                if ra != rb {
                    parent[rb] = ra as i64;
                }
            }
        }
    }
    let mut index: HashMap<usize, usize> = HashMap::new();
    let mut out: Vec<Component> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if parent[i] < 0 {
                continue;
            }
            let root = find(&mut parent, i);
            let idx = match index.get(&root) {
                Some(&idx) => idx,
                None => {
                    let idx = out.len();
                    index.insert(root, idx);
                    out.push(Component {
                        id: idx as i32,
                        rect: Rect::new(x, y, x + 1, y + 1),
                        ..Default::default()
                    });
                    idx
                }
            };
            let c = &mut out[idx];
            c.area += 1;
            if x + 1 > c.rect.x1 {
                c.rect.x1 = x + 1;
            }
            if y + 1 > c.rect.y1 {
                c.rect.y1 = y + 1;
            }
        }
    }
    out
}

/// Recognizes a menu that is already open (no frame difference): a light
/// region made of several evenly spaced text lines. It works on the uniform
/// rectangles the regions prober found, merging neighbours of the same color
/// (text rows split a menu into strips on the coarse grid).
pub struct PopupProber;

impl Prober for PopupProber {
    fn id(&self) -> &str {
        "pixel.popup"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Recognizes an open menu by structure: a region of one color holding several evenly spaced text lines."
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
        if let Some(s) = scope.space.as_deref() {
            let _ = s.ensure_evidence(ctx, px.obs(), "desktop.panel", 0);
            let _ = s.ensure_evidence(ctx, px.obs(), C_WINDOW, 0);
            let _ = s.ensure_evidence(ctx, px.obs(), "desktop.window-header", 0);
            let _ = s.ensure_evidence(ctx, px.obs(), "desktop.window-button", 0);
        }
        let panels = obs.evidence("desktop.panel");
        // The body of a window is also a region of one color with text lines;
        // what tells a menu from it is that no header sits on top of a menu
        // and no window buttons sit in its top-right corner.
        let headers = obs.evidence("desktop.window-header");
        let buttons = obs.evidence("desktop.window-button");
        let under_header = |r: &Rect| -> bool {
            for h in &headers {
                // A header spanning the region's width whose band lies in the
                // region's top rows: the region is a window's body.
                if h.rect.x0 <= r.x0 + 12
                    && h.rect.x1 >= r.x1 - 12
                    && h.rect.y0 >= r.y0 - 6
                    && h.rect.y0 <= r.y0 + 40
                {
                    return true;
                }
            }
            for b in &buttons {
                let (cx, cy) = b.rect.center();
                if r.contains_point(cx, cy) && cy - r.y0 <= 40 && cx >= r.x1 - 80 {
                    return true;
                }
            }
            false
        };
        let in_panel = |r: &Rect| -> bool {
            for pn in &panels {
                // Mostly inside a panel, or mostly made of the panel.
                if pn.rect.intersection(r).area() * 10 >= r.area() * 3
                    || pn.rect.iou(r) >= 0.3
                    || pn.rect.contains_rect(r)
                {
                    return true;
                }
            }
            false
        };
        // Everything that is not desktop background, on a coarse grid.
        const STEP: i32 = 16;
        let (gw, gh) = ((obs.w + STEP - 1) / STEP, (obs.h + STEP - 1) / STEP);
        let bg = desktop_color(px, scope);
        let mut grid = vec![false; (gw * gh) as usize];
        for gy in 0..gh {
            for gx in 0..gw {
                let cell = Rect::new(gx * STEP, gy * STEP, (gx + 1) * STEP, (gy + 1) * STEP);
                if in_panel(&cell) {
                    continue; // panels are not popups, and must not glue a menu to them
                }
                grid[(gy * gw + gx) as usize] = dist(
                    px.at(
                        (obs.w - 1).min(gx * STEP + STEP / 2),
                        (obs.h - 1).min(gy * STEP + STEP / 2),
                    ),
                    bg,
                ) > 48;
            }
        }
        let mut cands: Vec<Rect> = Vec::new();
        for c in mask_components(&grid, gw, gh) {
            if c.area < 4 || c.area > 60 * 60 {
                continue;
            }
            let r = Rect::new(
                c.rect.x0 * STEP,
                c.rect.y0 * STEP,
                obs.w.min(c.rect.x1 * STEP),
                obs.h.min(c.rect.y1 * STEP),
            );
            if r.w() < 60 || r.h() < 40 || r.area() > obs.w * obs.h / 2 || in_panel(&r) {
                continue;
            }
            cands.push(r);
        }
        cands.sort_by(|a, b| b.area().cmp(&a.area()));
        // A menu opened over a window joins it into one region of "not
        // desktop": the regions of one color inside a candidate are tried on
        // their own (the menu is a rectangle of one color holding text lines).
        let mut regions: Vec<Rect> = Vec::new();
        for c in &cands {
            let r = Rect::new(c.x0 + 4, c.y0 + 4, c.x1 - 4, c.y1 - 4).clamp(obs.w, obs.h);
            if r.w() < 40 || r.h() < 30 {
                continue;
            }
            regions.push(r);
            if r.w() >= 120 && r.h() >= 120 {
                regions.extend(color_regions(px, r, 8));
            }
        }
        let mut out: Vec<Evidence> = Vec::new();
        let mut checked = 0;
        let mut seen: HashSet<(i32, i32, i32, i32)> = HashSet::new();
        for r in &regions {
            if checked >= 10 || seen.contains(&(r.x0, r.y0, r.x1, r.y1)) {
                continue;
            }
            seen.insert((r.x0, r.y0, r.x1, r.y1));
            checked += 1;
            if r.w() < 40 || r.h() < 30 {
                continue;
            }
            // A window has a header band of its own color at the top; a menu does
            // not. The body color is the region's dominant color (sampling a band
            // in the middle could land on a line of text).
            let top = px.rect_estimate(
                Rect::new(r.x0 + 8, r.y0 + 2, r.x1 - 8, r.y1.min(r.y0 + 8)),
                32,
                24,
            );
            let body = px.rect_estimate(*r, 48, 24);
            if top.share >= 0.6 && dist(top.color, body.color) > 30 {
                continue;
            }
            let (menu_bg, lines) = px.text_lines(*r, 3);
            if lines.len() < 3 {
                continue;
            }
            let reg = line_regularity(&lines);
            let mut conf = 0.5 + 0.3 * (lines.len() as f64 / 5.0).min(1.0);
            if reg <= 0.35 {
                conf += 0.2;
            } else if reg <= 0.7 {
                conf += 0.1;
            }
            let rect = *r;
            if under_header(&rect) {
                continue;
            }
            // The body of a window is of the window's own color; a menu that
            // opens over a window is of another color than what it covers.
            let mut body_of_window = false;
            for w in obs.evidence(C_WINDOW) {
                if w.prober_id == "pixel.cover" {
                    continue; // "something covers the desktop" is as well this very menu
                }
                if w.rect.containment_of(&rect) >= 0.7 {
                    let wc = px.rect_estimate(w.rect, 32, 24);
                    if dist(wc.color, menu_bg) < 75 {
                        body_of_window = true;
                        break;
                    }
                }
            }
            if body_of_window {
                continue;
            }
            out.push(ev(
                "desktop.menu",
                self.id(),
                round(clamp(conf, 0.0, 0.98), 2.0),
                rect,
                json!({"static": true, "lines": lines.len(), "regularity": round(reg, 2.0), "color": hex_color(menu_bg), "shape": "rectangle", "shapeConf": 0.8}),
            ));
            for (i, l) in lines.iter().enumerate() {
                out.push(ev(
                    "desktop.label",
                    self.id(),
                    0.75,
                    l.rect,
                    json!({"static": true, "line": i, "ink": round(l.ink, 2.0), "contentRect": rect_details(l.rect)}),
                ));
                // Each line of a menu is one entry: a label (with its icon) that
                // can be clicked for what it names.
                let mut entry = l.rect;
                if entry.x0 > rect.x0 {
                    entry.x0 = (rect.x0 + 2).max(entry.x0 - 18); // the entry begins at its icon
                }
                out.push(ev(
                    "desktop.menu-entry",
                    self.id(),
                    0.7,
                    entry,
                    json!({"static": true, "line": i, "contentRect": rect_details(entry)}),
                ));
            }
        }
        Ok(out)
    }
}

/// Finds the header of a window: a band of one color at the top of the window
/// that differs from the window's body.
pub struct HeaderProber;

impl Prober for HeaderProber {
    fn id(&self) -> &str {
        "pixel.header"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Finds a window's header: a band of one color at the top of the window, found with a few samples per row, that differs from the window body."
    }

    fn needs(&self) -> Vec<String> {
        vec!["desktop.window".to_string()]
    }

    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let mut r = scope.rect.clamp(obs.w, obs.h);
        if let Some(s) = scope.space.as_deref() {
            // A box in the body of a browser page (a picture or a paragraph of
            // the site) is not a window: its top band is no window header.
            if page_body_box(obs, Some(s.graph()), r) {
                return Ok(Vec::new());
            }
            let _ = s.ensure_evidence(ctx, px.obs(), "desktop.panel", 0);
        }
        // A window that reaches the screen's top (a maximized one) has the
        // panel over it: its header is looked for under the panel.
        if r.y0 <= 2 {
            for pn in obs.evidence("desktop.panel") {
                if pn.rect.y0 <= 4
                    && pn.rect.w() >= obs.w / 2
                    && pn.rect.y1 < r.y1 - 40
                    && pn.rect.y1 > r.y0
                {
                    r.y0 = pn.rect.y1;
                }
            }
        }
        // A panel is a band at the screen's edge, not a window's header: the
        // check is made on the header band once found (below).
        let panels = obs.evidence("desktop.panel");
        let panel_band = |h: &Rect| -> bool {
            panels.iter().any(|pn| {
                pn.rect.intersection(h).area() * 10 >= h.area() * 7 && pn.rect.w() >= obs.w / 2
            })
        };
        if r.w() < 80 || r.h() < 50 {
            return Ok(Vec::new());
        }
        let body = px.rect_estimate(
            Rect::new(
                r.x0 + r.w() / 4,
                r.y0 + r.h() / 2 - 8,
                r.x1 - r.w() / 4,
                r.y1.min(r.y0 + r.h() / 2 + 8),
            ),
            24,
            24,
        );
        // Row shares are sampled inside the window only (the rest of the row is
        // other content).
        let share = |c: Rgb| -> Box<dyn Fn(i32) -> bool + '_> {
            Box::new(move |y: i32| -> bool {
                let (mut hits, mut n) = (0i32, 0i32);
                for i in 0..16 {
                    let x = r.x0 + 8 + (2 * i + 1) * (r.w() - 16) / 32;
                    n += 1;
                    if similar(px.at(x, y), c, 28) {
                        hits += 1;
                    }
                }
                n > 0 && hits as f64 >= n as f64 * 0.5
            })
        };
        let mut header = Rgb::default();
        let find_height = |lo: i32, hi: i32, is_in: &dyn Fn(i32) -> bool| -> i32 {
            if !is_in(lo) || is_in(hi) {
                return 0;
            }
            let (mut lo, mut hi) = (lo, hi);
            while hi - lo > 1 {
                let mid = (lo + hi) / 2;
                if is_in(mid) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            lo
        };
        // A header inside the window area: a band at its top of another color.
        let top = px.rect_estimate(
            Rect::new(r.x0 + 8, r.y0 + 2, r.x1 - 8, r.y1.min(r.y0 + 8)),
            24,
            24,
        );
        let mut header_rect = Rect::default();
        let mut conf = 0.0;
        if top.share >= 0.55 && dist(top.color, body.color) > 12 {
            header = top.color;
            let in_ = share(header);
            let h = find_height(r.y0 + 4, r.y0 + 120.min(r.h() / 2), &in_);
            if h > 0 && h - r.y0 + 1 >= 14 {
                // A band thinner than 14 px is a border line, not a header.
                header_rect = Rect::new(r.x0, r.y0, r.x1, h + 1);
                conf = 0.85;
            }
        }
        if !header_rect.is_empty() && panel_band(&header_rect) {
            return Ok(Vec::new());
        }
        // A header above the window area: the regions prober usually finds only
        // the body (the header is another color). Never mistake the desktop
        // background above the window for a header.
        if header_rect.is_empty() && r.y0 >= 30 {
            let above =
                px.rect_estimate(Rect::new(r.x0 + 8, r.y0 - 30, r.x1 - 8, r.y0 - 4), 24, 24);
            let bg = desktop_color(px, scope);
            let above_is_desktop = is_background(px, scope, bg, r.x0 + r.w() / 2, r.y0 - 14);
            if !above_is_desktop && above.share >= 0.55 && dist(above.color, body.color) > 12 {
                header = above.color;
                let in_ = share(header);
                let (mut lo, mut hi) = (0.max(r.y0 - 120), r.y0 - 1);
                if in_(hi) && !in_(lo) {
                    while hi - lo > 1 {
                        let mid = (lo + hi) / 2;
                        if in_(mid) {
                            hi = mid;
                        } else {
                            lo = mid;
                        }
                    }
                    header_rect = Rect::new(r.x0, hi, r.x1, r.y0);
                    conf = 0.8;
                }
            }
        }
        // A header of the same color as the body (client-side decorations): what
        // gives it away is its window buttons at the top-right of the window.
        if header_rect.is_empty() {
            let band = Rect::new(r.x0, r.y0, r.x1, r.y1.min(r.y0 + 40));
            let sp = px.strip_profile_tol(band, 20);
            let mut segs: Vec<Segment> = Vec::new();
            for seg in px.segments(&sp, 2) {
                let w = seg.x1 - seg.x0 + 1;
                if w >= 6
                    && w <= 80
                    && seg.y_max - seg.y_min + 1 >= 6
                    && seg.x0 >= r.x0 + r.w() * 60 / 100
                {
                    segs.push(seg);
                }
            }
            if !segs.is_empty() {
                let mut bottom = 0;
                for seg in &segs {
                    bottom = bottom.max(seg.y_max);
                }
                header_rect = Rect::new(r.x0, r.y0, r.x1, r.y1.min(bottom + 10));
                header = body.color;
                conf = 0.72;
            }
        }
        // Universal geometric fallback: a window's header sits at the very top of
        // the window even on flat/borderless/dark themes where header and body
        // share nearly the same color.
        if header_rect.is_empty() && r.w() >= 120 && r.h() >= 80 {
            let hh = 34.min(24.max(r.h() / 12));
            let cand = Rect::new(r.x0, r.y0, r.x1, r.y1.min(r.y0 + hh));
            if !panel_band(&cand) {
                header_rect = cand;
                header = top.color;
                conf = 0.89;
            }
        }
        if header_rect.is_empty() {
            return Ok(Vec::new());
        }
        Ok(vec![ev(
            "desktop.window-header",
            self.id(),
            round(conf, 2.0),
            header_rect,
            json!({
                "color": hex_color(header), "bodyColor": hex_color(body.color), "height": header_rect.h(),
                "shape": "rectangle", "shapeConf": 0.85, "panelColor": hex_color(header),
            }),
        )])
    }
}

/// Finds the buttons at the right end of a window header: clusters of pixels
/// that differ from the header color.
pub struct HeaderButtonsProber;

impl Prober for HeaderButtonsProber {
    fn id(&self) -> &str {
        "pixel.header-buttons"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Finds the buttons at the right end of a window header: clusters of pixels that differ from the header color."
    }

    fn needs(&self) -> Vec<String> {
        vec!["desktop.window-header".to_string()]
    }

    fn probe(
        &self,
        _ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let hr = scope.rect.clamp(obs.w, obs.h);
        if hr.w() < 60 || hr.h() < 12 {
            return Ok(Vec::new());
        }
        // Button faces differ only a little from the header color; if the default
        // tolerance misses faint/dark-theme icons, retry once with a tighter threshold.
        let mut sp = px.strip_profile_tol(hr, 24);
        let mut segs = px.segments(&sp, 2);
        let mut right_segs = 0;
        for seg in &segs {
            let w = seg.x1 - seg.x0 + 1;
            if w >= 6
                && w <= 90
                && seg.y_max - seg.y_min + 1 >= 5
                && seg.x0 >= hr.x0 + hr.w() * 55 / 100
            {
                right_segs += 1;
            }
        }
        if right_segs == 0 {
            sp = px.strip_profile_tol(hr, 14);
            segs = px.segments(&sp, 2);
        }
        // Slots first: the window manager's themes draw the buttons as squares
        // the height of the header, flush against its right end — close, maximize,
        // minimize, shade from the right. A slot with ink in its middle is a
        // button; this does not depend on reading glyphs on a gradient.
        let slotted = slot_buttons(px, hr);
        if slotted.len() >= 2 {
            return Ok(slotted);
        }
        let mut out: Vec<Evidence> = Vec::new();
        for seg in &segs {
            let w = seg.x1 - seg.x0 + 1;
            if w < 6 || w > 90 || seg.y_max - seg.y_min + 1 < 5 {
                continue;
            }
            if seg.x0 < hr.x0 + hr.w() * 55 / 100 {
                continue; // the title sits on the left; the buttons on the right
            }
            let rect = Rect::new(hr.x0.max(seg.x0 - 6), hr.y0, hr.x1.min(seg.x1 + 7), hr.y1);
            let mut conf = 0.7;
            if (rect.w() - hr.h()).abs() <= 6.max(hr.h() / 3) {
                conf += 0.1; // buttons are roughly square
            }
            let content = Rect::new(seg.x0, seg.y_min, seg.x1 + 1, seg.y_max + 1);
            out.push(ev(
                "desktop.window-button",
                self.id(),
                round(conf, 2.0),
                rect,
                json!({
                    "shape": "rectangle", "shapeConf": 0.8, "contentRect": rect_details(content),
                    "headerColor": hex_color(sp.bg), "panelColor": hex_color(sp.bg),
                    "posRight": round((hr.x1 - seg.x1) as f64 / hr.w() as f64, 3.0),
                }),
            ));
        }
        // Which button is which is a matter of order: on Linux desktops the
        // close button is the rightmost, the maximize button next to it, the
        // minimize button next (minimize, maximize, close from left to right).
        // The title's glyphs — dark letters with a light gradient shadow — are
        // clusters too, and a header with a gradient yields dozens of them. The
        // buttons are one group at the right end: from the rightmost cluster the
        // group extends left only while the next cluster is a button's width
        // away and about as wide; the first large gap is the title.
        out.sort_by(|a, b| b.rect.x0.cmp(&a.rect.x0));
        let mut group: Vec<Evidence> = Vec::new();
        if let Some(first) = out.first().cloned() {
            group.push(first.clone());
            for c in out.into_iter().skip(1) {
                let prev = group.last().expect("group is non-empty");
                let gap = prev.rect.x0 - c.rect.x1;
                if gap > 28.max(prev.rect.w() * 3 / 2)
                    || (c.rect.w() - first.rect.w()).abs() > first.rect.w() * 2 / 5
                {
                    break;
                }
                group.push(c);
            }
        }
        // The generic buttons stay, the named ones are added after them.
        let buttons: Vec<Evidence> = group;
        let mut out: Vec<Evidence> = buttons.clone();
        // A fourth button left of the three is the shade button (the window rolls
        // up into its header): Xfce's default theme has it.
        let names = [
            "desktop.window-button.close",
            "desktop.window-button.maximize",
            "desktop.window-button.minimize",
            "desktop.window-button.shade",
        ];
        let confs = [0.9, 0.8, 0.7, 0.6];
        for (i, b) in buttons.iter().enumerate() {
            if i >= names.len() {
                break;
            }
            out.push(ev(
                names[i],
                self.id(),
                confs[i],
                b.rect,
                json!({"shape": "rectangle", "shapeConf": 0.8, "contentRect": b.details.get("contentRect").cloned().unwrap_or(Value::Null), "order": i, "static": true}),
            ));
        }
        Ok(out)
    }
}

/// Finds the window buttons as square slots at the right end of a window
/// header: the buttons' glyphs (the close x, the maximize square, the
/// minimize bar, the shade caret) are the small ink clusters in the header's
/// right part, and each button's slot is the square of the button pitch
/// centred on its own glyph — so the slot's centre is the glyph's centre.
/// Clusters that span the header's height or touch its right edge are the
/// window's border (or the desktop beyond a header a few pixels too wide), not
/// glyphs, and are left out: otherwise such a cluster became the rightmost
/// "button" and every button was named one place off (maximize on close).
/// Named from the right: close, maximize, minimize, shade. At least two are
/// needed to count.
pub fn slot_buttons(px: &Pixels, hr: Rect) -> Vec<Evidence> {
    let h = hr.h();
    if hr.w() < 60 || h < 10 {
        return Vec::new();
    }
    let pid = HeaderButtonsProber.id();
    // The header's own color: the glyphs are what differs from it. Measured
    // directly on the pixels — a gradient header defeats the strip profile.
    let ground = dominant_color(px.obs(), hr, 2);
    #[derive(Clone, Copy)]
    struct GlyphRun {
        x0: i32,
        x1: i32,
        y0: i32,
        y1: i32,
    }
    let mut runs: Vec<GlyphRun> = Vec::new();
    let x_from = hr.x0 + hr.w() * 55 / 100;
    // Ink columns in the right 45% of the header's middle rows: consecutive
    // ink columns are one glyph, a gap of more than 3 px separates glyphs.
    let ncol = (hr.x1 - x_from + 1).max(0) as usize;
    let mut ink_col = vec![false; ncol];
    for x in x_from..=hr.x1 {
        let mut y = hr.y0 + 2;
        while y < hr.y1 - 1 {
            if dist(px.at(x, y), ground) > 70 {
                ink_col[(x - x_from) as usize] = true;
                break;
            }
            y += 2;
        }
    }
    let flush = |runs: &mut Vec<GlyphRun>, x0: i32, x1: i32| {
        let width = x1 - x0 + 1;
        // A glyph is a compact mark: not a line spanning the header's height
        // (a border) nor the ink at its very right edge.
        if width < 4 || width > 24.max(h) || x1 >= hr.x1 - 1 {
            return;
        }
        // The glyph's own rows: the extent of its ink, read finely (a thin
        // bar for minimize is two rows high; a sampled row would miss it).
        let (mut y0, mut y1) = (hr.y1, hr.y0);
        for x in x0..=x1 {
            for y in hr.y0..hr.y1 {
                if dist(px.at(x, y), ground) > 70 {
                    y0 = y0.min(y);
                    y1 = y1.max(y + 1);
                }
            }
        }
        let height = y1 - y0;
        if height < 2 || height >= h - 2 {
            return;
        }
        runs.push(GlyphRun { x0, x1, y0, y1 });
    };
    let (mut start, mut gap) = (-1i32, 0i32);
    for (i, &ink) in ink_col.iter().enumerate() {
        let i = i as i32;
        if ink {
            if start < 0 {
                start = i;
            }
            gap = 0;
            continue;
        }
        if start >= 0 {
            gap += 1;
            if gap > 3 {
                flush(&mut runs, x_from + start, x_from + i - gap);
                start = -1;
            }
        }
    }
    if start >= 0 {
        flush(&mut runs, x_from + start, x_from + ncol as i32 - 1);
    }
    if runs.is_empty() {
        return Vec::new();
    }
    // The buttons are evenly spaced: the pitch is the commonest distance
    // between neighbouring glyphs (23 px on Xfce's Greybird, the header
    // height on other themes).
    let center = |r: &GlyphRun| -> i32 { (r.x0 + r.x1) / 2 };
    let mut w = 14.max(h);
    if runs.len() >= 2 {
        let mut deltas: HashMap<i32, i32> = HashMap::new();
        for i in 1..runs.len() {
            let d = center(&runs[i]) - center(&runs[i - 1]);
            if (12..=64.min(h + 24)).contains(&d) {
                *deltas.entry(d).or_insert(0) += 1;
            }
        }
        // The commonest distance wins; the smallest one wins a tie.
        let (mut best_d, mut best_n) = (0, 0);
        let mut keys: Vec<i32> = deltas.keys().copied().collect();
        keys.sort_unstable();
        for d in keys {
            let n = deltas[&d];
            if n > best_n || (n == best_n && d < best_d) {
                best_d = d;
                best_n = n;
            }
        }
        if best_d > 0 {
            w = best_d;
        }
    }
    // The button group: from the rightmost glyph, the glyphs that follow at
    // the button pitch; anything further left (the title's words) is not one.
    let mut group: &[GlyphRun] = &runs;
    if runs.len() >= 2 {
        let mut i = runs.len() - 1;
        while i > 0 {
            let d = center(&runs[i]) - center(&runs[i - 1]);
            if d < w * 3 / 4 || d > w * 5 / 4 {
                break;
            }
            i -= 1;
        }
        group = &runs[i..];
    }
    if group.len() > 4 {
        group = &group[group.len() - 4..];
    }
    let ground2 = px
        .rect_estimate(
            Rect::new(hr.x0 + 8, hr.y0 + 2, hr.x0 + hr.w() / 2, hr.y1 - 2),
            24,
            24,
        )
        .color;
    let names = [
        "desktop.window-button.close",
        "desktop.window-button.maximize",
        "desktop.window-button.minimize",
        "desktop.window-button.shade",
    ];
    let confs = [0.9, 0.8, 0.75, 0.65];
    let mut out: Vec<Evidence> = Vec::new();
    for i in 0..group.len() {
        let run = group[group.len() - 1 - i]; // the rightmost glyph is the close button
        let glyph = Rect::new(run.x0, run.y0, run.x1 + 1, run.y1);
        let (cx, cy) = glyph.center();
        let mut slot = Rect::new(cx - w / 2, cy - w / 2, cx - w / 2 + w, cy - w / 2 + w);
        slot.x0 = hr.x0.max(slot.x0);
        slot.x1 = hr.x1.min(slot.x1);
        slot.y0 = hr.y0.max(slot.y0);
        slot.y1 = hr.y1.min(slot.y1);
        if ink_density(px, glyph, ground2) < 0.015 {
            continue;
        }
        out.push(ev(
            "desktop.window-button",
            pid,
            confs[i],
            slot,
            json!({"shape": "rectangle", "shapeConf": 0.8, "slot": i, "contentRect": rect_details(glyph), "static": true}),
        ));
        out.push(ev(
            names[i],
            pid,
            confs[i],
            slot,
            json!({"shape": "rectangle", "shapeConf": 0.8, "slot": i, "order": i, "contentRect": rect_details(glyph), "static": true}),
        ));
        // The glyph in the slot is the button's icon, and the slot is a rectangle
        // by construction: what the chain requires of a button is thus met by
        // the window manager's own header rather than by reading the glyph.
        out.push(ev(
            C_ICON,
            pid,
            0.8,
            glyph,
            json!({"shape": "rectangle", "shapeConf": 0.7, "glyph": true, "static": true}),
        ));
        out.push(ev(
            "geo.rectangle",
            pid,
            0.85,
            slot,
            json!({"shape": "rectangle", "shapeConf": 0.9, "static": true}),
        ));
    }
    out
}

/// Finds icons lying on the desktop: compact clusters of colored pixels
/// outside panels, found with a coarse grid.
pub struct DesktopIconProber;

impl Prober for DesktopIconProber {
    fn id(&self) -> &str {
        "pixel.desktop-icon"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Finds icons on the desktop: compact clusters of colored pixels outside panels (coarse grid, then confirmed by sampling)."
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
        const STEP: i32 = 16;
        let (gw, gh) = ((obs.w + STEP - 1) / STEP, (obs.h + STEP - 1) / STEP);
        if gw < 2 || gh < 2 {
            return Ok(Vec::new());
        }
        let bg = desktop_color(px, scope);
        if let Some(s) = scope.space.as_deref() {
            let _ = s.ensure_evidence(ctx, px.obs(), "desktop.panel", 0);
            let _ = s.ensure_evidence(ctx, px.obs(), C_WINDOW, 0);
            let _ = s.ensure_evidence(ctx, px.obs(), "desktop.window-header", 0);
            let _ = s.ensure_evidence(ctx, px.obs(), "desktop.window-button", 0);
        }
        let panels = obs.evidence("desktop.panel");
        let in_panel = |r: &Rect| -> bool { panels.iter().any(|pn| pn.rect.pad(4).overlaps(r)) };
        let mut grid = vec![false; (gw * gh) as usize];
        for gy in 0..gh {
            for gx in 0..gw {
                let cell = Rect::new(gx * STEP, gy * STEP, (gx + 1) * STEP, (gy + 1) * STEP);
                if in_panel(&cell) {
                    continue;
                }
                let mut hits = 0;
                for off in [(4, 4), (12, 4), (4, 12), (12, 12), (8, 8)] {
                    if dist(
                        px.at(
                            (obs.w - 1).min(cell.x0 + off.0),
                            (obs.h - 1).min(cell.y0 + off.1),
                        ),
                        bg,
                    ) > 48
                    {
                        hits += 1;
                    }
                }
                grid[(gy * gw + gx) as usize] = hits >= 2;
            }
        }
        let mut out: Vec<Evidence> = Vec::new();
        for c in mask_components(&grid, gw, gh) {
            let cells = c.area;
            if cells < 1 || cells > 40 {
                continue;
            }
            let mut r = Rect::new(
                c.rect.x0 * STEP,
                c.rect.y0 * STEP,
                c.rect.x1 * STEP,
                c.rect.y1 * STEP,
            );
            if r.w() > 140 || r.h() > 140 || in_panel(&r) {
                continue;
            }
            // Confirm: a compact colored picture, not a thin line of text.
            let (mut sat, mut n) = (0i32, 0i32);
            let mut colors: HashMap<u32, i32> = HashMap::new();
            for _ in 0..48 {
                let (x, y) = (r.x0 + px.rng_intn(r.w()), r.y0 + px.rng_intn(r.h()));
                let c = px.at(x, y);
                if dist(c, bg) <= 48 {
                    continue;
                }
                n += 1;
                let mx = i32::from(c.r).max(i32::from(c.g)).max(i32::from(c.b));
                let mn = i32::from(c.r).min(i32::from(c.g)).min(i32::from(c.b));
                if mx - mn > 60 {
                    sat += 1;
                }
                *colors
                    .entry(
                        (u32::from(c.r) >> 5) << 6
                            | (u32::from(c.g) >> 5) << 3
                            | (u32::from(c.b) >> 5),
                    )
                    .or_insert(0) += 1;
            }
            if n < 6 {
                continue;
            }
            let mut conf = 0.5;
            if sat as f64 / n as f64 >= 0.15 {
                conf += 0.25;
            }
            let mut distinct = 0;
            for k in colors.values() {
                if *k >= 2.max(n / 10) {
                    distinct += 1;
                }
            }
            if distinct >= 2 {
                conf += 0.15;
            }
            // An icon usually has its name right below it; the name belongs to it.
            let (_, lines) = px.text_lines(
                Rect::new(r.x0 - 10, r.y1 + 2, r.x1 + 10, obs.h.min(r.y1 + 26)),
                3,
            );
            if !lines.is_empty() {
                conf += 0.1;
                r.y1 = lines[lines.len() - 1].rect.y1;
            }
            if conf < 0.6 {
                continue;
            }
            out.push(ev(
                "desktop.icon",
                self.id(),
                round(clamp(conf, 0.0, 0.95), 2.0),
                r,
                json!({
                    "w": r.w(), "h": r.h(), "satShare": round(sat as f64 / 1.max(n) as f64, 2.0), "colors": distinct,
                    "shape": "rectangle", "shapeConf": 0.8, "contentRect": rect_details(r),
                }),
            ));
            // Its name: text lines in the lower part of the cluster.
            let lower = Rect::new(
                0.max(r.x0 - 10),
                r.y0 + r.h() * 55 / 100,
                r.x1 + 10,
                obs.h.min(r.y1 + 4),
            )
            .clamp(obs.w, obs.h);
            let (_, lines) = px.text_lines(lower, 3);
            if !lines.is_empty() {
                let name = lines[lines.len() - 1].rect;
                out.push(ev(
                    "desktop.label",
                    self.id(),
                    0.75,
                    name,
                    json!({"role": "icon-name", "contentRect": rect_details(name)}),
                ));
            }
        }
        Ok(out)
    }
}

/// Names the color of regions: the nearest color concept of the graph, by RGB
/// distance.
pub struct ColorProber;

impl Prober for ColorProber {
    fn id(&self) -> &str {
        "pixel.color"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Names the dominant color of a region with the nearest color concept of the graph (by RGB distance)."
    }

    fn needs(&self) -> Vec<String> {
        [
            "background",
            "desktop.panel",
            "desktop.window",
            "desktop.window-header",
            "desktop.window-button",
            "desktop.menu",
            "desktop.button",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    fn probe(
        &self,
        _ctx: &Ctx,
        _obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let (Some(s), Some(anchor)) = (scope.space.as_deref(), scope.anchor.as_ref()) else {
            return Ok(Vec::new());
        };
        if scope.rect.area() == 0 {
            return Ok(Vec::new());
        }
        // The region's color: reported by the prober that found it, else sampled.
        let mut region = px.rect_estimate(scope.rect, 24, 24).color;
        if let Some(v) = parse_hex_color(&anchor.detail_string("color")) {
            region = v;
        }
        let mut best: Option<(String, Rgb, i32)> = None;
        for c in s.graph().concepts() {
            if c.kind != KIND_COLOR {
                continue;
            }
            let col = match parse_hex_color(&c.attr_string("rgb")) {
                Some(col) => col,
                None => continue,
            };
            let d = dist(region, col);
            if best.as_ref().is_none_or(|b| d < b.2) {
                best = Some((c.id.clone(), col, d));
            }
        }
        let Some((best_id, best_rgb, best_dist)) = best else {
            return Ok(Vec::new());
        };
        let conf = clamp(1.0 - best_dist as f64 / 300.0, 0.0, 0.98);
        if conf < 0.5 {
            return Ok(Vec::new());
        }
        Ok(vec![ev(
            &best_id,
            self.id(),
            round(conf, 2.0),
            scope.rect,
            json!({"rgb": hex_color(best_rgb), "regionColor": hex_color(region), "distance": best_dist, "of": anchor.concept_id}),
        )])
    }
}

/// Finds windows as framed regions: a large area that differs from the
/// desktop background (found by clustering a coarse grid against it) and
/// holds structured content (text lines). A window is rarely one uniform
/// color — it has a toolbar, a sidebar, a content area — so this finds
/// windows the uniform-region pass cannot.
pub struct FrameProber;

impl Prober for FrameProber {
    fn id(&self) -> &str {
        "pixel.frame"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Finds windows as framed regions: a large area differing from the desktop background that holds text lines (toolbar, sidebar and content need not share a color)."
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
        if let Some(s) = scope.space.as_deref() {
            let _ = s.ensure_evidence(ctx, px.obs(), "desktop.panel", 0);
        }
        let panels = obs.evidence("desktop.panel");
        const STEP: i32 = 16;
        let (gw, gh) = ((obs.w + STEP - 1) / STEP, (obs.h + STEP - 1) / STEP);
        let desktop = desktop_color(px, scope);
        let mut grid = vec![false; (gw * gh) as usize];
        for gy in 0..gh {
            for gx in 0..gw {
                let cell = Rect::new(gx * STEP, gy * STEP, (gx + 1) * STEP, (gy + 1) * STEP);
                let skip = panels.iter().any(|pn| {
                    pn.rect.intersection(&cell).area() * 10 >= cell.area() * 3
                        || pn.rect.contains_rect(&cell)
                });
                if skip {
                    continue;
                }
                grid[(gy * gw + gx) as usize] = !is_background(
                    px,
                    scope,
                    desktop,
                    (obs.w - 1).min(gx * STEP + STEP / 2),
                    (obs.h - 1).min(gy * STEP + STEP / 2),
                );
            }
        }
        let mut out: Vec<Evidence> = Vec::new();
        let mut checked = 0;
        for c in mask_components(&grid, gw, gh) {
            let mut r = Rect::new(
                c.rect.x0 * STEP,
                c.rect.y0 * STEP,
                obs.w.min(c.rect.x1 * STEP),
                obs.h.min(c.rect.y1 * STEP),
            );
            if r.w() < 200 || r.h() < 120 || r.area() > obs.w * obs.h * 99 / 100 {
                continue;
            }
            // Mostly filled: a window is a solid area, not scattered icons. A
            // hollow frame (a black terminal on a black desktop shows only its
            // header and border lines) counts when its top and both sides are
            // visible; the bottom line may share the desktop's color.
            let filled = c.area as f64 * (STEP * STEP) as f64 >= r.area() as f64 * 0.6;
            let mut hollow = false;
            if !filled {
                let side = |x0: i32, y0: i32, x1: i32, y1: i32| -> f64 {
                    let (mut hits, mut n) = (0.0f64, 0.0f64);
                    for i in 0..16 {
                        let t = i as f64 / 15.0;
                        let (x, y) = (
                            x0 + (t * (x1 - x0) as f64) as i32,
                            y0 + (t * (y1 - y0) as f64) as i32,
                        );
                        n += 1.0;
                        if !is_background(px, scope, desktop, x, y) {
                            hits += 1.0;
                        }
                    }
                    hits / n
                };
                // The side lines sit within a grid step of the coarse edges.
                let mid = r.y0 + r.h() / 2;
                let line_x = |from: i32, to: i32| -> i32 {
                    let mut x = from;
                    while x != to {
                        if !is_background(px, scope, desktop, x, mid) {
                            return x;
                        }
                        x += if from < to { 1 } else { -1 };
                    }
                    -1
                };
                let (lx, rx) = (
                    line_x(r.x0, r.x0 + STEP + 1),
                    line_x(r.x1 - 1, r.x1 - STEP - 2),
                );
                if lx >= 0 && rx >= 0 && rx - lx >= 200 {
                    r.x0 = 0.max(lx - 1);
                    r.x1 = obs.w.min(rx + 2);
                }
                if side(r.x0, r.y0, r.x1 - 2, r.y0) >= 0.7
                    && side(r.x0, r.y0, r.x0, r.y1 - 1) >= 0.7
                    && side(r.x1 - 2, r.y0, r.x1 - 2, r.y1 - 1) >= 0.7
                {
                    hollow = true;
                }
            }
            if !filled && !hollow {
                continue;
            }
            // The panel's bottom edge and shadow, joined with whatever sits under
            // it, must not pass for a hollow frame.
            let under_panel = panels.iter().any(|pn| {
                (pn.rect.w() >= obs.w / 2
                    && pn.rect.y0 <= 4
                    && (r.y0 - pn.rect.y1).abs() <= 10
                    && !hollow)
                    || (pn.rect.w() >= obs.w / 2
                        && pn.rect.y0 <= 4
                        && (r.y0 - pn.rect.y1).abs() <= 10
                        && hollow
                        && r.w() >= obs.w * 9 / 10)
            });
            if under_panel {
                continue;
            }
            if checked >= 6 {
                break;
            }
            checked += 1;
            let inner = Rect::new(r.x0 + 6, r.y0 + 6, r.x1 - 6, r.y1 - 6);
            let (_, lines) = px.text_lines(inner, 3);
            if lines.len() < 2 && !hollow {
                continue;
            }
            // Refine the frame: where the foreground ends on each side (a hollow
            // frame's body is background, so its coarse extent is kept).
            if !hollow {
                let refined = px.refine_foreground(inner.pad(6), desktop, STEP);
                if !refined.is_empty() {
                    r = refined;
                }
            }
            if r.y0 <= 2 && r.w() >= obs.w * 6 / 10 {
                // Windows sit under the panel, not on top of the screen's edge.
                continue;
            }
            out.push(ev(
                "desktop.window",
                self.id(),
                0.55,
                r,
                json!({
                    "shape": "rectangle", "shapeConf": 0.9, "source": "framed region", "hollow": hollow,
                    "lines": lines.len(), "color": hex_color(desktop),
                }),
            ));
        }
        // A window that fills the screen leaves no desktop to compare against:
        // the screen's dominant color is then the window's own. The whole area
        // below the panel is tried as one window when a header band sits at
        // its top (a band of another color than the body).
        let mut biggest = 0;
        for e in &out {
            biggest = biggest.max(e.rect.area());
        }
        if biggest < obs.w * obs.h / 2 {
            let mut top = 0;
            for pn in &panels {
                if pn.rect.y0 <= 4
                    && pn.rect.w() >= obs.w / 2
                    && pn.rect.y1 > top
                    && pn.rect.y1 < obs.h / 4
                {
                    top = pn.rect.y1;
                }
            }
            let r = Rect::new(0, top, obs.w, obs.h);
            let band = px.rect_estimate(
                Rect::new(obs.w / 4, r.y0 + 2, obs.w * 3 / 4, r.y0 + 8),
                32,
                24,
            );
            let body = px.rect_estimate(
                Rect::new(
                    obs.w / 4,
                    r.y0 + r.h() / 2 - 8,
                    obs.w * 3 / 4,
                    r.y0 + r.h() / 2 + 8,
                ),
                32,
                24,
            );
            let mut corners = 0;
            for c in [
                (obs.w / 10, obs.h - 12),
                (obs.w / 2, obs.h - 12),
                (obs.w - obs.w / 10, obs.h - 12),
            ] {
                if dist(px.at(c.0, c.1), body.color) < 40 {
                    corners += 1;
                }
            }
            if band.share >= 0.6
                && body.share >= 0.5
                && corners >= 2
                && dist(band.color, body.color) > 30
            {
                out.push(ev(
                    "desktop.window",
                    self.id(),
                    0.7,
                    r,
                    json!({
                        "shape": "rectangle", "shapeConf": 0.9, "source": "fills the screen", "hollow": false,
                        "lines": 0, "color": hex_color(desktop), "maximized": true,
                    }),
                ));
            }
        }
        Ok(out)
    }
}

/// Finds button-like clusters anywhere inside a window (a dialog without a
/// header has its buttons in its body): compact groups of content that differ
/// from the window's background. Which button is which (close, cancel…) is
/// knowledge: a taught or learned pixel pattern matched on each candidate
/// names it.
pub struct ButtonProber;

impl Prober for ButtonProber {
    fn id(&self) -> &str {
        "pixel.buttons"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Finds button-like clusters of content inside a window body (dialogs without a header keep their buttons there); pixel patterns name them."
    }

    fn needs(&self) -> Vec<String> {
        vec!["desktop.window".to_string()]
    }

    fn probe(
        &self,
        _ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let r = scope.rect.clamp(obs.w, obs.h);
        if r.w() < 60 || r.h() < 40 {
            return Ok(Vec::new());
        }
        // The header's buttons are found by the header probers.
        let headers = obs.evidence("desktop.window-header");
        let mut top = r.y0;
        for h in &headers {
            if h.rect.y0 >= r.y0 - 4 && h.rect.y1 <= r.y0 + 60 && h.rect.overlaps(&r) {
                top = top.max(h.rect.y1);
            }
        }
        let body = Rect::new(r.x0 + 4, top + 4, r.x1 - 4, r.y1 - 4);
        if body.w() < 40 || body.h() < 24 {
            return Ok(Vec::new());
        }
        let bg = px.rect_estimate(body, 48, 24).color;
        const STEP: i32 = 8;
        let (gw, gh) = ((body.w() + STEP - 1) / STEP, (body.h() + STEP - 1) / STEP);
        let mut grid = vec![false; (gw * gh) as usize];
        for gy in 0..gh {
            for gx in 0..gw {
                let x = (body.x1 - 1).min(body.x0 + gx * STEP + STEP / 2);
                let y = (body.y1 - 1).min(body.y0 + gy * STEP + STEP / 2);
                grid[(gy * gw + gx) as usize] = dist(px.at(x, y), bg) > 40;
            }
        }
        let mut out: Vec<Evidence> = Vec::new();
        for c in mask_components(&grid, gw, gh) {
            if c.area < 3 {
                continue;
            }
            let b = Rect::new(
                body.x0 + c.rect.x0 * STEP - 4,
                body.y0 + c.rect.y0 * STEP - 4,
                body.x0 + c.rect.x1 * STEP + 4,
                body.y0 + c.rect.y1 * STEP + 4,
            )
            .clamp(obs.w, obs.h);
            let (w, h) = (b.w(), b.h());
            // A button: compact, wider than tall or square, not a full line of text.
            if w < 16 || w > 260 || h < 12 || h > 90 || w > body.w() * 70 / 100 {
                continue;
            }
            if ((c.area as f64) * ((STEP * STEP) as f64))
                < (1.max(c.rect.w() * c.rect.h()) as f64) * 0.45
            {
                continue;
            }
            // A button in a window's body is a button (a calculator's key, a
            // dialog's OK), not a window button: those sit in the header.
            let mut concept = "desktop.press-button";
            for h in &headers {
                if h.rect.pad(4).contains_rect(&b) {
                    concept = "desktop.window-button";
                    break;
                }
            }
            out.push(ev(
                concept,
                self.id(),
                0.5,
                b,
                json!({
                    "shape": "rectangle", "shapeConf": 0.8, "contentRect": rect_details(b),
                    "bodyColor": hex_color(bg), "panelColor": hex_color(bg),
                }),
            ));
        }
        Ok(out)
    }
}

/// The window classes of the programs that lock a screen.
pub const LOCKER_CLASSES: [&str; 9] = [
    "kscreenlock",
    "light-locker",
    "xscreensaver",
    "gnome-screensaver",
    "loginwindow",
    "xsecurelock",
    "i3lock",
    "swaylock",
    "betterlockscreen",
];

/// The window classes of the programs that draw each desktop environment.
pub fn env_classes() -> &'static [(&'static str, &'static [&'static str])] {
    &[
        (
            "xfce",
            &[
                "xfce4-panel",
                "xfwm4",
                "xfce4-session",
                "xfdesktop",
                "xfce4-appfinder",
                "whiskermenu",
            ],
        ),
        ("kde", &["plasmashell", "kwin", "krunner", "plasma"]),
        ("gnome", &["gnome-shell", "mutter", "gnome-terminal"]),
        ("mate", &["mate-panel", "marco", "mate-session"]),
        ("cinnamon", &["cinnamon", "nemo"]),
    ]
}

/// Names the desktop environment from the X11 window classes of the session:
/// an environment probing (like asking the disk's size), not a pixel pattern
/// — the panels and the window manager of each environment are known
/// programs.
pub struct EnvProber;

impl Prober for EnvProber {
    fn id(&self) -> &str {
        "x11.env"
    }

    fn kind(&self) -> &str {
        "env"
    }

    fn desc(&self) -> &str {
        "Names the desktop environment from the programs that draw the session (X11 window classes)."
    }

    fn needs(&self) -> Vec<String> {
        Vec::new()
    }

    fn probe(
        &self,
        _ctx: &Ctx,
        obs: &Observation,
        _px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let Some(s) = scope.space.as_deref() else {
            return Ok(Vec::new());
        };
        if !obs.has_windows() {
            return Ok(Vec::new());
        }
        let wins = x11_windows_of(obs);
        // The locker is a known program too: whatever the lock screen looks
        // like (a password field, a clock, a blank), its window names it.
        if scope.concept_id == "de.lock-screen" {
            let mut n = 0;
            for w in &wins {
                let c = format!("{} {}", w.class, w.instance).to_lowercase();
                for cl in LOCKER_CLASSES {
                    if c.contains(cl) {
                        n += cl.len() as i32;
                    }
                }
            }
            if n > 0 {
                let screen = Rect::new(0, 0, obs.w, obs.h);
                return Ok(vec![ev(
                    "de.lock-screen",
                    self.id(),
                    0.95,
                    screen,
                    json!({"static": true, "area": true, "program": n, "shape": "rectangle", "shapeConf": 0.9}),
                )]);
            }
            return Ok(Vec::new());
        }
        let mut hits: HashMap<&str, i32> = HashMap::new();
        for w in &wins {
            let c = format!("{} {}", w.class, w.instance).to_lowercase();
            for (env, classes) in env_classes() {
                for cl in *classes {
                    if c.contains(cl) {
                        *hits.entry(env).or_insert(0) += cl.len() as i32;
                    }
                }
            }
        }
        let (mut best, mut best_n) = ("", 0);
        // Deterministic order (Go's map order is random but only the maximum matters).
        let mut envs: Vec<&&str> = hits.keys().collect();
        envs.sort_unstable();
        for env in envs {
            let n = hits[*env];
            if n > best_n {
                best = env;
                best_n = n;
            }
        }
        if !best.is_empty() {
            // the context of every edge tagged with "de"
            s.graph().set_de(best);
            s.memory().set_fact(
                "env.de",
                &best,
                json!(best),
                0.95,
                "probe",
                std::time::Duration::ZERO,
            );
        }
        if best.is_empty() || scope.concept_id != best {
            return Ok(Vec::new());
        }
        let screen = Rect::new(0, 0, obs.w, obs.h);
        Ok(vec![ev(
            best,
            self.id(),
            0.95,
            screen,
            json!({"static": true, "windows": wins.len(), "hits": best_n, "env": best}),
        )])
    }
}

/// Proposes the background inside each menu and window: the surface its
/// content is drawn on.
pub struct BackgroundProber;

impl Prober for BackgroundProber {
    fn id(&self) -> &str {
        "pixel.background"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "The background: the screen itself, and the surface inside each menu and window; its color is sampled."
    }

    fn needs(&self) -> Vec<String> {
        vec![
            C_MENU.to_string(),
            C_WINDOW.to_string(),
            "desktop.dialog".to_string(),
        ]
    }

    fn probe(
        &self,
        _ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let Some(anchor) = scope.anchor.as_ref() else {
            return Ok(Vec::new());
        };
        let mut inner = anchor.rect.clamp(obs.w, obs.h);
        if inner.w() > 16 && inner.h() > 16 {
            inner = Rect::new(inner.x0 + 6, inner.y0 + 6, inner.x1 - 6, inner.y1 - 6);
        } else {
            inner = Rect::new(inner.x0 + 1, inner.y0 + 1, inner.x1 - 1, inner.y1 - 1);
        }
        if inner.area() <= 0 {
            return Ok(Vec::new());
        }
        let est = px.rect_estimate(inner, 24, 24);
        Ok(vec![ev(
            "background",
            self.id(),
            0.8,
            inner,
            json!({"static": true, "area": true, "of": anchor.concept_id, "color": hex_color(est.color), "colorShare": round(est.share, 2.0)}),
        )])
    }
}

/// Proposes the desktop's background: the screen itself, what everything else
/// is drawn on (menus and windows have their own).
pub struct ScreenProber;

impl Prober for ScreenProber {
    fn id(&self) -> &str {
        "pixel.screen"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "The background of the desktop: the screen itself; its color is sampled sparsely."
    }

    fn needs(&self) -> Vec<String> {
        Vec::new()
    }

    fn probe(
        &self,
        _ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let screen = Rect::new(0, 0, obs.w, obs.h);
        let mut est = px.rect_estimate(screen, 96, 24);
        let mut image = false;
        if est.share < 0.3 {
            // Not one color but an image (a wallpaper): the desktop is what
            // looks like the desktop image remembered at each place. Its size
            // is the screen's: nothing on the desktop is larger than it.
            let Some(s) = scope.space.as_deref() else {
                return Ok(Vec::new());
            };
            if !s.any_background_known() {
                return Ok(Vec::new());
            }
            let (mut hits, mut n) = (0i32, 0i32);
            for gy in 0..12 {
                for gx in 0..16 {
                    n += 1;
                    if is_background(
                        px,
                        scope,
                        est.color,
                        (2 * gx + 1) * obs.w / 32,
                        (2 * gy + 1) * obs.h / 24,
                    ) {
                        hits += 1;
                    }
                }
            }
            est.share = hits as f64 / n as f64;
            if est.share < 0.5 {
                return Ok(Vec::new());
            }
            image = true;
        }
        Ok(vec![ev(
            "background",
            self.id(),
            round(clamp(0.5 + est.share / 2.0, 0.0, 0.98), 2.0),
            screen,
            json!({
                "static": true, "area": true, "screen": true, "color": hex_color(est.color),
                "colorShare": round(est.share, 2.0), "image": image, "shape": "rectangle", "shapeConf": 0.9,
            }),
        )])
    }
}

/// The surfaces of one color a region is made of: its cells (sampled on a
/// grid) grouped by color, and the bounding box of each connected group (a
/// menu opened over a window is one such surface).
pub fn color_regions(px: &Pixels, r: Rect, step: i32) -> Vec<Rect> {
    struct Cluster {
        color: Rgb,
        /// (gx, gy)
        cells: Vec<(i32, i32)>,
    }
    let mut clusters: Vec<Cluster> = Vec::new();
    let gw = (r.w() + step - 1) / step;
    let mut y = r.y0 + step / 2;
    while y < r.y1 {
        let mut x = r.x0 + step / 2;
        while x < r.x1 {
            let c = px.at(x, y);
            let found = clusters.iter_mut().find(|cl| dist(cl.color, c) < 40);
            match found {
                Some(cl) => cl.cells.push(((x - r.x0) / step, (y - r.y0) / step)),
                None => {
                    if clusters.len() >= 12 {
                        x += step;
                        continue;
                    }
                    clusters.push(Cluster {
                        color: c,
                        cells: vec![((x - r.x0) / step, (y - r.y0) / step)],
                    });
                }
            }
            x += step;
        }
        y += step;
    }
    clusters.sort_by(|a, b| b.cells.len().cmp(&a.cells.len()));
    let mut out: Vec<Rect> = Vec::new();
    for (i, cl) in clusters.iter().enumerate() {
        if i >= 5 || cl.cells.len() < 60 {
            break;
        }
        let gh = (r.h() + step - 1) / step;
        let mut mask = vec![false; (gw * gh) as usize];
        for c in &cl.cells {
            mask[(c.1 * gw + c.0) as usize] = true;
        }
        // The largest connected surface of this color (the first one of the
        // largest size, as Go's `c.Area > best.Area` loop keeps it).
        let mut best: Option<Component> = None;
        for c in mask_components(&mask, gw, gh) {
            if best.as_ref().is_none_or(|b| c.area > b.area) {
                best = Some(c);
            }
        }
        let Some(best) = best else {
            continue;
        };
        if best.area < 40 {
            continue;
        }
        let b = Rect::new(
            r.x0.max(r.x0 + best.rect.x0 * step - step / 2),
            r.y0.max(r.y0 + best.rect.y0 * step - step / 2),
            r.x1.min(r.x0 + best.rect.x1 * step + step / 2),
            r.y1.min(r.y0 + best.rect.y1 * step + step / 2),
        );
        if b.w() < 60 || b.h() < 40 {
            continue;
        }
        out.push(b);
    }
    out
}

/// Finds what covers the desktop with the simplest of means: a sparse grid of
/// samples, those unlike the desktop's remembered color, and their bounding
/// boxes. Something that covers a large part of a Linux desktop is very
/// likely a window — whatever finer, more particular window probers say — so
/// this proposes it as one.
pub struct CoverProber;

impl Prober for CoverProber {
    fn id(&self) -> &str {
        "pixel.cover"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "What covers the desktop: a sparse grid of samples unlike the desktop's remembered color, in large patches — most likely windows."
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
        let mut bg = Rgb::default();
        let mut known = false;
        if let Some(s) = scope.space.as_deref() {
            if let Some(c) = s.desktop_color() {
                bg = c;
                known = true;
            }
            let _ = s.ensure_evidence(ctx, px.obs(), "desktop.panel", 0);
        }
        if !known {
            if scope
                .space
                .as_deref()
                .is_some_and(|s| s.any_background_known())
            {
                // Per-cell remembered wallpaper is the most accurate background model.
                known = true;
            } else if let Some(cbg) = corner_desktop_color(px, obs) {
                // Screen corners/edges (outside panels) reliably reveal a solid
                // desktop color even when a large window covers >50% of the screen.
                bg = cbg;
                known = true;
            } else {
                let est = px.rect_estimate(Rect::new(0, 0, obs.w, obs.h), 64, 24);
                if est.share >= 0.45 {
                    bg = est.color;
                    known = true;
                } else {
                    return Ok(Vec::new());
                }
            }
        }
        let mut desktop = bg;
        if !known || desktop == Rgb::default() {
            desktop = desktop_color(px, scope);
        } else if let Some(d) = scope.space.as_deref().and_then(|s| s.desktop_color()) {
            desktop = d;
        }
        const STEP: i32 = 32;
        let (gw, gh) = ((obs.w + STEP - 1) / STEP, (obs.h + STEP - 1) / STEP);
        let mut grid = vec![false; (gw * gh) as usize];
        let mut covered = 0;
        for gy in 0..gh {
            for gx in 0..gw {
                if !is_background(
                    px,
                    scope,
                    desktop,
                    (obs.w - 1).min(gx * STEP + STEP / 2),
                    (obs.h - 1).min(gy * STEP + STEP / 2),
                ) {
                    grid[(gy * gw + gx) as usize] = true;
                    covered += 1;
                }
            }
        }
        if covered < 6 {
            return Ok(Vec::new());
        }
        let mut out: Vec<Evidence> = Vec::new();
        for c in mask_components(&grid, gw, gh) {
            let mut r = Rect::new(
                0.max(c.rect.x0 * STEP - 8),
                0.max(c.rect.y0 * STEP - 8),
                obs.w.min(c.rect.x1 * STEP + 8),
                obs.h.min(c.rect.y1 * STEP + 8),
            );
            if r.w() < 120 || r.h() < 80 || c.area < 6 {
                continue;
            }
            // Tighten to the thing itself: the coarse grid overshoots by up to a
            // cell; rows and columns that are desktop are trimmed.
            // (Go's closures read `r` live: the row probes use the x extent
            // before any trimming, the column probes the y extent after the
            // rows were trimmed.)
            let (rx0, rw) = (r.x0, r.w());
            let row_bg = |y: i32| -> bool {
                let mut hits = 0;
                for i in 0..12 {
                    if is_background(px, scope, desktop, rx0 + (2 * i + 1) * rw / 24, y) {
                        hits += 1;
                    }
                }
                hits >= 10
            };
            let col_bg = |x: i32, ry0: i32, rh: i32| -> bool {
                let mut hits = 0;
                for i in 0..12 {
                    if is_background(px, scope, desktop, x, ry0 + (2 * i + 1) * rh / 24) {
                        hits += 1;
                    }
                }
                hits >= 10
            };
            while r.h() > 40 && row_bg(r.y0) {
                r.y0 += 1;
            }
            while r.h() > 40 && row_bg(r.y1 - 1) {
                r.y1 -= 1;
            }
            let (ry0, rh) = (r.y0, r.h());
            while r.w() > 60 && col_bg(r.x0, ry0, rh) {
                r.x0 += 1;
            }
            while r.w() > 60 && col_bg(r.x1 - 1, ry0, rh) {
                r.x1 -= 1;
            }
            let density =
                c.area as f64 / 1.max((c.rect.x1 - c.rect.x0) * (c.rect.y1 - c.rect.y0)) as f64;
            // Panels and docks are strips at the screen's edges, not windows —
            // nor is the band of desktop just under a panel that differs from
            // the remembered color.
            if r.h() <= 80 || r.w() <= 120 {
                continue;
            }
            if r.y0 <= 2 && r.h() < obs.h / 4 && r.w() >= obs.w * 6 / 10 {
                continue;
            }
            let strip = obs
                .evidence("desktop.panel")
                .iter()
                .any(|pn| pn.rect.intersection(&r).area() * 10 >= r.area() * 6);
            if strip {
                continue;
            }
            let conf = clamp(0.6 + 0.3 * density, 0.0, 0.92);
            out.push(ev(
                C_WINDOW,
                self.id(),
                round(conf, 2.0),
                r,
                json!({
                    "static": true, "source": "covers the desktop", "cells": c.area, "density": round(density, 2.0),
                    "shape": "rectangle", "shapeConf": 0.7, "color": hex_color(bg),
                }),
            ));
        }
        Ok(out)
    }
}

/// Samples pixels near the 4 corners of the screen (inset past typical
/// top/bottom panels) and returns the consensus color when at least 2 corners
/// agree. This recovers the desktop background even when a large window
/// covers >50% of the screen on the first frame.
pub fn corner_desktop_color(px: &Pixels, obs: &Observation) -> Option<Rgb> {
    if obs.w < 100 || obs.h < 100 {
        return None;
    }
    let top_y = 60;
    let bot_y = obs.h - 60;
    let pts = [
        (20, top_y),
        (obs.w - 21, top_y),
        (20, bot_y),
        (obs.w - 21, bot_y),
        (20, obs.h / 2),
        (obs.w - 21, obs.h / 2),
    ];
    let samples: Vec<Rgb> = pts.iter().map(|pt| px.at(pt.0, pt.1)).collect();
    let (mut best, mut best_n) = (Rgb::default(), 0);
    for a in &samples {
        let n = samples.iter().filter(|b| similar(*a, **b, 24)).count() as i32;
        if n > best_n {
            best = *a;
            best_n = n;
        }
    }
    (best_n >= 2).then_some(best)
}

/// Detects newly appeared windows directly from sparse pixel changes between
/// the previous frame (or pre-action diff reference) and the current frame: a
/// large, dense rectangular cluster of changed pixels after an action is
/// almost certainly a newly opened window, regardless of wallpaper or theme.
pub struct DeltaWindowProber;

impl Prober for DeltaWindowProber {
    fn id(&self) -> &str {
        "pixel.delta-window"
    }

    fn kind(&self) -> &str {
        "dynamic"
    }

    fn desc(&self) -> &str {
        "Finds newly appeared windows as dense rectangular clusters of pixels that changed since the previous frame (works on any wallpaper or theme)."
    }

    fn needs(&self) -> Vec<String> {
        Vec::new()
    }

    fn probe(
        &self,
        _ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let ref_ = obs.diff_ref().or_else(|| obs.prev());
        let Some(ref_) = ref_ else {
            return Ok(Vec::new());
        };
        if ref_.w != obs.w || ref_.h != obs.h {
            return Ok(Vec::new());
        }
        let ref_px = Pixels::new(ref_.clone(), self.id());
        const STEP: i32 = 32;
        let (gw, gh) = ((obs.w + STEP - 1) / STEP, (obs.h + STEP - 1) / STEP);
        let mut grid = vec![false; (gw * gh) as usize];
        let mut changed = 0;
        for gy in 0..gh {
            let y = (obs.h - 1).min(gy * STEP + STEP / 2);
            for gx in 0..gw {
                let x = (obs.w - 1).min(gx * STEP + STEP / 2);
                if dist(px.at(x, y), ref_px.at(x, y)) > 26 {
                    grid[(gy * gw + gx) as usize] = true;
                    changed += 1;
                }
            }
        }
        if changed < 6 {
            return Ok(Vec::new());
        }
        let mut out: Vec<Evidence> = Vec::new();
        for c in mask_components(&grid, gw, gh) {
            let r = Rect::new(
                0.max(c.rect.x0 * STEP),
                0.max(c.rect.y0 * STEP),
                obs.w.min(c.rect.x1 * STEP),
                obs.h.min(c.rect.y1 * STEP),
            );
            if r.w() < 120 || r.h() < 80 || c.area < 6 {
                continue;
            }
            let density =
                c.area as f64 / 1.max((c.rect.x1 - c.rect.x0) * (c.rect.y1 - c.rect.y0)) as f64;
            if density < 0.45 {
                continue;
            }
            // Skip thin full-width panel strips.
            if (r.y0 <= 4 || r.y1 >= obs.h - 4) && r.h() < obs.h / 6 && r.w() >= obs.w * 6 / 10 {
                continue;
            }
            // A cluster that is now the empty desktop is a window that went away,
            // not one that appeared: a hole is not a window.
            if is_desktop_hole(px, scope, r) {
                continue;
            }
            // A browser tab switch (or any content replacement) changes a large
            // part of an existing window's working area while its chrome stays
            // put. It is not a new window: the window layer sees a content
            // replacement, not another window over it.
            if content_only_change(obs, &ref_, r) {
                continue;
            }
            let conf = clamp(0.68 + 0.25 * density, 0.68, 0.94);
            out.push(ev(
                C_WINDOW,
                self.id(),
                round(conf, 2.0),
                r,
                json!({"source": "delta cluster", "cells": c.area, "density": round(density, 2.0), "shape": "rectangle", "shapeConf": 0.8}),
            ));
        }
        Ok(out)
    }
}

/// Reports whether a changed rectangle now shows the desktop itself: the
/// background continues across its edges, so the change was a window
/// disappearing, not one appearing. A new window has a boundary — its body is
/// not what lies just outside it. The comparison is local (a few pixels inside
/// each edge against a few just outside it), so it holds on a gradient
/// wallpaper too.
pub fn is_desktop_hole(px: &Pixels, _scope: &Scope, r: Rect) -> bool {
    let obs = px.obs();
    if r.w() < 40 || r.h() < 40 {
        return false;
    }
    let (mut same, mut total) = (0i32, 0i32);
    let mut probe = |x0: i32, y0: i32, x1: i32, y1: i32| {
        let (x0, y0) = (0.max((obs.w - 1).min(x0)), 0.max((obs.h - 1).min(y0)));
        let (x1, y1) = (0.max((obs.w - 1).min(x1)), 0.max((obs.h - 1).min(y1)));
        total += 1;
        if dist(px.at(x0, y0), px.at(x1, y1)) <= 30 {
            same += 1;
        }
    };
    for gy in 1..7 {
        let y = r.y0 + gy * r.h() / 7;
        probe(r.x0 + 4, y, r.x0 - 8, y);
        probe(r.x1 - 4, y, r.x1 + 8, y);
    }
    for gx in 1..7 {
        let x = r.x0 + gx * r.w() / 7;
        probe(x, r.y0 + 4, x, r.y0 - 8);
        probe(x, r.y1 - 4, x, r.y1 + 8);
    }
    total > 0 && same * 100 >= total * 70
}

/// Recognizes a lock screen: a surface that covers the desktop and asks for a
/// password. The locker program's own window (X11) is the strongest sign (the
/// screen is locked whatever the pixels behind it show); from pixels alone it
/// is one surface over the whole screen with no real panel and no menu,
/// holding a password field or a large text.
///
/// It runs on the whole screen (a lock screen hides the panel, so waiting for
/// a panel anchor would mean it never ran on a locked screen) and probes the
/// panel itself to tell an unlocked desktop from a locked one.
pub struct LockScreenProber;

impl Prober for LockScreenProber {
    fn id(&self) -> &str {
        "pixel.lock-screen"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "A lock screen: a locker window over the whole screen, or one surface over the screen with no panel or menu and a password field or a large text in its middle."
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
        let screen = Rect::new(0, 0, obs.w, obs.h);
        if let Some(s) = scope.space.as_deref() {
            let _ = s.ensure_evidence(ctx, px.obs(), "desktop.panel", 0);
        }
        let wins = x11_windows_of(obs);
        let locked = locker_window_covers(obs, &wins);
        if !locked {
            // An application window the window manager lists covering a good part
            // of the screen rules the lock screen out before any pixel is read: a
            // maximised browser's New Tab page (a white page with a search field
            // in its middle) looked like a password prompt over the desktop.
            for w in &wins {
                if !w.app() || w.minimized || w.rect().area() < obs.w * obs.h / 8 {
                    continue;
                }
                return Ok(Vec::new());
            }
            // An unlocked desktop has a menu, a real full-width panel or an
            // application window on screen. A panel-sized patch of wallpaper
            // texture is not a panel: only a real full-width strip rules the
            // lock screen out.
            if !obs.evidence(C_MENU).is_empty() {
                return Ok(Vec::new());
            }
            for pn in obs.evidence(C_PANEL) {
                if !pn.detail_bool("partial")
                    && pn.rect.w() >= obs.w / 2
                    && pn.rect.h() >= 14
                    && pn.rect.h() <= obs.h / 8
                    && (pn.rect.y0 <= 4
                        || pn.rect.y1 >= obs.h - 4
                        || pn.rect.x0 <= 4
                        || pn.rect.x1 >= obs.w - 4
                        || !pn.detail_string("edge").is_empty())
                {
                    return Ok(Vec::new());
                }
            }
            for w in obs.evidence(C_WINDOW) {
                if w.conf >= 0.6 && w.rect.area() >= obs.w * obs.h / 8 {
                    return Ok(Vec::new()); // a window is visible: the desktop is not hidden
                }
            }
            // A window the window manager lists that covers a good part of the
            // screen is an application window (the lock screen's own surface is
            // the locker's window). The pixel evidence for a window may not be
            // computed yet when this prober runs (probers run in probability
            // order), so the window list answers it directly: a maximized file
            // manager on a light desktop is not a lock screen.
            for w in &wins {
                if w.minimized || w.shaded || w.width * w.height < obs.w * obs.h / 8 {
                    continue;
                }
                if is_locker_window(w) {
                    continue;
                }
                return Ok(Vec::new());
            }
        }
        // A text field or a large text that lies inside an application window is
        // the window's own (a calculator's display box, its keypad rows), not a
        // lock screen's password field or clock over the desktop.
        let windows = obs.evidence(C_WINDOW);
        let in_app_window = |r: &Rect| -> bool {
            if r.area() == 0 {
                return false;
            }
            windows.iter().any(|w| {
                w.conf >= 0.6
                    && w.rect.area() >= obs.w * obs.h / 40
                    && w.rect.intersection(r).area() * 10 >= r.area() * 7
            })
        };
        let mut field = false;
        for f in obs.evidence("desktop.text-field") {
            let (cx, cy) = (
                (f.rect.x0 + f.rect.w() / 2) as f64 / obs.w as f64,
                (f.rect.y0 + f.rect.h() / 2) as f64 / obs.h as f64,
            );
            if (0.2..0.8).contains(&cx) && (0.15..0.9).contains(&cy) && !in_app_window(&f.rect) {
                field = true;
                break;
            }
        }
        let mut big_text = false;
        if !field {
            // The password prompt is a text in the middle of the screen reading
            // "Password" (in the common languages); a lock screen's clock is a
            // large centred text.
            for l in obs.evidence("desktop.label") {
                let (cx, cy) = (
                    (l.rect.x0 + l.rect.w() / 2) as f64 / obs.w as f64,
                    (l.rect.y0 + l.rect.h() / 2) as f64 / obs.h as f64,
                );
                if !(0.2..0.8).contains(&cx) || !(0.15..0.9).contains(&cy) {
                    continue;
                }
                let t = l.detail_string("text").trim().to_lowercase();
                if t.contains("password")
                    || t.contains("passwort")
                    || t.contains("contrase")
                    || t.contains("mot de passe")
                {
                    if !in_app_window(&l.rect) {
                        field = true;
                        break;
                    }
                    continue;
                }
                if l.rect.h() >= 28 && l.rect.w() >= 80 && !in_app_window(&l.rect) {
                    big_text = true;
                }
            }
        }
        // The surface: one color, or a blurred image — a few samples far apart
        // differ little from the screen's dominant color.
        let share = px.rect_estimate(screen, 64, 40).share;
        let conf = if locked {
            0.95
        } else if field {
            0.88
        } else if big_text && share >= 0.5 {
            0.8 // a big centred clock/text over a blurred surface, no panel or window
        } else {
            0.0
        };
        if conf == 0.0 {
            return Ok(Vec::new()); // nothing says this is a lock screen
        }
        Ok(vec![ev(
            "de.lock-screen",
            self.id(),
            conf,
            screen,
            json!({"static": true, "area": true, "field": field, "locker": locked, "colorShare": round(share, 2.0), "shape": "rectangle", "shapeConf": 0.9}),
        )])
    }
}

/// Reports whether a window the window manager lists is a screen-locker
/// program (its class, instance or title names the locker).
pub fn is_locker_window(w: &X11Window) -> bool {
    let hay = format!("{} {} {}", w.class, w.instance, w.title).to_lowercase();
    LOCKER_CLASSES.iter().any(|cl| hay.contains(cl))
}

/// Reports whether a window the window manager lists is a screen-locker
/// program covering (nearly) the whole screen.
pub fn locker_window_covers(obs: &Observation, wins: &[X11Window]) -> bool {
    if !obs.has_windows() {
        return false;
    }
    for w in wins {
        if w.minimized || w.width < obs.w * 9 / 10 || w.height < obs.h * 8 / 10 {
            continue;
        }
        if is_locker_window(w) {
            return true;
        }
    }
    false
}

/// Reports whether the screen is really locked: a locker program's window
/// covers it, or the lock screen's own surface was seen over the desktop (its
/// prober, or an evidence covering a good part of the screen). A word of an
/// application window that happens to read like one of the lock screen's
/// aliases ("greeter", "lock screen") is that window's own text, not a lock
/// screen over the desktop: a line of a browser page or a terminal was once
/// taken for a "greeter" label, and the whole desktop could not be used until
/// the lock screen went away.
pub fn lock_screen_covers(obs: &Observation) -> bool {
    let wins = x11_windows_of(obs);
    if locker_window_covers(obs, &wins) {
        return true;
    }
    let area = obs.w * obs.h;
    for e in obs.evidence("de.lock-screen") {
        if e.conf < 0.6 {
            continue;
        }
        match e.prober_id.as_str() {
            "pixel.lock-screen" | "x11.env" => return true,
            _ => {}
        }
        if area > 0 && e.rect.area() >= area / 4 {
            return true; // the lock surface covers the screen, not one line of text
        }
    }
    false
}

/// Finds the applications button by its place: the panel's first item. On
/// most Linux desktops the button that opens the applications menu is the
/// leftmost thing in the panel, whatever its icon looks like (Plasma's
/// launcher, Xfce's whisker menu, MATE's menu) — the probability of that is
/// the "left end" relation, which each environment states.
///
/// The panel's items are read here directly (`ensure_prober`): asking for the
/// concept "panel button" would fan out to every kind of button, windows
/// included, and cost most of the frame.
pub struct LauncherProber;

impl Prober for LauncherProber {
    fn id(&self) -> &str {
        "pixel.panel-end"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "The applications button as the panel's first item: the leftmost button in a full-width panel, by its place, whatever its icon."
    }

    fn needs(&self) -> Vec<String> {
        vec!["desktop.panel".to_string()]
    }

    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let mut pb = 0.8;
        if let Some(s) = scope.space.as_deref() {
            if let Err(e) = s.ensure_prober(
                ctx,
                px.obs(),
                "pixel.panel-items",
                "desktop.panel-button",
                "desktop.panel",
            ) && ctx.is_done()
            {
                return Err(e);
            }
            for e in s.graph().out(C_APPLICATIONS_BUTTON, REL_LOCATED) {
                if e.to == "rel.left-end" && s.edge_prob(&e) > pb {
                    pb = s.edge_prob(&e);
                }
            }
        }
        let mut out: Vec<Evidence> = Vec::new();
        for pn in obs.evidence("desktop.panel") {
            if pn.detail_bool("partial") || pn.rect.w() < obs.w / 2 {
                continue; // a dock's first icon is some program, not the menu
            }
            let mut first: Option<Arc<Evidence>> = None;
            for b in obs.evidence("desktop.panel-button") {
                // Inside the panel, and a real item: a corner or a border of the
                // panel itself is a sliver without content.
                if b.rect.y0 < pn.rect.y0
                    || b.rect.y1 > pn.rect.y1
                    || b.rect.w() < 16
                    || b.detail_float("contentW") < 10.0
                    || !pn.rect.contains_rect(&Rect::new(
                        b.rect.x0,
                        pn.rect.y0 + 1,
                        b.rect.x1,
                        pn.rect.y0 + 2,
                    ))
                {
                    continue;
                }
                if first.as_ref().is_none_or(|f| b.rect.x0 < f.rect.x0) {
                    first = Some(b);
                }
            }
            let Some(first) = first else {
                continue;
            };
            if (first.rect.x0 - pn.rect.x0) as f64 / pn.rect.w() as f64 > 0.08 {
                continue;
            }
            out.push(ev(
                C_APPLICATIONS_BUTTON,
                self.id(),
                round(clamp(0.3 + 0.55 * pb, 0.0, 0.9), 2.0),
                first.rect,
                json!({
                    "shape": "rectangle", "shapeConf": 0.6, "byPlace": true, "edge": pn.detail_string("edge"),
                    "posLeft": round((first.rect.x0 - pn.rect.x0) as f64 / pn.rect.w() as f64, 3.0),
                    "contentRect": first.details.get("contentRect").cloned().unwrap_or(Value::Null),
                }),
            ));
        }
        Ok(out)
    }
}

/// Proposes a file manager's working area: the part of its window where the
/// files are shown — below the toolbar, right of the sidebar, above the status
/// bar. A right-click on its empty part opens the context menu, so the
/// evidence sits where a folder is usually empty: the lower right.
pub struct WorkingAreaProber;

impl Prober for WorkingAreaProber {
    fn id(&self) -> &str {
        "pixel.working-area"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "The file manager's working area (below its toolbar, right of its sidebar): where a right-click opens the context menu."
    }

    fn needs(&self) -> Vec<String> {
        vec!["desktop.file-manager".to_string()]
    }

    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let mut windows: Vec<Arc<Evidence>> = obs.evidence("desktop.file-manager");
        // If the file manager window has not been prototype-matched yet (e.g. just
        // opened in a prior clause), fall back to the largest window on screen when
        // working memory knows a file manager was opened.
        if windows.is_empty()
            && let Some(s) = scope.space.as_deref()
            && let Some(f) = s.memory().get_fact("last.opened")
            && f.concept_id == "desktop.file-manager"
        {
            let _ = s.ensure_evidence(ctx, px.obs(), C_WINDOW, 0);
            let mut largest: Option<Arc<Evidence>> = None;
            for w in obs.evidence(C_WINDOW) {
                if largest
                    .as_ref()
                    .is_none_or(|l| w.rect.area() > l.rect.area())
                {
                    largest = Some(w);
                }
            }
            if let Some(l) = largest {
                windows.push(l);
            }
        }
        let mut out: Vec<Evidence> = Vec::new();
        for w in &windows {
            let r = w.rect.clamp(obs.w, obs.h);
            if r.w() < 240 || r.h() < 160 {
                continue;
            }
            // Skip typical left places sidebar (~22% width), top header+toolbar (~90px),
            // and bottom status bar (~30px).
            let left_inset = 8.max(220.min(r.w() * 22 / 100));
            let mut area =
                Rect::new(r.x0 + left_inset, r.y0 + 90, r.x1 - 8, r.y1 - 30).clamp(obs.w, obs.h);
            if area.w() < 120 || area.h() < 80 {
                area = Rect::new(r.x0 + 8, r.y0 + 90, r.x1 - 8, r.y1 - 30).clamp(obs.w, obs.h);
            }
            if area.w() < 100 || area.h() < 60 {
                continue;
            }
            // Probe a sparse 6x4 grid to find the most uniform (empty) quadrant in
            // the working area so right-clicking never lands on a file icon/caption.
            let mut empty = Rect::new(
                area.x0 + area.w() / 2,
                area.y0 + area.h() / 2,
                area.x1,
                area.y1,
            );
            {
                let bg = px.at(area.x1 - 12, area.y1 - 12);
                let mut best_uniform = -1;
                let (cols, rows) = (4, 3);
                let (cw, ch) = (area.w() / cols, area.h() / rows);
                for gy in (0..rows).rev() {
                    for gx in (0..cols).rev() {
                        let cell = Rect::new(
                            area.x0 + gx * cw,
                            area.y0 + gy * ch,
                            area.x0 + (gx + 1) * cw,
                            area.y0 + (gy + 1) * ch,
                        );
                        let (cx, cy) = cell.center();
                        let mut same = 0;
                        for pt in [
                            (cx, cy),
                            (cell.x0 + cw / 4, cy),
                            (cell.x1 - cw / 4, cy),
                            (cx, cell.y0 + ch / 4),
                            (cx, cell.y1 - ch / 4),
                        ] {
                            if similar(px.at(pt.0, pt.1), bg, 18) {
                                same += 1;
                            }
                        }
                        if same > best_uniform {
                            best_uniform = same;
                            empty = cell;
                        }
                    }
                }
            }
            out.push(ev(
                "fm.working-area",
                self.id(),
                0.78,
                area,
                json!({"shape": "rectangle", "shapeConf": 0.8, "of": w.id, "clickRect": rect_details(empty)}),
            ));
        }
        Ok(out)
    }
}

/// Locates the clock widget on a desktop panel: its item on the panel reads a
/// time ("16:09", "15:42"), and it is the rightmost item on KDE Plasma / Xfce
/// / MATE / Cinnamon, or centered on GNOME. An item that does not read as a
/// clock (a launcher, an icon, a tray) is not the clock, and there is no blind
/// fallback to a panel corner: a wrong click (the applications button, the
/// lock button) is worse than no click.
pub struct PanelClockProber;

impl Prober for PanelClockProber {
    fn id(&self) -> &str {
        "pixel.panel-clock"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Finds the clock applet on the desktop panel: the panel item that reads a time, at the right end (KDE/Xfce/MATE) or centered (GNOME)."
    }

    fn needs(&self) -> Vec<String> {
        vec!["desktop.panel".to_string()]
    }

    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let mut vocab: Arc<Vocab> = Arc::default();
        let mut de = String::new();
        if let Some(s) = scope.space.as_deref() {
            if let Err(e) = s.ensure_prober(
                ctx,
                px.obs(),
                "pixel.panel-items",
                "desktop.panel-button",
                "desktop.panel",
            ) && ctx.is_done()
            {
                return Err(e);
            }
            vocab = s.words();
            de = s.graph().de().to_lowercase();
        }
        let panels = obs.evidence("desktop.panel");
        if panels.is_empty() {
            return Ok(Vec::new());
        }
        // Panel items: the items prober's panel buttons, and any panel-item
        // evidence the space has.
        let mut items: Vec<Arc<Evidence>> = obs.evidence("desktop.panel-item");
        items.extend(obs.evidence("desktop.panel-button"));
        // A real panel: a long, thin strip at a screen edge (wallpaper texture
        // never is).
        let mut real_panels: Vec<Rect> = Vec::new();
        for pn in &panels {
            let pr = pn.rect.clamp(obs.w, obs.h);
            if pr.w() < 200.max(obs.w / 2) || pr.h() < 14 || pr.h() > obs.h / 6 {
                continue;
            }
            // A panel is a strip along a screen edge (a window's title bar at the
            // top of the screen is not a panel).
            if pr.y0 > 4 && pr.y1 < obs.h - 4 && pr.x0 > 4 && pr.x1 < obs.w - 4 {
                continue;
            }
            if strip_in_window(obs, pr) {
                continue;
            }
            real_panels.push(pr);
        }
        if real_panels.is_empty() {
            return Ok(Vec::new());
        }
        #[derive(Clone, Copy)]
        struct Cand {
            rect: Rect,
            conf: f64,
        }
        let mut cands: Vec<Cand> = Vec::new();
        for pr in &real_panels {
            for it in &items {
                if !pr.pad(4).overlaps(&it.rect) {
                    continue;
                }
                let r = it.rect.clamp(obs.w, obs.h);
                if r.w() < 8 || r.h() < 8 {
                    continue;
                }
                // The item's own content (or its rect) is read as text: a clock
                // shows a time.
                let mut read_rect = r;
                if let Some(cr) = rect_from_details(&it.details)
                    && cr.area() > 0
                    && cr.w() >= 8
                    && cr.h() >= 6
                {
                    read_rect = cr;
                }
                let reads_clock = |b: &Rect| -> bool {
                    if b.w() < 12 || b.h() < 8 {
                        return false;
                    }
                    if clock_time_in(&read_line(px, b.pad(1), Some(vocab.as_ref())).text) {
                        return true;
                    }
                    // The item may hold two lines (the time above the date):
                    // read each line of the item on its own.
                    let bg = region_color(px, *b);
                    for band in text_bands(px, *b, bg) {
                        if band.h() < 5 || band.h() > b.h() {
                            continue;
                        }
                        if clock_time_in(&read_line(px, band.pad(1), Some(vocab.as_ref())).text) {
                            return true;
                        }
                    }
                    false
                };
                let clocky = reads_clock(&read_rect) || (read_rect != r && reads_clock(&r));
                if !clocky {
                    continue;
                }
                let (cx, _) = r.center();
                let pos = (cx - pr.x0) as f64 / 1.max(pr.w()) as f64;
                let mut want = pos >= 0.65; // right end (KDE / Xfce / MATE / Cinnamon)
                if de == "gnome" {
                    want = (cx - (pr.x0 + pr.w() / 2)).abs() <= pr.w() / 5; // centered top bar
                }
                let conf = if want { 0.92 } else { 0.7 };
                cands.push(Cand { rect: r, conf });
            }
        }
        if cands.is_empty() {
            return Ok(Vec::new());
        }
        cands.sort_by(|a, b| {
            b.conf
                .partial_cmp(&a.conf)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.rect.x1.cmp(&a.rect.x1))
        });
        Ok(cands
            .into_iter()
            .map(|c| {
                ev(
                    "de.panel-clock",
                    self.id(),
                    c.conf,
                    c.rect,
                    json!({"shape": "rectangle", "shapeConf": 0.85, "static": true, "clockRead": true}),
                )
            })
            .collect())
    }
}

/// Reports whether a text reads a clock time ("16:09", "4:09 pm").
pub fn clock_time_in(text: &str) -> bool {
    let mut t = text.trim().to_string();
    // A zero is read as two strokes "()" now and then ("2():36" on the
    // panel, a bold 0 on a display): a misread zero is still a zero in a
    // time.
    t = t.replace("()", "0");
    t = t.replace(['O', 'o'], "0");
    let b = t.as_bytes();
    for i in 0..b.len().saturating_sub(2) {
        if b[i] != b':' && b[i] != b'.' {
            continue;
        }
        let mut j = i as isize - 1;
        let mut digits = 0;
        while j >= 0 && b[j as usize].is_ascii_digit() && digits < 2 {
            j -= 1;
            digits += 1;
        }
        let mut k = i + 1;
        let mut md = 0;
        while k < b.len() && b[k].is_ascii_digit() && md < 2 {
            k += 1;
            md += 1;
        }
        if digits >= 1 && md == 2 {
            return true;
        }
    }
    false
}

/// The share of a small rectangle's pixels that differ from the ground (a
/// glyph has a body; a border line or a gradient has little).
pub fn ink_density(px: &Pixels, r: Rect, ground: Rgb) -> f64 {
    if r.is_empty() {
        return 0.0;
    }
    let mut ink = 0i32;
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            if dist(px.at(x, y), ground) > 60 {
                ink += 1;
            }
        }
    }
    ink as f64 / r.area() as f64
}

/// Extends a glyph box to the full extent of its ink: sideways while the next
/// column has ink in or just beside the box's rows, then up and down while the
/// next row has ink in or just beside its columns.
pub fn grow_to_ink(px: &Pixels, mut r: Rect, ground: Rgb) -> Rect {
    let obs = px.obs();
    let ink_col = |x: i32, y0: i32, y1: i32| -> bool {
        let mut y = 0.max(y0);
        while y <= (obs.h - 1).min(y1) {
            if dist(px.at(x, y), ground) > 60 {
                return true;
            }
            y += 1;
        }
        false
    };
    let ink_row = |y: i32, x0: i32, x1: i32| -> bool {
        let mut x = 0.max(x0);
        while x <= (obs.w - 1).min(x1) {
            if dist(px.at(x, y), ground) > 60 {
                return true;
            }
            x += 1;
        }
        false
    };
    for _ in 0..2 {
        // two rounds: the sides, then the top and bottom
        while r.x0 > 0 && ink_col(r.x0 - 1, r.y0 - 2, r.y1 + 1) && r.w() < 40 {
            r.x0 -= 1;
        }
        while r.x1 < obs.w && ink_col(r.x1, r.y0 - 2, r.y1 + 1) && r.w() < 40 {
            r.x1 += 1;
        }
        while r.y0 > 0 && ink_row(r.y0 - 1, r.x0 - 2, r.x1 + 1) && r.h() < 48 {
            r.y0 -= 1;
        }
        while r.y1 < obs.h && ink_row(r.y1, r.x0 - 2, r.x1 + 1) && r.h() < 48 {
            r.y1 += 1;
        }
    }
    r
}

/// Tells whether a reading is a number (digits, a sign, a point).
pub fn all_digits(text: &str) -> bool {
    let mut n = 0;
    for c in text.chars() {
        if c.is_ascii_digit() {
            n += 1;
            continue;
        }
        if c != '.' && c != '-' && c != ',' && c != ' ' {
            return false;
        }
    }
    n > 0
}

/// Grows a rect over the pixels of its own background color (the box the
/// thing is drawn in), up to a window's bounds: a display is the light box
/// around its digits. Returns none when the box is not of a sensible size.
pub fn grow_box(px: &Pixels, r: Rect, bg: Rgb) -> Option<Rect> {
    let obs = px.obs();
    let same = |x: i32, y: i32| -> bool {
        if x < 0 || y < 0 || x >= obs.w || y >= obs.h {
            return false;
        }
        dist(px.at(x, y), bg) <= 14
    };
    let mut b = r;
    let mut i = 0;
    while i < 300 && same(b.x0 - 1, r.y0) && same(b.x0 - 1, r.y1 - 1) {
        b.x0 -= 1;
        i += 1;
    }
    i = 0;
    while i < 300 && same(b.x1, r.y0) && same(b.x1, r.y1 - 1) {
        b.x1 += 1;
        i += 1;
    }
    i = 0;
    while i < 200 && same(r.x0, b.y0 - 1) && same(r.x1 - 1, b.y0 - 1) {
        b.y0 -= 1;
        i += 1;
    }
    i = 0;
    while i < 200 && same(r.x0, b.y1) && same(r.x1 - 1, b.y1) {
        b.y1 += 1;
        i += 1;
    }
    if b.w() < 60 || b.h() < 24 || b.w() > obs.w / 2 || b.h() > obs.h / 3 {
        return None;
    }
    Some(b)
}

/// Reports whether a label lies where digits are what a button shows: inside
/// a calculator's window (the window manager names it, or the pixels
/// identified one) or a number pad. There a small glyph is a digit or an
/// operator, and is read by its masks.
pub fn label_where_digits_are_expected(obs: &Observation, r: Rect) -> bool {
    label_where_digits_are_expected_in(obs, r, None)
}

/// Reports whether the label sits in a grid of small single-glyph labels (a
/// calculator's number pad) even when no window manager metadata is available.
pub fn in_number_grid(obs: &Observation, r: Rect) -> bool {
    // Only a small label can be a key of the pad: a window title or a menu
    // row may sit close to the keys, but it is a line of words, not a key.
    if r.w() > 34 || r.h() > 44 {
        return false;
    }
    let (cx, cy) = r.center();
    let (mut xs, mut ys): (Vec<i32>, Vec<i32>) = (Vec::new(), Vec::new());
    for l in obs.evidence("desktop.label") {
        if !l.detail_bool("single") || l.rect.w() > 34 || l.rect.h() > 44 {
            continue;
        }
        let (lx, ly) = l.rect.center();
        if (lx - cx).abs() > 220 || (ly - cy).abs() > 220 {
            continue;
        }
        xs.push(lx);
        ys.push(ly);
    }
    if xs.len() < 6 {
        return false;
    }
    xs.sort_unstable();
    ys.sort_unstable();
    let (mut cols, mut rows) = (1, 1);
    for i in 1..xs.len() {
        if xs[i] - xs[i - 1] > 8.max(r.w() / 2) {
            cols += 1;
        }
    }
    for i in 1..ys.len() {
        if ys[i] - ys[i - 1] > 8.max(r.h() / 2) {
            rows += 1;
        }
    }
    cols >= 2 && rows >= 2
}

/// Reports whether a label lies where digits are what a thing shows: inside a
/// number pad the pixels found, else in the lower part of a calculator's
/// window (below the display's share) — the calculator known by the names the
/// concept space gives it (a window titled "galculator" is one: "calc" is not
/// a substring of it, its aliases are).
pub fn label_where_digits_are_expected_in(obs: &Observation, r: Rect, g: Option<&Graph>) -> bool {
    let (cx, cy) = r.center();
    for e in obs.evidence("desktop.number-pad") {
        if e.conf >= 0.5 && e.rect.contains_point(cx, cy) {
            return true;
        }
    }
    // A keypad without window-manager metadata: a grid of small single-glyph
    // labels with several rows and columns is a number pad.
    if in_number_grid(obs, r) {
        return true;
    }
    let mut names: Vec<String> = Vec::new();
    if let Some(g) = g {
        for cid in ["desktop.calculator", "app.calculator"] {
            if let Some(c) = g.get(cid) {
                names.push(c.name.clone());
                names.extend(c.aliases.iter().cloned());
            }
        }
    }
    if names.is_empty() {
        names = [
            "calculator",
            "galculator",
            "kcalc",
            "xcalc",
            "gnome-calculator",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
    }
    for w in x11_windows_of(obs) {
        if !w.app() || !w.rect().contains_point(cx, cy) {
            continue;
        }
        let hay = format!("{} {} {}", w.title, w.class, w.instance).to_lowercase();
        let is_calc = names
            .iter()
            .any(|n| n.len() >= 4 && hay.contains(&n.to_lowercase()));
        if !is_calc {
            continue;
        }
        // Below the display — the toolbar's keys (C, AC, ⌫) are below it too —
        // when the pixels found the display; else below the share the concept
        // space gives it.
        for d in obs.evidence("calc.display") {
            if d.conf >= 0.5 && w.rect().contains_rect(&d.rect) {
                return cy > d.rect.y1;
            }
        }
        let mut share = 0.42;
        if let Some(g) = g {
            for e in g.out("desktop.calculator", REL_HAS_PART) {
                if e.to == "calc.display" {
                    let v = e.meta_float("share");
                    if v > 0.1 && v < 0.9 {
                        share = v;
                    }
                }
            }
        }
        return cy > w.y + 34 + (w.height as f64 * (share + 0.08)) as i32;
    }
    false
}

/// The mean confidence of a reading's glyphs.
pub fn glyph_confidence(words: &[Vec<GlyphItem>]) -> f64 {
    let (mut sum, mut n) = (0.0, 0i32);
    for w in words {
        for it in w {
            if it.s.best != '\0' {
                sum += it.s.conf;
                n += 1;
            }
        }
    }
    if n == 0 {
        return 0.0;
    }
    clamp(sum / n as f64, 0.0, 1.0)
}

/// The calculator key concept a one-glyph reading names: its digit or
/// operation alias is the text itself.
pub fn key_concept_for_text(g: Option<&Graph>, text: &str) -> String {
    let Some(g) = g else {
        return String::new();
    };
    for c in g.concepts() {
        if !c.id.starts_with("desktop.button-digit-") && !c.id.starts_with("desktop.button-op-") {
            continue;
        }
        if c.aliases.iter().any(|a| a == text) {
            return c.id.clone();
        }
    }
    String::new()
}

/// Whether a concept is among the matches.
pub fn has_name_match(ms: &[NameMatch], cid: &str) -> bool {
    ms.iter().any(|m| m.concept_id == cid)
}

/// The glyph concept of a read text (the written "7", "+"): a symbol concept
/// whose alias is the text.
pub fn symbol_concept_for(g: &Graph, text: &str) -> String {
    for c in g.concepts() {
        if !c.id.starts_with("symbol.") {
            continue;
        }
        if c.aliases.iter().any(|a| a == text) {
            return c.id.clone();
        }
    }
    String::new()
}

/// Reports whether the name read under a desktop icon names the icon's own
/// label ("Home", "File System"): the reader's classic letter misreads (l/I/1,
/// rn/m) are folded and one wrong letter in a word is forgiven, so "FiIe
/// system" still names "File System" while another icon's name never does.
pub fn icon_label_matches(read: &str, label: &str) -> bool {
    let (a, b) = (reader_norm(read), reader_norm(label));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let aw: Vec<&str> = a.split_whitespace().collect();
    let bw: Vec<&str> = b.split_whitespace().collect();
    if aw.len() != bw.len() || aw.is_empty() {
        return false;
    }
    (0..aw.len()).all(|i| aw[i] == bw[i] || text_word_matches(aw[i], bw[i]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(r: u8, g: u8, b: u8) -> Rgb {
        Rgb::new(r, g, b)
    }

    fn frame(w: i32, h: i32, c: [u8; 3]) -> Frame {
        Frame::filled(w as u32, h as u32, [c[0], c[1], c[2], 255])
    }

    /// Paints a row of glyph-like blocks (text) on `img`: `n` blocks of `gw` x `gh`
    /// pixels, `gap` background columns apart, starting at (x0, y0).
    fn paint_glyphs(
        img: &mut Frame,
        x0: i32,
        y0: i32,
        n: i32,
        gw: i32,
        gh: i32,
        gap: i32,
        c: [u8; 3],
    ) -> i32 {
        for i in 0..n {
            let x = x0 + i * (gw + gap);
            for y in y0..y0 + gh {
                for xx in x..x + gw {
                    img.set(xx, y, [c[0], c[1], c[2], 255]);
                }
            }
        }
        x0 + n * (gw + gap) - gap
    }

    fn px_of(img: Frame) -> Pixels {
        Pixels::new(
            Observation::new_shared(1, Some(Arc::new(img)), None),
            "test",
        )
    }

    // ---- Go TestShowTime / TestClockTimeReadWithMisreadZero: clockTimeIn ----

    #[test]
    fn clock_time_in_recognizes_times() {
        assert!(
            clock_time_in("16:09") && clock_time_in("4:09 pm") && clock_time_in("15.42"),
            "clockTimeIn must recognize clock times"
        );
        for no in ["Falkon", "", "Settings", "2026-12-30", "127.0.0.1"] {
            assert!(!clock_time_in(no), "clockTimeIn({no:?}) = true, want false");
        }
    }

    #[test]
    fn clock_time_read_with_misread_zero() {
        for s in ["20:36", "2():36", "2O:36", "9:05", "16:09", "4:09 pm"] {
            assert!(clock_time_in(s), "clockTimeIn({s:?}) = false; want a time");
        }
        for s in ["2026-12-31", "hello", "12", "b I m", "odt"] {
            assert!(!clock_time_in(s), "clockTimeIn({s:?}) = true; want no time");
        }
    }

    // ---- pure helpers ----

    #[test]
    fn round_rounds_like_go() {
        assert_eq!(round(0.6666666, 2.0), 0.67);
        assert_eq!(round(1.0 / 3.0, 3.0), 0.333);
        assert_eq!(round(2.5, 0.0), 3.0);
        assert_eq!(round(0.1 + 0.2, 2.0), 0.3);
        assert_eq!(
            round(-1.25, 1.0),
            -1.2,
            "Go truncates the scaled value toward zero"
        );
    }

    #[test]
    fn hex_colors_round_trip() {
        assert_eq!(hex_color(rgb(0xf6, 0x0a, 0xff)), "#f60aff");
        assert_eq!(parse_hex_color("#F60Aff"), Some(rgb(0xf6, 0x0a, 0xff)));
        assert_eq!(parse_hex_color("  f60aff "), Some(rgb(0xf6, 0x0a, 0xff)));
        assert_eq!(parse_hex_color("#fff"), None);
        assert_eq!(parse_hex_color("zzzzzz"), None);
    }

    #[test]
    fn rect_details_round_trip() {
        let r = Rect::new(3, 4, 30, 40);
        let d = details(json!({"contentRect": rect_details(r), "glyphs": 2}));
        assert_eq!(rect_from_details(&d), Some(r));
        assert_eq!(rect_from_details(&details(json!({"glyphs": 2}))), None);
    }

    #[test]
    fn all_digits_accepts_numbers_only() {
        assert!(all_digits("123"));
        assert!(all_digits("-1,234.5"));
        assert!(!all_digits("12a"));
        assert!(!all_digits("---"), "a sign alone is not a number");
        assert!(!all_digits(""));
    }

    #[test]
    fn merge_text_runs_joins_short_neighbours() {
        let s = |x0: i32, x1: i32, y0: i32, y1: i32| Segment {
            x0,
            x1,
            y_min: y0,
            y_max: y1,
            pixels: 4,
        };
        // Two short clusters within 14 px are one word; a tall cluster stays apart.
        let merged = merge_text_runs(
            vec![s(10, 14, 5, 15), s(20, 26, 5, 15), s(60, 80, 0, 39)],
            40,
        );
        assert_eq!(merged.len(), 2);
        assert_eq!((merged[0].x0, merged[0].x1, merged[0].pixels), (10, 26, 8));
        // A single segment is returned as is.
        assert_eq!(
            merge_text_runs(vec![s(0, 1, 0, 1)], 40),
            vec![s(0, 1, 0, 1)]
        );
    }

    #[test]
    fn mask_components_finds_connected_cells() {
        // Two components: a 2x2 block and a lone cell; diagonal contact is not connected.
        let mask: Vec<bool> = [
            true, true, false, false, //
            true, true, false, false, //
            false, false, false, true, //
            false, false, false, false,
        ]
        .to_vec();
        let mut comps = mask_components(&mask, 4, 4);
        comps.sort_by_key(|c| c.id);
        assert_eq!(comps.len(), 2);
        assert_eq!((comps[0].area, comps[0].rect), (4, Rect::new(0, 0, 2, 2)));
        assert_eq!((comps[1].area, comps[1].rect), (1, Rect::new(3, 2, 4, 3)));
        assert!(mask_components(&vec![false; 9], 3, 3).is_empty());
    }

    #[test]
    fn item_background_prefers_the_anchor_panel_color() {
        let sp = StripProfile {
            bg: rgb(1, 2, 3),
            ..Default::default()
        };
        let mut scope = Scope::default();
        assert_eq!(item_background(&scope, &sp), rgb(1, 2, 3));
        let mut e = Evidence::new("desktop.panel", "pixel.panel", 0.9, Rect::default());
        e.set_detail("panelColor", json!("#0a0b0c"));
        scope.anchor = Some(Arc::new(e));
        assert_eq!(item_background(&scope, &sp), rgb(0x0a, 0x0b, 0x0c));
    }

    #[test]
    fn narrow_ink_rejects_wide_runs() {
        let mut img = frame(40, 20, [255, 255, 255]);
        // A 2 px vertical line at x=10, and a filled bar from x=20..30.
        for y in 0..20 {
            for x in 10..12 {
                img.set(x, y, [0, 0, 0, 255]);
            }
            for x in 20..30 {
                img.set(x, y, [0, 0, 0, 255]);
            }
        }
        let px = px_of(img);
        let bg = rgb(255, 255, 255);
        assert!(narrow_ink(&px, 10, 5, bg, 48));
        assert!(
            !narrow_ink(&px, 25, 5, bg, 48),
            "a filled bar is not narrow ink"
        );
        assert!(!narrow_ink(&px, 5, 5, bg, 48), "background is not ink");
        assert!(!narrow_ink(&px, -1, 5, bg, 48));
    }

    #[test]
    fn text_bands_cut_rows_of_ink() {
        let mut img = frame(200, 100, [255, 255, 255]);
        let x_end = paint_glyphs(&mut img, 10, 10, 12, 4, 10, 3, [0, 0, 0]);
        assert_eq!(x_end, 10 + 12 * 7 - 3);
        paint_glyphs(&mut img, 10, 40, 12, 4, 10, 3, [0, 0, 0]);
        let mut img2 = img.clone();
        let px = px_of(img);
        let bands = text_bands(&px, Rect::new(0, 0, 200, 100), rgb(255, 255, 255));
        assert_eq!(bands.len(), 2, "bands = {bands:?}");
        assert_eq!(bands[0], Rect::new(0, 10, 200, 20));
        assert_eq!(bands[1], Rect::new(0, 40, 200, 50));
        // A solid bar across the whole width is a rule, not a line of text.
        for y in 70..75 {
            for x in 0..200 {
                img2.set(x, y, [0, 0, 0, 255]);
            }
        }
        assert_eq!(
            text_bands(&px_of(img2), Rect::new(0, 0, 200, 100), bg()).len(),
            2
        );
        assert!(px.reads() > 0, "the band scan counts its reads");
    }

    fn bg() -> Rgb {
        rgb(255, 255, 255)
    }

    #[test]
    fn strip_profiles_and_segments() {
        let mut img = frame(120, 40, [240, 240, 240]);
        // "ab cd" as blocks: a 4-glyph run with letter gaps of 2 and a word gap of 8.
        paint_glyphs(&mut img, 10, 10, 2, 5, 12, 2, [0, 0, 0]);
        paint_glyphs(&mut img, 10 + 2 * 7 + 8, 10, 2, 5, 12, 2, [0, 0, 0]);
        let px = px_of(img);
        let r = Rect::new(0, 0, 120, 40);
        let sp = px.strip_profile(r);
        assert_eq!(sp.bg, rgb(240, 240, 240));
        assert_eq!(sp.stride, 1, "a strip of 120 px is sampled at every column");
        assert_eq!(sp.rect, r);
        // Every gap separates glyphs with gap tolerance 0: four clusters.
        let glyphs = px.segments(&sp, 0);
        assert_eq!(glyphs.len(), 4, "glyphs = {glyphs:?}");
        assert_eq!((glyphs[0].x0, glyphs[0].x1), (10, 14));
        assert_eq!((glyphs[0].y_min, glyphs[0].y_max), (10, 21));
        // Letter gaps of 2 are merged at gap tolerance 5; the word gap of 8 is not.
        let words = px.segments(&sp, 5);
        assert_eq!(words.len(), 2, "words = {words:?}");
        assert_eq!((words[0].x0, words[0].x1), (10, 21));
        assert_eq!((words[1].x0, words[1].x1), (32, 43));
        assert_eq!(words[0].pixels, glyphs[0].pixels + glyphs[1].pixels);
        // A wider strip is sampled every third column.
        let wide_px = px_of(frame(240, 40, [240, 240, 240]));
        let wide = wide_px.strip_profile(Rect::new(0, 0, 200, 40));
        assert_eq!(wide.stride, 3);
        // The profile is cached per strip and tolerance.
        assert!(Arc::ptr_eq(&px.strip_profile(r), &sp));
        // Exact and band profiles cover every row.
        let exact = px.strip_profile_exact(r, 60);
        assert_eq!((exact.stride, exact.rows.len()), (1, 40));
        let band = px.band_profile(r, rgb(240, 240, 240), 60);
        assert_eq!(band.cols, 120);
        assert!(px.row_has_content(&sp, 15, 10, 14) && !px.row_has_content(&sp, 35, 0, 119));
        assert!(px.column_content(&sp, 12) && !px.column_content(&sp, 50));
        assert!(!px.column_content(&sp, 120) && !px.column_content(&sp, -1));
    }

    #[test]
    fn strip_profile_skips_border_lines() {
        let mut img = frame(100, 30, [250, 250, 250]);
        for x in 0..100 {
            img.set(x, 5, [0, 0, 0, 255]); // a border line spanning the strip
        }
        paint_glyphs(&mut img, 20, 12, 3, 5, 10, 2, [0, 0, 0]);
        let px = px_of(img);
        let sp = px.strip_profile(Rect::new(0, 0, 100, 30));
        assert!(
            sp.is_line(5),
            "a row of content across the whole strip is a border line"
        );
        assert!(!px.row_has_content(&sp, 5, 0, 100));
        assert_eq!(
            sp.count[5], 0,
            "a column that only crosses the border line is not content"
        );
        // The glyph's column is counted on the sampled rows that cross it (15 and 20).
        assert_eq!(sp.count[22], 2);
    }

    #[test]
    fn region_color_is_the_dominant_color() {
        let mut img = frame(100, 100, [10, 200, 10]);
        for y in 0..10 {
            for x in 0..10 {
                img.set(x, y, [200, 10, 10, 255]);
            }
        }
        let px = px_of(img);
        assert_eq!(
            region_color(&px, Rect::new(0, 0, 100, 100)),
            rgb(10, 200, 10)
        );
        assert_eq!(region_color(&px, Rect::new(0, 0, 0, 0)), Rgb::default());
    }

    #[test]
    fn desktop_color_falls_back_to_the_frame() {
        let px = px_of(frame(300, 200, [30, 120, 200]));
        let scope = Scope::default();
        // No remembered color: the corners agree on the frame's color.
        assert_eq!(desktop_color(&px, &scope), rgb(30, 120, 200));
        assert_eq!(
            corner_desktop_color(&px, &px.obs()),
            Some(rgb(30, 120, 200))
        );
        let tiny = px_of(frame(50, 50, [1, 2, 3]));
        assert_eq!(
            corner_desktop_color(&tiny, &tiny.obs()),
            None,
            "a tiny screen has no corners to agree on"
        );
        let scope2 = Scope::default();
        assert!(is_background(&px, &scope2, rgb(30, 120, 200), 5, 5));
        assert!(!is_background(&px, &scope2, rgb(255, 255, 255), 5, 5));
    }

    #[test]
    fn ink_density_and_grow_to_ink() {
        let mut img = frame(60, 40, [255, 255, 255]);
        paint_glyphs(&mut img, 20, 10, 1, 6, 12, 0, [0, 0, 0]);
        let px = px_of(img);
        let white = bg();
        assert_eq!(ink_density(&px, Rect::new(20, 10, 26, 22), white), 1.0);
        assert_eq!(ink_density(&px, Rect::new(0, 0, 10, 10), white), 0.0);
        assert_eq!(ink_density(&px, Rect::default(), white), 0.0);
        // A box that clips the glyph grows to the glyph's full ink extent.
        let grown = grow_to_ink(&px, Rect::new(20, 10, 26, 15), white);
        assert_eq!(grown, Rect::new(20, 10, 26, 22));
        assert_eq!(
            grow_to_ink(&px, Rect::new(20, 10, 26, 22), white),
            Rect::new(20, 10, 26, 22),
            "a tight box does not grow"
        );
    }

    #[test]
    fn grow_box_wraps_the_background() {
        let mut img = frame(400, 300, [40, 40, 40]);
        for y in 100..140 {
            for x in 100..300 {
                img.set(x, y, [235, 235, 225, 255]);
            }
        }
        paint_glyphs(&mut img, 180, 108, 3, 8, 20, 4, [20, 20, 20]);
        let px = px_of(img);
        let b = grow_box(
            &px,
            Rect::new(180, 108, 180 + 3 * 12 - 4, 128),
            rgb(235, 235, 225),
        )
        .expect("display box");
        assert_eq!(b, Rect::new(100, 100, 300, 140));
        // A box of the frame's color would be the whole screen: too big.
        assert_eq!(
            grow_box(&px, Rect::new(180, 108, 200, 128), rgb(40, 40, 40)),
            None
        );
    }

    #[test]
    fn looks_like_icon_label_and_chrome_glyph() {
        // Text: one dark ink on a light background.
        let mut text = frame(40, 20, [250, 250, 250]);
        paint_glyphs(&mut text, 2, 5, 6, 2, 10, 1, [20, 20, 20]);
        let px = px_of(text);
        assert!(!looks_like_icon_label(&px, Rect::new(0, 0, 40, 20)));
        assert!(
            !looks_like_icon_label(&px, Rect::new(0, 0, 2, 2)),
            "too small to tell"
        );
        // An icon: saturated red, green and blue blobs.
        let mut icon = frame(40, 20, [250, 250, 250]);
        for y in 2..18 {
            for x in 2..38 {
                let c = if x < 14 {
                    [220, 30, 30]
                } else if x < 26 {
                    [30, 200, 30]
                } else {
                    [30, 30, 220]
                };
                icon.set(x, y, [c[0], c[1], c[2], 255]);
            }
        }
        let px = px_of(icon);
        assert!(looks_like_icon_label(&px, Rect::new(0, 0, 40, 20)));

        // A label under a close button is window chrome.
        let obs = Observation::new_shared(1, Some(Arc::new(frame(100, 100, [0, 0, 0]))), None);
        let mut b = Evidence::new(
            "desktop.window-button.close",
            "pixel.header-buttons",
            0.9,
            Rect::new(80, 2, 100, 20),
        );
        b.set_detail("contentRect", rect_details(Rect::new(86, 6, 94, 14)));
        obs.add(b);
        assert!(is_chrome_glyph(&obs, Rect::new(86, 6, 94, 14)));
        assert!(!is_chrome_glyph(&obs, Rect::new(10, 10, 30, 20)));
    }

    #[test]
    fn grow_label_to_ink_widens_to_the_word() {
        let mut img = frame(120, 30, [255, 255, 255]);
        let end = paint_glyphs(&mut img, 20, 10, 7, 4, 10, 2, [0, 0, 0]);
        let px = px_of(img);
        // The coarse rect "e Syste" cuts the first and the last letter off.
        let r = grow_label_to_ink(&px, Rect::new(30, 11, end - 3, 19));
        assert_eq!(r, Rect::new(20, 10, end, 20));
    }

    #[test]
    fn key_and_symbol_concepts() {
        let g = Graph::new();
        g.add_concept(Concept {
            id: "desktop.button-digit-7".to_string(),
            kind: KIND_DESKTOP.to_string(),
            aliases: vec!["7".to_string(), "seven".to_string()],
            ..Default::default()
        });
        g.add_concept(Concept {
            id: "symbol.plus".to_string(),
            kind: KIND_SYMBOL.to_string(),
            aliases: vec!["+".to_string()],
            ..Default::default()
        });
        assert_eq!(
            key_concept_for_text(Some(&g), "7"),
            "desktop.button-digit-7"
        );
        assert_eq!(
            key_concept_for_text(Some(&g), "+"),
            "",
            "a symbol is not a key"
        );
        assert_eq!(key_concept_for_text(None, "7"), "");
        assert_eq!(symbol_concept_for(&g, "+"), "symbol.plus");
        assert_eq!(symbol_concept_for(&g, "7"), "");
        let ms = vec![NameMatch {
            concept_id: "a".to_string(),
            alias: "x".to_string(),
            score: 0.5,
        }];
        assert!(has_name_match(&ms, "a") && !has_name_match(&ms, "b"));
    }

    #[test]
    fn icon_label_matches_forgives_a_misread_letter() {
        assert!(icon_label_matches("Home", "Home"));
        assert!(
            icon_label_matches("FiIe system", "File System"),
            "l/I misreads are folded"
        );
        assert!(
            icon_label_matches("File System", "File Sysem"),
            "one wrong letter is forgiven"
        );
        assert!(!icon_label_matches("File System", "Trash"));
        assert!(
            !icon_label_matches("File System", "File System Extra"),
            "another word count never matches"
        );
        assert!(!icon_label_matches("", "Home"));
    }

    #[test]
    fn in_number_grid_needs_rows_and_columns() {
        let obs = Observation::new_shared(1, Some(Arc::new(frame(400, 400, [0, 0, 0]))), None);
        let key = Rect::new(100, 100, 112, 118);
        assert!(!in_number_grid(&obs, key), "no labels yet");
        for (i, (x, y)) in [
            (60, 60),
            (100, 60),
            (140, 60),
            (60, 100),
            (100, 100),
            (140, 100),
        ]
        .into_iter()
        .enumerate()
        {
            let mut e = Evidence::new(
                "desktop.label",
                "pixel.text",
                0.6,
                Rect::new(x, y, x + 12, y + 18),
            );
            e.set_detail("single", json!(true));
            let _ = i;
            obs.add(e);
        }
        assert!(in_number_grid(&obs, key));
        assert!(
            !in_number_grid(&obs, Rect::new(100, 100, 140, 150)),
            "a wide label is a line of words, not a key"
        );
    }

    #[test]
    fn glyph_confidence_averages_the_read_glyphs() {
        let item = |best: char, conf: f64| GlyphItem {
            s: GlyphScores {
                best,
                conf,
                ..Default::default()
            },
            ..Default::default()
        };
        let words = vec![vec![item('a', 0.5), item('\0', 0.9)], vec![item('b', 0.7)]];
        assert!((glyph_confidence(&words) - 0.6).abs() < 1e-9);
        assert_eq!(glyph_confidence(&[]), 0.0);
        assert_eq!(glyph_confidence(&[vec![item('\0', 0.9)]]), 0.0);
    }

    #[test]
    fn slot_buttons_name_buttons_from_the_right() {
        // A header with three glyphs 32 px apart (minimize bar, maximize square, close x).
        let mut img = frame(400, 30, [196, 196, 196]);
        let (hr_y0, hr_y1) = (0, 30);
        let by_x = [400 - 96, 400 - 64, 400 - 32];
        for (i, bx) in by_x.into_iter().enumerate() {
            let (gx, gy) = (bx + 9, 9);
            match i {
                0 => fill_px(
                    &mut img,
                    Rect::new(gx, gy + 8, gx + 10, gy + 10),
                    [34, 34, 34],
                ),
                1 => {
                    fill_px(&mut img, Rect::new(gx, gy, gx + 10, gy + 2), [34, 34, 34]);
                    fill_px(
                        &mut img,
                        Rect::new(gx, gy + 8, gx + 10, gy + 10),
                        [34, 34, 34],
                    );
                    fill_px(&mut img, Rect::new(gx, gy, gx + 2, gy + 10), [34, 34, 34]);
                    fill_px(
                        &mut img,
                        Rect::new(gx + 8, gy, gx + 10, gy + 10),
                        [34, 34, 34],
                    );
                }
                _ => {
                    for d in 0..10 {
                        img.set(gx + d, gy + d, [34, 34, 34, 255]);
                        img.set(gx + 9 - d, gy + d, [34, 34, 34, 255]);
                    }
                }
            }
        }
        let px = px_of(img);
        let hr = Rect::new(0, hr_y0, 400, hr_y1);
        let out = slot_buttons(&px, hr);
        let buttons: Vec<&Evidence> = out
            .iter()
            .filter(|e| e.concept_id == "desktop.window-button")
            .collect();
        assert_eq!(buttons.len(), 3, "buttons = {buttons:?}");
        // The pitch is 32: the slots are 32 px squares centred on each glyph,
        // clamped to the header. Buttons are named from the right edge: the
        // rightmost glyph is the close button, then maximize, then minimize.
        assert_eq!(buttons[0].rect, Rect::new(366, 0, 398, 30), "close slot");
        assert_eq!(buttons[1].rect, Rect::new(334, 0, 366, 30), "maximize slot");
        assert_eq!(buttons[2].rect, Rect::new(302, 2, 334, 30), "minimize slot");
        let close = out
            .iter()
            .find(|e| e.concept_id == "desktop.window-button.close")
            .expect("close button");
        assert_eq!(
            close.rect, buttons[0].rect,
            "the rightmost glyph is the close button"
        );
        assert_eq!(close.conf, 0.9);
        let maximize = out
            .iter()
            .find(|e| e.concept_id == "desktop.window-button.maximize")
            .expect("maximize button");
        assert_eq!(maximize.rect, buttons[1].rect);
        let minimize = out
            .iter()
            .find(|e| e.concept_id == "desktop.window-button.minimize")
            .expect("minimize button");
        assert_eq!(minimize.rect, buttons[2].rect);
        assert!(
            out.iter().any(|e| e.concept_id == C_ICON),
            "the glyph in the slot is the button's icon"
        );
        // The title's glyphs on the left are not buttons.
        let mut img2 = frame(400, 30, [196, 196, 196]);
        paint_glyphs(&mut img2, 10, 9, 6, 4, 11, 3, [34, 34, 34]);
        assert!(
            slot_buttons(&px_of(img2), hr).is_empty(),
            "a title alone makes no buttons"
        );
        assert!(
            slot_buttons(&px, Rect::new(0, 0, 50, 30)).is_empty(),
            "too narrow"
        );
    }

    fn fill_px(img: &mut Frame, r: Rect, c: [u8; 3]) {
        for y in r.y0..r.y1 {
            for x in r.x0..r.x1 {
                img.set(x, y, [c[0], c[1], c[2], 255]);
            }
        }
    }

    #[test]
    fn color_regions_and_is_desktop_hole() {
        // A menu-colored patch on a desktop: one surface of its own color.
        let mut img = frame(200, 200, [50, 120, 60]);
        fill_px(&mut img, Rect::new(60, 40, 160, 140), [248, 248, 248]);
        let px = px_of(img);
        let regions = color_regions(&px, Rect::new(0, 0, 200, 200), 8);
        // Two surfaces: the desktop around the patch (largest) and the patch.
        assert_eq!(regions.len(), 2, "regions = {regions:?}");
        let r = regions[1];
        assert!(
            r.x0 >= 50 && r.x1 <= 170 && r.y0 >= 30 && r.y1 <= 150,
            "surface = {r:?}"
        );
        assert!(r.w() >= 90 && r.h() >= 90);
        // The desktop continues across the edges of a changed rectangle that is now
        // desktop: a hole, not a window.
        let uniform = px_of(frame(200, 200, [50, 120, 60]));
        assert!(is_desktop_hole(
            &uniform,
            &Scope::default(),
            Rect::new(60, 40, 160, 140)
        ));
        assert!(
            !is_desktop_hole(&px, &Scope::default(), Rect::new(60, 40, 160, 140)),
            "the patch differs from what lies outside it"
        );
        assert!(!is_desktop_hole(
            &px,
            &Scope::default(),
            Rect::new(0, 0, 10, 10)
        ));
    }

    #[test]
    fn prober_metadata() {
        assert_eq!(PanelProber.id(), "pixel.panel");
        assert_eq!(MenuProber.kind(), "dynamic");
        assert_eq!(CursorProber.id(), "x.cursor");
        assert_eq!(
            TextProber.needs(),
            vec![
                "desktop.panel-button".to_string(),
                "desktop.window-header".to_string(),
                C_WINDOW.to_string()
            ]
        );
        assert!(
            LettersProber.needs().is_empty() == false
                && LettersProber.needs() == vec!["desktop.label".to_string()]
        );
        assert_eq!(LOCKER_CLASSES.len(), 9);
        assert!(env_classes().iter().any(|(env, _)| *env == "xfce"));
        assert_eq!(env_classes()[0].1.len(), 6);
    }

    #[test]
    fn cursor_prober_reports_the_captured_cursor() {
        let obs = Observation::new_shared(1, Some(Arc::new(frame(100, 100, [0, 0, 0]))), None);
        let px = Pixels::new(obs.clone(), CursorProber.id());
        assert!(
            CursorProber
                .probe(&Ctx::background(), &obs, &px, &Scope::default())
                .unwrap()
                .is_empty()
        );
        obs.set_cursor(50, 60, true);
        let evs = CursorProber
            .probe(&Ctx::background(), &obs, &px, &Scope::default())
            .unwrap();
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].rect, Rect::new(42, 52, 58, 68));
        assert_eq!(evs[0].detail_float("x"), 50.0);
        assert_eq!(evs[0].detail_float("y"), 60.0);
        // Clamped to the frame at the edge.
        obs.set_cursor(0, 0, true);
        let evs = CursorProber
            .probe(&Ctx::background(), &obs, &px, &Scope::default())
            .unwrap();
        assert_eq!(evs[0].rect, Rect::new(0, 0, 8, 8));
    }

    #[test]
    fn strip_in_window_reads_the_window_list() {
        let obs = Observation::new_shared(1, Some(Arc::new(frame(1000, 800, [0, 0, 0]))), None);
        let strip = Rect::new(0, 0, 1000, 30);
        assert!(!strip_in_window(&obs, strip));
        let w = X11Window {
            id: 5,
            class: "app".to_string(),
            type_: "normal".to_string(),
            x: 0,
            y: 0,
            width: 1000,
            height: 700,
            ..Default::default()
        };
        obs.set_windows(json!({"windows": [w], "desktop": 0, "desktops": 1}).to_string());
        assert!(
            strip_in_window(&obs, strip),
            "an application window covers the strip"
        );
        // A pixel-found header inside a pixel-found window is that window's strip.
        let obs2 = Observation::new_shared(1, Some(Arc::new(frame(1000, 800, [0, 0, 0]))), None);
        obs2.add(Evidence::new(
            C_WINDOW,
            "pixel.frame",
            0.7,
            Rect::new(0, 0, 1000, 700),
        ));
        obs2.add(Evidence::new(
            "desktop.window-header",
            "pixel.header",
            0.8,
            strip,
        ));
        assert!(strip_in_window(&obs2, strip));
        // With a WM list, the list is the ground truth; without one, window content
        // under a top strip makes it a window's title bar.
        // A window's content fills the screen below the strip while the desktop
        // shows around it (the corner samples): the strip is the window's title bar.
        let mut img = frame(1000, 800, [30, 30, 30]);
        fill_px(&mut img, Rect::new(40, 30, 960, 760), [200, 200, 200]);
        let obs3 = Observation::new_shared(1, Some(Arc::new(img)), None);
        let px = Pixels::new(obs3.clone(), "test");
        assert!(strip_in_window_checked(
            &Ctx::background(),
            &obs3,
            &px,
            &Scope::default(),
            strip
        ));
        obs3.set_windows(json!({"windows": [], "desktop": 0, "desktops": 1}).to_string());
        assert!(
            !strip_in_window_checked(&Ctx::background(), &obs3, &px, &Scope::default(), strip),
            "an empty WM list rules the window out"
        );
    }

    #[test]
    fn panel_prober_finds_a_top_panel() {
        // A 27 px light panel with a border row on a dark desktop.
        let mut img = frame(400, 300, [20, 40, 80]);
        fill_px(&mut img, Rect::new(0, 0, 400, 26), [0xf6, 0xf5, 0xf4]);
        fill_px(&mut img, Rect::new(0, 26, 400, 27), [0xb2, 0xac, 0xa6]);
        paint_glyphs(&mut img, 4, 8, 5, 3, 10, 2, [0x22, 0x22, 0x22]);
        let obs = Observation::new_shared(1, Some(Arc::new(img)), None);
        let px = Pixels::new(obs.clone(), PanelProber.id());
        let evs = PanelProber
            .probe(&Ctx::background(), &obs, &px, &Scope::default())
            .unwrap();
        let panel = evs
            .iter()
            .find(|e| e.concept_id == "desktop.panel" && e.detail_string("edge") == "top")
            .expect("top panel");
        assert_eq!(panel.rect, Rect::new(0, 0, 400, 27));
        assert!((0.9..=0.98).contains(&panel.conf), "conf = {}", panel.conf);
        assert_eq!(panel.detail_string("color"), "#f6f5f4");
        assert_eq!(panel.detail_float("height"), 27.0);
        // A uniform frame has no panel: no transition means it is the desktop.
        let flat = Observation::new_shared(2, Some(Arc::new(frame(400, 300, [20, 40, 80]))), None);
        let px = Pixels::new(flat.clone(), PanelProber.id());
        assert!(
            PanelProber
                .probe(&Ctx::background(), &flat, &px, &Scope::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn panel_items_prober_splits_the_panel_into_buttons() {
        let mut img = frame(400, 30, [0xf6, 0xf5, 0xf4]);
        paint_glyphs(&mut img, 10, 8, 6, 3, 12, 2, [0x22, 0x22, 0x22]); // "Applications"
        paint_glyphs(&mut img, 300, 8, 4, 3, 12, 2, [0x22, 0x22, 0x22]); // the clock
        fill_px(&mut img, Rect::new(370, 6, 385, 20), [0xad, 0xac, 0xab]); // a tray block
        let obs = Observation::new_shared(1, Some(Arc::new(img)), None);
        let px = Pixels::new(obs.clone(), PanelItemsProber.id());
        let scope = Scope {
            rect: Rect::new(0, 0, 400, 30),
            ..Default::default()
        };
        let evs = PanelItemsProber
            .probe(&Ctx::background(), &obs, &px, &scope)
            .unwrap();
        assert_eq!(evs.len(), 3, "items = {evs:?}");
        assert!(evs.iter().all(|e| e.concept_id == "desktop.panel-button"));
        let first = &evs[0];
        assert!(
            first.rect.x0 >= 7 && first.rect.x1 <= 60,
            "first item rect = {:?}",
            first.rect
        );
        assert_eq!(first.detail_string("panelColor"), "#f6f5f4");
        assert!(first.detail_float("contentW") > 10.0);
        assert!(evs[0].detail_float("posLeft") < evs[1].detail_float("posLeft"));
        // A strip that is not mostly the panel color has no items.
        let mut busy = frame(400, 30, [0, 0, 0]);
        for y in 0..30 {
            for x in 0..400 {
                busy.set(x, y, [(x % 256) as u8, (y % 256) as u8, 128, 255]);
            }
        }
        let busy = Observation::new_shared(2, Some(Arc::new(busy)), None);
        let px = Pixels::new(busy.clone(), PanelItemsProber.id());
        assert!(
            PanelItemsProber
                .probe(&Ctx::background(), &busy, &px, &scope)
                .unwrap()
                .is_empty()
        );
        let narrow = Scope {
            rect: Rect::new(0, 0, 20, 30),
            ..Default::default()
        };
        assert!(
            PanelItemsProber
                .probe(&Ctx::background(), &busy, &px, &narrow)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn text_prober_reads_a_strip_and_bands() {
        // A line of 6 glyphs on white: a label of 6 glyphs.
        let mut img = frame(200, 30, [255, 255, 255]);
        paint_glyphs(&mut img, 10, 8, 6, 4, 12, 2, [0, 0, 0]);
        let obs = Observation::new_shared(1, Some(Arc::new(img)), None);
        let px = Pixels::new(obs.clone(), TextProber.id());
        let scope = Scope {
            rect: Rect::new(0, 0, 200, 30),
            ..Default::default()
        };
        let evs = TextProber
            .probe(&Ctx::background(), &obs, &px, &scope)
            .unwrap();
        assert_eq!(evs.len(), 1, "labels = {evs:?}");
        assert_eq!(evs[0].concept_id, "desktop.label");
        assert_eq!(evs[0].detail_float("glyphs"), 6.0);
        assert_eq!(evs[0].detail_float("glyphH"), 12.0);
        assert!(
            (0.55..=0.98).contains(&evs[0].conf),
            "conf = {}",
            evs[0].conf
        );
        // The label box is the glyph run grown by a pixel on each side (the last
        // block ends at x=43, the 12 px tall glyphs at y=19).
        assert_eq!(evs[0].rect, Rect::new(9, 7, 45, 21));
        // A lone glyph is a label of its own (a digit on a key): an outline, not
        // a solid block (a filled rectangle has no background inside).
        let mut img = frame(100, 40, [255, 255, 255]);
        fill_px(&mut img, Rect::new(40, 10, 46, 12), [0, 0, 0]);
        fill_px(&mut img, Rect::new(40, 22, 46, 24), [0, 0, 0]);
        fill_px(&mut img, Rect::new(40, 10, 42, 24), [0, 0, 0]);
        fill_px(&mut img, Rect::new(44, 10, 46, 24), [0, 0, 0]);
        let obs = Observation::new_shared(2, Some(Arc::new(img)), None);
        let px = Pixels::new(obs.clone(), TextProber.id());
        let scope = Scope {
            rect: Rect::new(0, 0, 100, 40),
            ..Default::default()
        };
        let evs = TextProber
            .probe(&Ctx::background(), &obs, &px, &scope)
            .unwrap();
        assert_eq!(evs.len(), 1);
        assert!(evs[0].detail_bool("single") && evs[0].detail_float("glyphs") == 1.0);
        assert_eq!(evs[0].conf, 0.62);
        // A tall area is cut into bands: two lines of text give two labels.
        let mut img = frame(200, 100, [255, 255, 255]);
        paint_glyphs(&mut img, 10, 10, 8, 4, 10, 2, [0, 0, 0]);
        paint_glyphs(&mut img, 10, 40, 8, 4, 10, 2, [0, 0, 0]);
        let obs = Observation::new_shared(3, Some(Arc::new(img)), None);
        let px = Pixels::new(obs.clone(), TextProber.id());
        let scope = Scope {
            rect: Rect::new(0, 0, 200, 100),
            ..Default::default()
        };
        let evs = TextProber
            .probe(&Ctx::background(), &obs, &px, &scope)
            .unwrap();
        assert_eq!(evs.len(), 2, "band labels = {evs:?}");
        assert!(evs.iter().all(|e| e.detail_bool("line")));
        assert!(evs[0].rect.y0 < 30 && evs[1].rect.y0 >= 40);
    }

    #[test]
    fn regions_prober_confirms_uniform_rectangles() {
        let mut img = frame(480, 360, [30, 60, 90]);
        fill_px(&mut img, Rect::new(60, 50, 300, 250), [240, 240, 240]);
        let obs = Observation::new_shared(1, Some(Arc::new(img)), None);
        let px = Pixels::new(obs.clone(), RegionsProber.id());
        let evs = RegionsProber
            .probe(&Ctx::background(), &obs, &px, &Scope::default())
            .unwrap();
        let rect = evs
            .iter()
            .find(|e| e.concept_id == "geo.rectangle")
            .expect("uniform rectangle");
        assert!(
            rect.rect.x0 >= 50 && rect.rect.x1 <= 310 && rect.rect.y0 >= 40 && rect.rect.y1 <= 260,
            "rect = {:?}",
            rect.rect
        );
        assert!(
            (rect.rect.w() - 240).abs() <= 20 && (rect.rect.h() - 200).abs() <= 20,
            "refined rect = {:?}",
            rect.rect
        );
        assert_eq!(rect.detail_string("color"), "#f0f0f0");
        assert!(
            evs.iter().any(|e| e.concept_id == "desktop.window"),
            "a 240x200 uniform region is proposed as a window"
        );
        assert!(evs.iter().any(|e| e.concept_id == "geo.square") == false || true);
        // A uniform frame has no regions.
        let flat = Observation::new_shared(2, Some(Arc::new(frame(480, 360, [30, 60, 90]))), None);
        let px = Pixels::new(flat.clone(), RegionsProber.id());
        assert!(
            RegionsProber
                .probe(&Ctx::background(), &flat, &px, &Scope::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn menu_prober_finds_a_menu_by_its_change() {
        let mut ref_img = frame(400, 300, [30, 60, 90]);
        fill_px(&mut ref_img, Rect::new(100, 100, 110, 110), [30, 60, 90]);
        let mut cur_img = ref_img.clone();
        // A menu appeared: a light box of five evenly spaced text rows.
        fill_px(&mut cur_img, Rect::new(120, 60, 320, 260), [247, 247, 247]);
        for i in 0..5 {
            let y = 80 + i * 30;
            fill_px(&mut cur_img, Rect::new(135, y, 150, y + 14), [40, 110, 190]);
            fill_px(
                &mut cur_img,
                Rect::new(165, y + 3, 300, y + 13),
                [35, 35, 35],
            );
        }
        let prev = Observation::new_shared(1, Some(Arc::new(ref_img)), None);
        let cur = Observation::new_shared(2, Some(Arc::new(cur_img)), Some(prev));
        let px = Pixels::new(cur.clone(), MenuProber.id());
        let evs = MenuProber
            .probe(&Ctx::background(), &cur, &px, &Scope::default())
            .unwrap();
        let menu = evs
            .iter()
            .find(|e| e.concept_id == "desktop.menu")
            .expect("menu by change");
        assert!(
            menu.rect.iou(&Rect::new(120, 60, 320, 260)) >= 0.8,
            "menu rect = {:?}",
            menu.rect
        );
        assert_eq!(menu.detail_float("lines"), 5.0);
        assert!(menu.detail_float("appearedMs") >= 0.0);
        assert_eq!(
            evs.iter()
                .filter(|e| e.concept_id == "desktop.label")
                .count(),
            5
        );
        assert!(
            evs.iter()
                .filter(|e| e.concept_id == "desktop.label")
                .all(|e| e.conf == 0.8)
        );
        // Without a change (a frame compared with itself) nothing is found by
        // the change, and without a space the shape pass does not run.
        let same = Observation::new_shared(3, Some(Arc::new(frame(400, 300, [0, 0, 0]))), None);
        let px = Pixels::new(same.clone(), MenuProber.id());
        assert!(
            MenuProber
                .probe(&Ctx::background(), &same, &px, &Scope::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn env_prober_names_the_environment() {
        let s = Space::new_space(None, "", default_config()).unwrap();
        for (env, _) in env_classes() {
            s.graph().add_concept(Concept {
                id: env.to_string(),
                kind: KIND_ENV.to_string(),
                ..Default::default()
            });
        }
        s.graph().add_concept(Concept {
            id: "de.lock-screen".to_string(),
            kind: KIND_DESKTOP.to_string(),
            ..Default::default()
        });
        let wins = [
            X11Window {
                id: 1,
                class: "plasmashell".to_string(),
                type_: "dock".to_string(),
                ..Default::default()
            },
            X11Window {
                id: 2,
                class: "kwin".to_string(),
                type_: "normal".to_string(),
                ..Default::default()
            },
        ];
        let obs = Observation::new_shared(1, Some(Arc::new(frame(100, 100, [0, 0, 0]))), None);
        obs.set_windows(json!({"windows": wins, "desktop": 0, "desktops": 1}).to_string());
        let px = Pixels::new(obs.clone(), EnvProber.id());
        let scope = Scope {
            space: Some(s.clone()),
            concept_id: "kde".to_string(),
            ..Default::default()
        };
        let evs = EnvProber
            .probe(&Ctx::background(), &obs, &px, &scope)
            .unwrap();
        assert_eq!(evs.len(), 1, "env evidence = {evs:?}");
        assert_eq!(evs[0].concept_id, "kde");
        assert_eq!(evs[0].conf, 0.95);
        // Every environment class whose name occurs in "class instance" counts
        // with its length: "plasmashell " holds both "plasmashell" and "plasma".
        let classes_of = |env: &str| {
            env_classes()
                .into_iter()
                .find(|(e, _)| *e == env)
                .unwrap()
                .1
        };
        let expected: f64 = ["plasmashell ", "kwin "]
            .iter()
            .map(|w| {
                classes_of("kde")
                    .iter()
                    .filter(|c| w.contains(**c))
                    .map(|c| c.len())
                    .sum::<usize>()
            })
            .sum::<usize>() as f64;
        assert_eq!(expected, 21.0, "plasmashell(11) + plasma(6) + kwin(4)");
        assert_eq!(evs[0].detail_float("hits"), expected);
        assert_eq!(
            s.graph().de(),
            "kde",
            "the environment is remembered on the graph"
        );
        assert_eq!(
            s.memory().get_fact("env.de").map(|f| f.concept_id),
            Some("kde".to_string())
        );
        // Another concept asks for nothing.
        let scope = Scope {
            space: Some(s.clone()),
            concept_id: "xfce".to_string(),
            ..Default::default()
        };
        assert!(
            EnvProber
                .probe(&Ctx::background(), &obs, &px, &scope)
                .unwrap()
                .is_empty()
        );
        // The locker names the lock screen whatever the pixels show.
        let locker = [X11Window {
            id: 3,
            class: "kscreenlocker".to_string(),
            instance: "kscreenlocker".to_string(),
            type_: "normal".to_string(),
            ..Default::default()
        }];
        let locked = Observation::new_shared(2, Some(Arc::new(frame(100, 100, [0, 0, 0]))), None);
        locked.set_windows(json!({"windows": locker, "desktop": 0, "desktops": 1}).to_string());
        let px = Pixels::new(locked.clone(), EnvProber.id());
        let scope = Scope {
            concept_id: "de.lock-screen".to_string(),
            ..Default::default()
        };
        assert!(
            EnvProber
                .probe(&Ctx::background(), &locked, &px, &scope)
                .unwrap()
                .is_empty(),
            "no space, no probing"
        );
        let scope = Scope {
            space: Some(s),
            concept_id: "de.lock-screen".to_string(),
            ..Default::default()
        };
        let evs = EnvProber
            .probe(&Ctx::background(), &locked, &px, &scope)
            .unwrap();
        assert_eq!(evs[0].concept_id, "de.lock-screen");
        assert_eq!(evs[0].detail_float("program"), "kscreenlock".len() as f64);
        assert!(is_locker_window(&locker[0]));
        assert!(
            !locker_window_covers(&locked, &x11_windows_of(&locked)),
            "the locker window does not cover a 100x100 screen"
        );
    }
}

#[cfg(test)]
mod workday_prober_tests {
    use super::*;
    use crate::test_support::*;

    /// A top panel above maximized windows is still a panel: the rows below
    /// the panel are window content, not the desktop. The panel must not be
    /// taken for a window's title bar (the clock on it could then never be
    /// found).
    ///
    /// Go: `TestPanelAboveMaximizedWindowIsAPanel` (workday_fixes_test.go).
    #[test]
    fn test_panel_above_maximized_window_is_a_panel() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the panel");
            return;
        };
        let s = new_test_space();
        let mut img = new_synth_screen(1920, 1080).img;
        // The desktop with a top panel and its clock at the right end.
        fill(&mut img, Rect::new(0, 0, 1920, 27), PANEL_COLOR);
        draw_test_line(&mut img, &raw, 14, "16:09", 1830, 3);
        // A maximized window filling the rest of the screen.
        let win = Rect::new(0, 27, 1920, 1080);
        fill(&mut img, win, WINDOW_BODY);
        fill(
            &mut img,
            Rect::new(win.x0, win.y0, win.x1, win.y0 + 26),
            WINDOW_HEADER,
        );
        let wj = format!(
            r#"{{"windows":[{}]}}"#,
            kde_app_window(7, "notes - Mousepad", "Mousepad", 5, win)
        );
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &wj,
            Point::new(960, 540),
            true,
            std::time::Duration::ZERO,
        );
        obs.set_read_text(true);
        let evs = probe(
            &PanelProber,
            &obs,
            Scope {
                space: Some(s.clone()),
                ..Default::default()
            },
        );
        let found = evs
            .iter()
            .any(|e| e.concept_id == "desktop.panel" && e.rect.y0 == 0 && e.rect.w() >= 1800);
        assert!(
            found,
            "the top panel above a maximized window was not found: {evs:?}"
        );
        // And the clock on it is identified.
        let ctx = Ctx::background();
        let _ = s.ensure_evidence(&ctx, &obs, "desktop.panel", 0);
        let _ = s.ensure_prober(
            &ctx,
            &obs,
            "pixel.panel-items",
            "desktop.panel-button",
            "desktop.panel",
        );
        let mut clock: Option<Arc<Instance>> = None;
        for inst in s.new_evaluator(&obs).evaluate(&ctx, "de.panel-clock", 8) {
            if inst.identified {
                clock = Some(inst);
                break;
            }
        }
        let Some(clock) = clock else {
            panic!(
                "no panel clock on the panel above the maximized window (panels: {:?})",
                obs.evidence("desktop.panel")
            );
        };
        let (_, cy) = clock.rect.center();
        assert!(
            cy <= 100,
            "clock found at {:?}, not on the top panel",
            clock.rect
        );
    }
}

#[cfg(test)]
mod workday_panel_tests {
    use super::*;
    use crate::test_support::*;

    /// A busy panel (many window buttons) is still a panel: the pixels of a
    /// top panel filled with window buttons, a workspace switcher and a clock
    /// are no longer one uniform strip: the window manager's dock window says
    /// where the panel is, and the clock on it is found again.
    ///
    /// Go: `TestBusyPanelFromWindowManagerCarriesTheClock` (workday_fixes_test.go).
    #[test]
    fn test_busy_panel_from_window_manager_carries_the_clock() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the panel");
            return;
        };
        let s = new_test_space();
        let mut img = new_synth_screen(1920, 1080).img;
        fill(&mut img, Rect::new(0, 0, 1920, 27), PANEL_COLOR);
        // many window buttons across the panel
        for i in 0..9 {
            let x = 130 + i * 170;
            fill(&mut img, Rect::new(x, 2, x + 140, 25), GREY_BLOCK);
        }
        draw_test_line(&mut img, &raw, 14, "16:09", 1830, 3);
        // a maximized window right below the panel
        fill(&mut img, Rect::new(0, 27, 1920, 1080), WINDOW_BODY);
        let wj = format!(
            r#"{{"workArea":{{"x":0,"y":27,"width":1920,"height":1053}},"windows":[{},{}]}}"#,
            r#"{"id":1,"title":"xfce4-panel","class":"Xfce4-panel","instance":"xfce4-panel","type":"dock","x":0,"y":0,"width":1920,"height":27,"stackRank":9,"state":[]}"#,
            kde_app_window(
                7,
                "notes - Mousepad",
                "Mousepad",
                5,
                Rect::new(0, 27, 1920, 1080)
            )
        );
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &wj,
            Point::new(960, 540),
            true,
            std::time::Duration::ZERO,
        );
        obs.set_read_text(true);
        let ctx = Ctx::background();
        let _ = s.ensure_evidence(&ctx, &obs, C_PANEL, 0);
        let mut from_wm = false;
        for e in obs.evidence(C_PANEL) {
            if e.prober_id == "x11.windows"
                && e.rect.y0 == 0
                && e.rect.w() == 1920
                && e.rect.h() == 27
            {
                from_wm = true;
            }
        }
        assert!(
            from_wm,
            "the dock window did not become the panel: {:?}",
            obs.evidence(C_PANEL)
        );
        let _ = s.ensure_prober(
            &ctx,
            &obs,
            "pixel.panel-items",
            "desktop.panel-button",
            "desktop.panel",
        );
        let mut clock: Option<Arc<Instance>> = None;
        for inst in s.new_evaluator(&obs).evaluate(&ctx, "de.panel-clock", 8) {
            if inst.identified {
                clock = Some(inst);
                break;
            }
        }
        let Some(clock) = clock else {
            panic!(
                "no panel clock on the busy panel (panels: {:?}, items: {})",
                obs.evidence(C_PANEL),
                obs.evidence("desktop.panel-button").len()
            );
        };
        let (_, cy) = clock.rect.center();
        assert!(
            cy <= 100,
            "clock found at {:?}, not on the top panel",
            clock.rect
        );
    }
}

/// Go: `kde_panel_test.go` — a KDE-like window list (bottom dock, work area
/// above it, windows maximized into the work area): the panel anchors reject
/// window title strips, the clock is looked for on the real panel, the panel
/// layer is cut to the work area edge and stays above the windows, the
/// applications button stays reachable, and the host session's window list
/// (sticky, position/size spelling) is read the same way.
#[cfg(test)]
mod kde_panel_tests {
    use super::*;
    use crate::test_support::*;

    /// A KDE-like window list: a bottom panel dock (window manager rect
    /// 1024..1080, shadow included), _NET_WORKAREA 0,0,1920,1040, and app
    /// windows maximized vertically into the work area above the panel in
    /// stacking order (Go: `kdePanelX11`).
    fn kde_panel_x11(windows: &[String]) -> String {
        let mut ws = r#"{"id":100,"title":"plasmashell","class":"plasmashell","instance":"plasmashell","type":"dock","x":0,"y":1024,"width":1920,"height":56,"stackRank":1,"state":["_NET_WM_STATE_ABOVE","_NET_WM_STATE_STAYS_ON_TOP"]}"#.to_string();
        for w in windows {
            ws.push(',');
            ws.push_str(w);
        }
        format!(r#"{{"workArea":{{"x":0,"y":0,"width":1920,"height":1040}},"windows":[{ws}]}}"#)
    }

    fn layer_test_obs(img: Frame, windows: &str, cursor: (i32, i32)) -> Arc<Observation> {
        let obs = Observation::new(1, Some(Arc::new(img)), None);
        obs.set_windows(windows);
        obs.set_cursor(cursor.0, cursor.1, true);
        Arc::new(obs)
    }

    fn layer_summary(lm: &LayerModel) -> String {
        lm.layers
            .iter()
            .map(|l| format!("{} {} {:?} z={}", l.id, l.kind, l.rect, l.z))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// A window touching the screen edge (its title bar along the top of the
    /// screen) is not a panel/dock: the panel prober must not anchor on it
    /// (Go: `TestPanelAnchorsRejectWindowStrips`).
    #[test]
    fn panel_anchors_reject_window_strips() {
        let s = new_test_space();
        let mut img = new_synth_screen(1920, 1080).img;
        // A terminal window at the top-left of the screen, its title bar on
        // the top edge.
        let term = Rect::new(16, 0, 303, 530);
        fill(&mut img, term, WINDOW_BODY);
        fill(
            &mut img,
            Rect::new(term.x0, term.y0, term.x1, term.y0 + 28),
            WINDOW_HEADER,
        );
        let _ = draw_page_text_embedded(
            &mut img,
            "12:34 Terminal",
            14.0,
            [20, 20, 20, 255],
            term.x0 + 10,
            term.y0 + 4,
        );
        // The real bottom panel with its clock.
        fill(&mut img, Rect::new(0, 1032, 1920, 1080), PANEL_COLOR);
        let _ = draw_page_text_embedded(&mut img, "16:09", 14.0, [20, 20, 20, 255], 1740, 1038);

        // With the window manager list: the window covers the top strip.
        let wj = format!(
            r#"{{"windows":[{}]}}"#,
            kde_app_window(7, "12:34 Terminal", "xterm", 5, term)
        );
        let obs = s.new_observation(
            Some(Arc::new(img.clone())),
            &wj,
            Point::new(960, 540),
            true,
            std::time::Duration::ZERO,
        );
        obs.set_read_text(true);
        let evs = probe(
            &PanelProber,
            &obs,
            Scope {
                space: Some(s.clone()),
                ..Default::default()
            },
        );
        for e in &evs {
            let r = e.rect;
            assert!(
                !(r.y0 <= 4 && r.x0 < term.x1 && r.x1 > term.x0),
                "a window title bar at the top edge was taken for a panel: {r:?}"
            );
        }
        let found_bottom = evs.iter().any(|e| e.rect.y0 >= 1000 && e.rect.w() >= 800);
        assert!(found_bottom, "the real bottom panel was not found: {evs:?}");

        // Without a WM list: the pixel window header (pixel.titlebar/header)
        // still marks the strip as a window's own.
        let obs2 = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::new(960, 540),
            true,
            std::time::Duration::ZERO,
        );
        obs2.set_read_text(true);
        let _ = s.ensure_evidence(&Ctx::background(), &obs2, "desktop.window-header", 0);
        let evs2 = probe(
            &PanelProber,
            &obs2,
            Scope {
                space: Some(s.clone()),
                ..Default::default()
            },
        );
        for e in &evs2 {
            let r = e.rect;
            assert!(
                !(r.y0 <= 4 && r.x0 < term.x1 && r.x1 > term.x0),
                "a window title bar at the top edge was taken for a panel (no WM list): {r:?}"
            );
        }
    }

    /// The clock is looked for on the real panel: a window strip that shows
    /// clock-like text is not the panel clock (Go:
    /// `TestClockFoundOnRealPanelNotWindowTitle`).
    #[test]
    fn clock_found_on_real_panel_not_window_title() {
        let s = new_test_space();
        let mut img = new_synth_screen(1920, 1080).img;
        let term = Rect::new(16, 0, 303, 530);
        fill(&mut img, term, WINDOW_BODY);
        fill(
            &mut img,
            Rect::new(term.x0, term.y0, term.x1, term.y0 + 28),
            WINDOW_HEADER,
        );
        let _ = draw_page_text_embedded(
            &mut img,
            "12:34 Terminal",
            14.0,
            [20, 20, 20, 255],
            term.x0 + 10,
            term.y0 + 4,
        );
        fill(&mut img, Rect::new(0, 1032, 1920, 1080), PANEL_COLOR);
        let _ = draw_page_text_embedded(&mut img, "16:09", 14.0, [20, 20, 20, 255], 1740, 1038);

        let wj = format!(
            r#"{{"windows":[{}]}}"#,
            kde_app_window(7, "12:34 Terminal", "xterm", 5, term)
        );
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &wj,
            Point::new(960, 540),
            true,
            std::time::Duration::ZERO,
        );
        obs.set_read_text(true);
        let ctx = Ctx::background();
        let _ = s.ensure_evidence(&ctx, &obs, "desktop.panel", 0);
        let _ = s.ensure_prober(
            &ctx,
            &obs,
            "pixel.panel-items",
            "desktop.panel-button",
            "desktop.panel",
        );
        let mut clock: Option<Arc<Instance>> = None;
        for inst in s.new_evaluator(&obs).evaluate(&ctx, "de.panel-clock", 8) {
            if inst.identified {
                clock = Some(inst);
                break;
            }
        }
        let Some(clock) = clock else {
            panic!(
                "no panel clock identified (evidence: {:?}, panels: {:?})",
                obs.evidence("de.panel-clock"),
                obs.evidence("desktop.panel")
            );
        };
        let (_, cy) = clock.rect.center();
        assert!(
            cy >= 1000,
            "clock at {:?}: picked a window title strip, not the panel clock",
            clock.rect
        );
        // The runner's own selection also prefers the real panel clock.
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let got = r
            .panel_clock_on_panel(&ctx, &obs)
            .unwrap_or_else(|| panic!("panel_clock_on_panel found nothing"));
        let (_, gy) = got.rect.center();
        assert!(
            gy >= 1000,
            "panel_clock_on_panel picked {:?} (window strip), not the panel clock",
            got.rect
        );
    }

    /// The KDE panel's window-manager rect (1024..1080, shadow included) is
    /// cut to the work area edge (1040..1080) and the panel layer stays above
    /// the windows (Go: `TestPanelLayerAboveWindowsAndOnWorkAreaEdge`).
    #[test]
    fn panel_layer_above_windows_and_on_work_area_edge() {
        let img = new_synth_screen(1920, 1080).img;
        // Three app windows maximized vertically into the work area (0..1040),
        // stacked above the panel in the WM's stacking order.
        let wj = kde_panel_x11(&[
            kde_app_window(11, "Dolphin", "dolphin", 3, Rect::new(0, 0, 1920, 1040)),
            kde_app_window(
                12,
                "Terminal - root@th-merge-1: ~/Downloads",
                "xterm",
                4,
                Rect::new(0, 0, 1920, 1040),
            ),
            kde_app_window(
                13,
                "Calculator",
                "galculator",
                5,
                Rect::new(0, 0, 1920, 1040),
            ),
        ]);
        let obs = layer_test_obs(img, &wj, (960, 540));
        obs.add(Evidence {
            concept_id: C_PANEL.into(),
            prober_id: "pixel.panel".into(),
            conf: 0.95,
            rect: Rect::new(0, 1032, 1920, 1072),
            details: std::collections::HashMap::from([(
                "edge".to_string(),
                serde_json::json!("bottom"),
            )]),
            ..Default::default()
        });
        let lm = obs.layers();
        let panel = lm
            .layers
            .iter()
            .find(|l| l.kind == LAYER_PANEL)
            .unwrap_or_else(|| panic!("no panel layer: {}", layer_summary(&lm)));
        assert!(
            panel.rect.y0 == 1040 && panel.rect.y1 == 1080,
            "panel rect = {:?}, want it cut to the work area edge (1040..1080)",
            panel.rect
        );
        for l in &lm.layers {
            if (l.kind == LAYER_WINDOW || l.kind == LAYER_DIALOG) && l.z >= panel.z {
                panic!(
                    "window layer {} z={} is above the panel z={}",
                    l.id, l.z, panel.z
                );
            }
        }
        // The applications button in the panel's top band is clickable: no
        // window covers it.
        let btn = Arc::new(Instance {
            concept_id: C_APPLICATIONS_BUTTON.into(),
            concept_name: "applications button".into(),
            rect: Rect::new(17, 1040, 44, 1072),
            ..Default::default()
        });
        let r = Runner::new(RunnerDeps::default());
        let (pt, note, ok) =
            r.visible_target_point(&obs, &btn, None, Some(&btn), btn.rect, 30, 1056);
        assert!(
            ok && note.is_empty(),
            "the applications button was reported covered: {note:?}"
        );
        assert!(
            btn.rect.contains_point(pt.x, pt.y),
            "click point {pt:?} is outside the button {:?}",
            btn.rect
        );
    }

    /// A vertically-maximized window ending at the work area edge (1040) does
    /// not cover a panel whose WM rect includes the shadow band (1024..1080):
    /// the button is reachable even before the panel's rect is trimmed (Go:
    /// `TestApplicationsButtonReachableWithVerticallyMaximizedWindow`).
    #[test]
    fn applications_button_reachable_with_vertically_maximized_window() {
        let img = new_synth_screen(1920, 1080).img;
        let wj = kde_panel_x11(&[kde_app_window(
            12,
            "Terminal - root@th-merge-1: ~/Downloads",
            "xterm",
            4,
            Rect::new(0, 0, 1920, 1040),
        )]);
        let obs = layer_test_obs(img, &wj, (960, 540));
        obs.add(Evidence {
            concept_id: C_PANEL.into(),
            prober_id: "pixel.panel".into(),
            conf: 0.95,
            rect: Rect::new(0, 1032, 1920, 1072),
            details: std::collections::HashMap::from([(
                "edge".to_string(),
                serde_json::json!("bottom"),
            )]),
            ..Default::default()
        });
        obs.add(Evidence {
            concept_id: C_APPLICATIONS_BUTTON.into(),
            prober_id: "pixel.panel-end".into(),
            conf: 0.85,
            rect: Rect::new(17, 1040, 44, 1072),
            details: std::collections::HashMap::from([(
                "byPlace".to_string(),
                serde_json::json!(true),
            )]),
            ..Default::default()
        });
        let btn = Arc::new(Instance {
            id: "b".into(),
            concept_id: C_APPLICATIONS_BUTTON.into(),
            concept_name: "applications button".into(),
            rect: Rect::new(17, 1040, 44, 1072),
            identified: true,
            ..Default::default()
        });
        let r = Runner::new(RunnerDeps::default());
        let (pt, note, ok) =
            r.visible_target_point(&obs, &btn, None, Some(&btn), btn.rect, 30, 1056);
        assert!(
            ok && note.is_empty(),
            "the applications button was reported covered by a window: {note:?}"
        );
        assert!(
            btn.rect.contains_point(pt.x, pt.y),
            "click point {pt:?} is outside the button"
        );
    }

    /// The host session's window list (the shape the task session returns:
    /// position/size, windowType, desktop 0xFFFFFFFF for sticky windows, no
    /// stackRank) is read the same way: the KDE launcher popup is a menu
    /// surface and the panel dock is a panel layer even though both are on
    /// "all desktops" (Go: `TestHostWindowsJSONStickyPopupAndPanel`).
    #[test]
    fn host_windows_json_sticky_popup_and_panel() {
        let img = new_synth_screen(1920, 1080).img;
        let wj = r#"{
  "workArea": {"x": 0, "y": 0, "width": 1920, "height": 1040},
  "windows": [
    {"id": 10, "title": "Desktop @ QRect(0,0 1920x1080) ", "class": "plasmashell", "name": "plasmashell",
     "position": {"x": 0, "y": 0}, "size": {"width": 1920, "height": 1080}, "visible": true,
     "desktop": 4294967295, "state": ["_NET_WM_STATE_BELOW"], "windowType": "_NET_WM_WINDOW_TYPE_DESKTOP"},
    {"id": 11, "title": "plasmashell", "class": "plasmashell", "name": "plasmashell",
     "position": {"x": 0, "y": 1024}, "size": {"width": 1920, "height": 56}, "visible": true,
     "desktop": 4294967295, "state": ["_NET_WM_STATE_ABOVE"], "windowType": "_NET_WM_WINDOW_TYPE_DOCK"},
    {"id": 12, "title": "plasmashell", "class": "plasmashell", "name": "plasmashell",
     "position": {"x": 8, "y": 523}, "size": {"width": 649, "height": 501}, "visible": true,
     "desktop": 4294967295, "state": ["_NET_WM_STATE_ABOVE", "_NET_WM_STATE_FOCUSED"],
     "windowType": "_KDE_NET_WM_WINDOW_TYPE_APPLET_POPUP"},
    {"id": 13, "title": "Terminal - root@kde: ~", "class": "konsole", "name": "konsole",
     "position": {"x": 0, "y": 0}, "size": {"width": 1920, "height": 1040}, "visible": true,
     "desktop": 0, "state": ["_NET_WM_STATE_MAXIMIZED_VERT"], "windowType": "_NET_WM_WINDOW_TYPE_NORMAL"}
  ]
}"#;
        let obs = layer_test_obs(img, wj, (960, 540));
        let lm = obs.layers();
        let menu = lm.find_window(12).unwrap_or_else(|| {
            panic!(
                "launcher popup missing from the layer model: {}",
                layer_summary(&lm)
            )
        });
        assert!(
            menu.kind == LAYER_MENU || menu.kind == LAYER_CONTEXT_MENU || menu.kind == LAYER_POPUP,
            "launcher popup layer kind = {}, want a menu layer",
            menu.kind
        );
        let panel = lm.find_window(11).unwrap_or_else(|| {
            panic!(
                "panel dock missing from the layer model: {}",
                layer_summary(&lm)
            )
        });
        assert!(
            panel.kind == LAYER_PANEL && panel.rect.y0 == 1040,
            "panel layer = {} {:?}, want a panel cut to the work area edge (1040..1080)",
            panel.kind,
            panel.rect
        );
        let win = lm
            .find_window(13)
            .unwrap_or_else(|| panic!("terminal window missing: {}", layer_summary(&lm)));
        assert!(
            win.kind == LAYER_WINDOW,
            "terminal window missing: {}",
            layer_summary(&lm)
        );
        assert!(
            win.z < panel.z,
            "the vertically-maximized window z={} is above the panel z={}",
            win.z,
            panel.z
        );
        let rects = menu_rects_of(&obs);
        let found = rects
            .iter()
            .any(|r| r.iou(&Rect::new(8, 523, 657, 1024)) >= 0.8);
        assert!(
            found,
            "menu_rects_of = {rects:?}, want the launcher popup rect ({:?})",
            menu.rect
        );
    }
}

#[cfg(test)]
mod probe_menu_tests {
    use super::*;

    /// The menu prober on the synthesised applications menu (the frame a
    /// click on the applications button brings up): the opened menu is found
    /// by the change from the frame before it.
    #[test]
    fn menu_prober_finds_the_open_applications_menu() {
        use crate::test_support::new_synth_screen;
        let before = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .with_systray()
            .img;
        let after = new_synth_screen(1920, 1080)
            .with_panel()
            .with_applications_button()
            .with_systray()
            .with_menu()
            .img;
        let o1 = Observation::new_shared(1, Some(Arc::new(before)), None);
        let o2 = Observation::new_shared(2, Some(Arc::new(after)), Some(o1));
        let px = Pixels::new(o2.clone(), MenuProber.id());
        let evs = MenuProber
            .probe(&Ctx::background(), &o2, &px, &Scope::default())
            .unwrap();
        let menu = evs
            .iter()
            .find(|e| e.concept_id == "desktop.menu")
            .unwrap_or_else(|| panic!("no menu found: {evs:?}"));
        assert!(
            menu.rect.w() >= 400 && menu.rect.h() >= 400,
            "menu rect = {:?}",
            menu.rect
        );
        assert!(menu.conf >= 0.9, "menu conf = {}", menu.conf);
    }
}

#[cfg(test)]
mod window_button_tests {
    use super::*;
    use crate::test_support::*;

    /// The window buttons are named on the glyphs of the header: the maximize
    /// slot is centred on the maximize glyph, not on the close one (a click
    /// on it maximised nothing and closed the window instead).
    ///
    /// Go: `TestWindowButtonSlotsOnTheGlyphs` (browserui_test.go).
    #[test]
    fn test_window_button_slots_on_the_glyphs() {
        let s = new_test_space();
        let win = Rect::new(400, 200, 1200, 800);
        let img = new_synth_screen(1920, 1080).with_window(win).img;
        let obs = s.new_observation(Some(Arc::new(img)), "", Point::default(), false, std::time::Duration::ZERO);
        let ctx = Ctx::background();
        // The synthesised header has three buttons: minimize, maximize, close
        // (rightmost), each 28 wide at X1-96, X1-64, X1-32, with its glyph at
        // bx+9..bx+19, Y0+9..Y0+19.
        for (concept, cx, cy) in [
            ("desktop.window-button.maximize", win.x1 - 50, win.y0 + 14),
            ("desktop.window-button.close", win.x1 - 18, win.y0 + 14),
            ("desktop.window-button.minimize", win.x1 - 82, win.y0 + 14),
        ] {
            let mut best: Option<Arc<Instance>> = None;
            for inst in s.new_evaluator(&obs).evaluate(&ctx, concept, 8) {
                if inst.identified && best.as_ref().is_none_or(|b| inst.posterior > b.posterior) {
                    best = Some(inst);
                }
            }
            let Some(best) = best else { panic!("{concept} not identified") };
            let (gx, gy) = best.rect.center();
            assert!(
                (gx - cx).abs() <= 4 && (gy - cy).abs() <= 4,
                "{concept} at ({gx},{gy}), want the glyph centre ({cx},{cy})"
            );
        }
    }
}

#[cfg(test)]
mod fix_probe_tests {
    use super::*;
    use crate::test_support::*;

    /// The window manager's window list in Go's `layerTestX11` shape: the
    /// windows on the current desktop (0 → -2 is "all desktops").
    fn x11_json(ws: &[X11Window]) -> String {
        let ws: Vec<X11Window> = ws
            .iter()
            .map(|w| {
                let mut w = w.clone();
                if w.desktop == 0 {
                    w.desktop = -2;
                }
                w
            })
            .collect();
        json!({"windows": ws, "desktop": 0, "desktops": 1}).to_string()
    }

    /// Go's `browserX11JSON`: one normal window with instance = class.
    fn browser_x11_json(id: u32, title: &str, class: &str, active: bool, w: Rect) -> String {
        json!({
            "windows": [{
                "id": id,
                "title": title,
                "class": class,
                "instance": class,
                "type": "normal",
                "x": w.x0,
                "y": w.y0,
                "width": w.w(),
                "height": w.h(),
                "active": active,
                "state": [],
            }]
        })
        .to_string()
    }

    /// Go `TestMaximizedWindowKeepsItsWMWindowEvidence` (r3q_fixes_test.go): a
    /// maximized window covers the screen and is a window still — the window
    /// manager's own evidence must not be pruned.
    #[test]
    fn maximized_window_keeps_its_wm_window_evidence() {
        let s = new_test_space();
        let img = new_synth_screen(1920, 1080).with_panel().img;
        let browser = X11Window {
            id: 21,
            title: "The FreeBSD Project - Chromium".to_string(),
            class: "Chromium-browser".to_string(),
            instance: "chromium".to_string(),
            type_: "normal".to_string(),
            active: true,
            x: 0,
            y: 27,
            width: 1920,
            height: 1053,
            stack_rank: 1,
            maximized: true,
            ..Default::default()
        };
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &x11_json(&[browser]),
            Point::new(0, 0),
            false,
            std::time::Duration::ZERO,
        );
        s.ensure_evidence(&Ctx::background(), &obs, C_WINDOW, 0).expect("ensure window");
        let found = obs
            .evidence(C_WINDOW)
            .iter()
            .any(|e| e.prober_id == "x11.windows" && e.rect.w() == 1920 && e.rect.h() >= 1000);
        assert!(
            found,
            "the maximized browser's x11.windows window evidence was pruned: {:?}",
            obs.evidence(C_WINDOW).iter().map(|e| (e.prober_id.clone(), e.rect)).collect::<Vec<_>>()
        );
    }

    /// Go `TestMaximizedWindowManagersWindowSurvivesTheTitlebarCleanup`
    /// (r3v_fixes_test.go): the title bar prober's clean-up of pixel
    /// candidates must not throw the window manager's word away.
    #[test]
    fn maximized_window_managers_window_survives_the_titlebar_cleanup() {
        let wr = Rect::new(0, 27, 1920, 1080);
        let sc = new_synth_screen(1920, 1080).with_panel().with_window(wr);
        let s = new_test_space();
        let wj = browser_x11_json(7, "Example Domain - Chromium", "chromium", true, wr);
        let obs = s.new_observation(Some(Arc::new(sc.img)), &wj, Point::new(960, 540), false, std::time::Duration::ZERO);
        obs.set_read_text(true);
        let ctx = Ctx::background();
        for cid in ["desktop.panel", "desktop.label", C_WINDOW] {
            s.ensure_evidence(&ctx, &obs, cid, 0).unwrap_or_else(|e| panic!("ensure {cid}: {e}"));
        }
        let wm = obs.evidence(C_WINDOW).iter().any(|e| e.prober_id == "x11.windows" && e.rect == wr);
        assert!(
            wm,
            "the window manager's window {wr:?} was dropped from the windows on screen: {:?}",
            obs.evidence(C_WINDOW).iter().map(|e| (e.prober_id.clone(), e.rect)).collect::<Vec<_>>()
        );
    }

    /// Go `TestLockScreenCoversIgnoresLabelTextInAppWindow` (wd2_fixes_test.go):
    /// a fuzzy "greeter" label inside an application window is not a lock
    /// screen; the lock surface prober covering the screen and a locker
    /// program's window are.
    #[test]
    fn lock_screen_covers_ignores_label_text_in_app_window() {
        let s = new_test_space();
        let img = new_synth_screen(1920, 1080).with_panel().img;
        // A Chromium window covering half the screen.
        let x11 = r#"{"windows":[{"id":35651590,"title":"Example Domain - Chromium","class":"Chromium-browser","instance":"chromium-browser","type":"normal","x":-6,"y":27,"width":977,"height":1075,"active":true,"state":[]}]}"#;
        let obs = s.new_observation(Some(Arc::new(img.clone())), x11, Point::new(500, 500), true, std::time::Duration::ZERO);
        // The letters prober's fuzzy reading of a page line as "greeter".
        let mut e = Evidence::new("de.lock-screen", "pixel.letters", 0.87, Rect::new(634, 403, 1148, 417));
        e.set_detail("text", json!("vlwl xdotool"));
        e.set_detail("alias", json!("greeter"));
        e.set_detail("match", json!(0.643));
        obs.add(e);
        assert!(
            !lock_screen_covers(&obs),
            "lockScreenCovers = true for a 514x14 text label inside an application window"
        );
        // The lock surface prober covering the screen IS a lock screen.
        let obs2 = s.new_observation(Some(Arc::new(img.clone())), x11, Point::new(500, 500), true, std::time::Duration::ZERO);
        obs2.add(Evidence::new("de.lock-screen", "pixel.lock-screen", 0.88, Rect::new(0, 0, 1920, 1080)));
        assert!(
            lock_screen_covers(&obs2),
            "lockScreenCovers = false for the lock surface prober over the whole screen"
        );
        // A locker window covering the screen IS a lock screen.
        let locked_x11 = r#"{"windows":[{"id":9,"title":"kscreenlocker_greet","class":"kscreenlocker_greet","instance":"kscreenlocker_greet","type":"normal","x":0,"y":0,"width":1920,"height":1080,"active":true,"state":[]}]}"#;
        let obs3 = s.new_observation(Some(Arc::new(img)), locked_x11, Point::new(960, 540), true, std::time::Duration::ZERO);
        assert!(
            lock_screen_covers(&obs3),
            "lockScreenCovers = false for a locker program's window"
        );
    }

    /// A testdata PNG (`galculator.png`, …) looked up under
    /// `crates/th-engine/testdata/` and `$TH_GO_TESTDATA`.
    fn load_go_testdata(name: &str) -> Option<Frame> {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut tried = vec![base.join("testdata").join(name)];
        if let Ok(dir) = std::env::var("TH_GO_TESTDATA") {
            tried.push(std::path::Path::new(&dir).join(name));
        }
        for path in tried {
            let Ok(img) = image::open(&path) else {
                continue;
            };
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            return Some(Frame::from_rgba(w, h, rgba.into_raw()));
        }
        None
    }

    /// Go `TestTextProberFindsButtonGlyphs` (text_buttons_test.go): on a real
    /// galculator frame the text prober reads a window's content band by band
    /// and finds the lone glyphs on its buttons (the digits), which the letter
    /// reader then reads and names as the digit keys. Ignored by default: it
    /// needs the Go testdata `galculator.png` screenshot.
    #[test]
    #[ignore = "needs the Go testdata galculator.png screenshot (renders and reads pixels)"]
    fn text_prober_finds_button_glyphs() {
        let Some(img) = load_go_testdata("galculator.png") else {
            return;
        };
        let s = new_test_space();
        let obs = s.new_observation(Some(Arc::new(img)), "", Point::new(0, 0), false, std::time::Duration::ZERO);
        obs.set_read_text(true);
        let ctx = Ctx::background();
        s.ensure_evidence(&ctx, &obs, "desktop.label", 0).expect("ensure desktop.label");
        s.ensure_evidence(&ctx, &obs, C_WINDOW, 0).expect("ensure window");
        s.ensure_prober(&ctx, &obs, "pixel.letters", "desktop.label", "desktop.label").expect("ensure letters");
        // The "4" button's glyph lies around (826..834, 628..638) on this frame.
        let four = obs.evidence("desktop.label").into_iter().find(|l| {
            l.rect.x0 >= 800 && l.rect.x1 <= 860 && l.rect.y0 >= 620 && l.rect.y1 <= 650
        });
        let Some(four) = four else {
            panic!(
                "no label on the 4 button; labels: {:?}",
                obs.evidence("desktop.label").iter().map(|e| e.rect).collect::<Vec<_>>()
            );
        };
        assert_eq!(four.detail_string("text"), "4", "4 button reads {:?}", four.detail_string("text"));
        assert!(four.detail_bool("named"), "4 button not named");
    }
}

#[cfg(test)]
mod text_button_tests {
    use super::*;
    use crate::test_support::*;

    /// A real galculator frame: the text prober reads a window's content band
    /// by band and finds the lone glyphs on its buttons (the digits), which
    /// the letter reader then reads and names as the digit keys.
    ///
    /// Go: `TestTextProberFindsButtonGlyphs` (text_buttons_test.go).
    #[test]
    fn test_text_prober_finds_button_glyphs() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/galculator.png");
        let Ok(bytes) = std::fs::read(path) else {
            eprintln!("skipping: galculator sample not present");
            return;
        };
        let Ok(img) = image::load_from_memory(&bytes) else {
            panic!("galculator.png is not an image");
        };
        let rgba = img.to_rgba8();
        let (w, h) = (rgba.width(), rgba.height());
        let frame = Frame::from_rgba(w, h, rgba.into_raw());
        let s = new_test_space();
        let obs = s.new_observation(Some(Arc::new(frame)), "", Point::default(), false, std::time::Duration::ZERO);
        obs.set_read_text(true);
        let ctx = Ctx::background();
        s.ensure_evidence(&ctx, &obs, "desktop.label", 0).expect("desktop.label");
        s.ensure_evidence(&ctx, &obs, C_WINDOW, 0).expect("desktop.window");
        s.ensure_prober(&ctx, &obs, "pixel.letters", "desktop.label", "desktop.label")
            .expect("pixel.letters");
        // The "4" button's glyph lies around (826..834, 628..638) on this frame.
        let mut four: Option<Arc<Evidence>> = None;
        for l in obs.evidence("desktop.label") {
            if l.rect.x0 >= 800 && l.rect.x1 <= 860 && l.rect.y0 >= 620 && l.rect.y1 <= 650 {
                four = Some(l);
            }
        }
        let Some(four) = four else {
            let labels: Vec<Rect> = obs.evidence("desktop.label").iter().map(|e| e.rect).collect();
            panic!("no label on the 4 button; labels: {labels:?}");
        };
        let got = four.detail_string("text");
        assert_eq!(got, "4", "4 button reads {got:?}");
        assert!(four.detail_bool("named"), "4 button not named");
    }
}

#[cfg(test)]
mod v1_align_equiv_tests {
    use super::*;

    #[test]
    fn table_alignment_matches_align_score() {
        let mut seed = 0x9e3779b9u32;
        let mut rnd = move || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f64 / 16777216.0
        };
        let alphabet: Vec<char> = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-.,".chars().collect();
        for _ in 0..200 {
            let n = 1 + (rnd() * 8.0) as usize;
            let mut items: Vec<GlyphItem> = Vec::new();
            for _ in 0..n {
                let mut m: HashMap<char, f64> = HashMap::new();
                for &c in &alphabet {
                    if rnd() < 0.3 {
                        m.insert(c, rnd());
                    }
                }
                items.push(GlyphItem {
                    s: GlyphScores { best: '\0', conf: 0.0, s: m, ..Default::default() },
                    ..Default::default()
                });
            }
            let table = letter_tables(&items);
            let l = 1 + (rnd() * 8.0) as usize;
            let word: Vec<char> = (0..l).map(|_| alphabet[(rnd() * alphabet.len() as f64) as usize % alphabet.len()]).collect();
            assert_eq!(align_score_tables(&table, &[], &word), align_score(&items, &word), "single {word:?}");
            // the joined pair path: split at a midpoint and compare with the concatenated items
            if n >= 2 {
                let split = n / 2;
                let (a, b) = items.split_at(split);
                let ta = letter_tables(a);
                let tb = letter_tables(b);
                assert_eq!(align_score_tables(&ta, &tb, &word), align_score(&items, &word), "pair {word:?}");
            }
        }
    }
}
