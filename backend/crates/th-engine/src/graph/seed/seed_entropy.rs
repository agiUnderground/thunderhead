//! Port of `backend/internal/execution-engine/concept-space/v1/seed_entropy.go`.
//!
//! ---- What visual concepts approximate: entropy and size --------------------------
//!
//! Every visual concept carries the entropy an instance of it approximates
//! and the size it approximates; the entropy is a key into the concept space.
//! Leaf concepts are not leaves: what a thing is made of, in each context it
//! is known in, branches below it (a color is a wavelength in physics and a
//! typed value in a digital system), down to the raw values and, for what is
//! recognized on screen, to the prober that recognizes it and the validator
//! that confirms it.

use crate::*;
use serde_json::{Value, json};
use std::collections::HashMap;

/// A concept option giving the entropy an instance approximates.
fn entropy_of(typical: f64, tolerance: f64) -> ConceptOpt {
    Box::new(move |c| {
        c.entropy = Some(EntropyProfile {
            typical,
            tolerance,
            granularity: 2,
        });
    })
}

/// A concept option giving the size an instance approximates.
fn geometry_of(wmin: i32, wmax: i32, hmin: i32, hmax: i32, aspect: f64) -> ConceptOpt {
    Box::new(move |c| {
        c.geometry = Some(GeometryProfile {
            w_min: wmin,
            w_max: wmax,
            h_min: hmin,
            h_max: hmax,
            aspect,
        });
    })
}

/// seedEntropyAndStructure gives the visual concepts their approximate entropy
/// and geometry, branches the leaf concepts below what they are, and hangs the
/// recognition of a glyph from its concept: prober, bounding-box entropy,
/// validator with its granularity and raw arguments.
pub fn seed_entropy_and_structure(g: &Graph) {
    let add = |id: &str, name: &str, desc: &str, kind: &str, opts: &[ConceptOpt]| {
        add_concept(g, id, name, desc, kind, opts);
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };

    // ---- Contexts and what a color is made of in each -----------------------
    // ---- Contexts and what a color is made of in each -----------------------
    add("ctx.real-world", "real world context", "the physical world, outside computers", KIND_ABSTRACT, &[assumed(0.9), hidden()]);
    add("ctx.digital", "digital systems context", "computers and their displays: everything is numbers here", KIND_ABSTRACT, &[assumed(0.9), hidden()]);
    add("physical.wave-length", "wave length", "the length of the light wave a color is", KIND_ABSTRACT, &[assumed(0.5), aliases(["wave length", "wavelength"])]);
    add("measure.value", "value", "how much a measure is", KIND_ABSTRACT, &[assumed(0.5), hidden()]);
    add("measure.raw-interval", "raw interval", "a measure known only between two bounds", KIND_ABSTRACT, &[assumed(0.5), hidden()]);
    add("type.integer", "integer type", "a whole number stored in a computer", KIND_ABSTRACT, &[assumed(0.5), aliases(["integer type", "integer"])]);
    add("measure.typed-range", "typed value range", "a value stored as a type between its smallest and largest possible numbers", KIND_ABSTRACT, &[assumed(0.5), hidden()]);
    add("measure.raw-values", "raw values", "the numbers themselves, as stored", KIND_ABSTRACT, &[assumed(0.5), hidden()]);
    e("color", "ctx.real-world", REL_HAS_PART, 0.9, Some(json!({"note": "in physics a color is a wave length", "structural": true})));
    e("color", "ctx.digital", REL_HAS_PART, 0.9, Some(json!({"note": "on a screen a color is a number per channel", "structural": true})));
    e("physical.wave-length", "measure.value", REL_HAS_PART, 0.95, Some(json!({"note": "a wave length has a value"})));
    e("measure.value", "measure.raw-interval", REL_HAS_PART, 0.9, Some(json!({"note": "known as an interval", "args": ["integer", "integer"]})));
    e("measure.typed-range", "type.integer", REL_HAS_PART, 0.95, Some(json!({"note": "both bounds are integers", "args": ["integer type", "integer type"]})));
    e("type.integer", "measure.raw-values", REL_HAS_PART, 0.9, Some(json!({"note": "what an integer is: its values", "args": [0, 255]})));
    e("measure.typed-range", "measure.raw-values", REL_HAS_PART, 0.9, Some(json!({"note": "the range's raw values", "args": [0, 255]})));


    // Every color branches into both chains with its own numbers.
    let colors = [
        ("color.red", "red", 620, 750),
        ("color.orange", "orange", 590, 620),
        ("color.yellow", "yellow", 570, 590),
        ("color.green", "green", 495, 570),
        ("color.blue", "blue", 450, 495),
        ("color.purple", "purple", 380, 450),
    ];
    for &(id, nm, lo, hi) in &colors {
        let cid = format!("color.wave-length.{nm}");
        add(
            &cid,
            &format!("{nm} wave length"),
            &format!("the wave length of {nm} light"),
            KIND_ABSTRACT,
            &[
                assumed(0.5),
                aliases([format!("{nm} wave length")]),
                hidden(),
            ],
        );
        e(
            id,
            &cid,
            REL_HAS_PART,
            0.9,
            Some(json!({"note": "in the real world", "context": "real-world"})),
        );
        e(&cid, "physical.wave-length", REL_IS_A, 0.95, None);
        e(
            &cid,
            "measure.value",
            REL_HAS_PART,
            0.95,
            Some(json!({"note": "its value, in nanometers", "args": [lo, hi]})),
        );
        // The digital side: what the display stores for this color.
        if let Some(rgb) = g.get(id).and_then(|c| c.attributes.get("rgb").cloned()) {
            let rgb = to_str(&rgb);
            e(
                id,
                "measure.typed-range",
                REL_HAS_PART,
                0.9,
                Some(json!({"note": format!("on a screen: {rgb} — three integers"), "context": "digital", "args": rgb_args(&rgb)})),
            );
        }
    }
    // The other colors: white, black and the greys have no wave length of
    // their own (they are mixtures or the absence of light) — only values.
    for id in [
        "color.black",
        "color.white",
        "color.grey",
        "color.light-grey",
        "color.dark-grey",
        "color.brown",
    ] {
        if let Some(c) = g.get(id) {
            if let Some(rgb) = c.attributes.get("rgb").cloned() {
                let rgb = to_str(&rgb);
                e(
                    id,
                    "measure.typed-range",
                    REL_HAS_PART,
                    0.9,
                    Some(json!({"note": format!("on a screen: {rgb} — three integers; no single wave length (a mixture, or no light)"), "context": "digital", "args": rgb_args(&rgb)})),
                );
            }
        }
    }

    // ---- Primitive geometry forms -------------------------------------------
    // ---- Primitive geometry forms -------------------------------------------
    add("geo.primitive-form", "primitive geometry form", "one of the basic forms every shape on screen is made of", KIND_GEO, &[assumed(0.5), aliases(["primitive geometry form", "primitive form"])]);
    for id in ["geo.rectangle", "geo.square", "geo.ring"] {
        if has(g, id) {
            e(id, "geo.primitive-form", REL_IS_A, 0.95, None);
        }
    }
    // A number pad is made of buttons — the generic button, of which the digit
    // and operation buttons are the kinds by place; a button is a primitive
    // geometry form (a rectangle) carrying something (a label, an icon).
    // A number pad is made of buttons — the generic button, of which the digit
    // and operation buttons are the kinds by place; a button is a primitive
    // geometry form (a rectangle) carrying something (a label, an icon).
    if has(g, "desktop.number-pad") {
        e("desktop.number-pad", "desktop.press-button", REL_HAS_PART, 0.9, Some(json!({"note": "made of buttons: the digit and operation buttons are its buttons by kind and place"})));
    }
    e("desktop.press-button", "geo.primitive-form", REL_HAS_PART, 0.9, Some(json!({"note": "a button is a primitive geometry form — a rectangle — with something on it"})));
    e("desktop.press-button", "desktop.label", REL_SHOWS, 0.8, Some(json!({"optional": true, "note": "usually a label: a word or a glyph"})));


    // ---- Glyphs: what recognizes a symbol and what confirms it -------------
    // ---- Glyphs: what recognizes a symbol and what confirms it -------------
    add("symbol.glyph", "glyph", "the written form of one letter, digit or symbol: what text is made of", KIND_SYMBOL, &[assumed(0.5), aliases(["glyph", "letter form"])]);
    e("desktop.label", "symbol.glyph", REL_HAS_PART, 0.9, Some(json!({"note": "a label is made of glyphs", "structural": true})));
    add("prober.letters", "letter form prober", "reads letter forms geometrically from pixels (no templates, no OCR) and names the concepts the text mentions", KIND_PROBER, &[assumed(0.5), aliases(["letter form prober"]), hidden()]);
    add("validator.entropy", "entropy validator", "confirms a glyph by the entropy inside its bounding box, compared with the concept's raw ink grid at a granularity that can be changed", KIND_VALIDATOR, &[assumed(0.5), aliases(["entropy validator"]), hidden(), attr("modifiable", true), attr("granularity", [4, 3])]);
    add("measure.bbox-entropy", "bounding box entropy", "the entropy (bits) measured inside a thing's bounding box", KIND_MEASURE, &[assumed(0.5), aliases(["bounding box entropy"]), hidden()]);
    e("validator.entropy", "measure.bbox-entropy", REL_MEASURES, 0.95, Some(json!({"note": "what it measures"})));
    e("validator.entropy", "measure.raw-values", REL_HAS_PART, 0.9, Some(json!({"note": "its argument list: the ink share of each cell of the grid", "structural": true})));


    let by_rune: HashMap<char, ReferenceGlyph> = match glyph_reference() {
        Ok(ref_table) => ref_table
            .glyphs
            .iter()
            .map(|rg| (rg.rune, rg.clone()))
            .collect(),
        Err(_) => HashMap::new(),
    };
    // symbolFor adds (once) the glyph concept of a rune, hung below what
    // shows it: the specialized prober that reads it, the bounding box
    // entropy, and the entropy validator with its raw arguments.
    let symbol_for = |r: char| -> String {
        let id = format!("symbol.{}", symbol_id(r));
        if has(g, &id) {
            return id;
        }
        let (mut name, mut desc) = (format!("glyph {r}"), format!("the written form of {r}"));
        if r >= '0' && r <= '9' {
            name = format!("digit {r}");
            desc = format!("the written digit {r}");
        } else if "+-*/=.(),%×÷−".contains(r) {
            name = format!("sign {r}");
            desc = format!("the written sign {r}");
        }
        let mut opts: Vec<ConceptOpt> = Vec::new();
        if let Some(rg) = by_rune.get(&r) {
            opts.push(entropy_of(rg.spatial, 0.25));
            opts.push(geometry_of(
                (rg.w - 2).max(2),
                rg.w + 6,
                (rg.h - 3).max(4),
                scale_ref(rg.h, 48) + 6,
                aspect_of(rg.w, rg.h),
            ));
            opts.push(attr("inkGrid", json!(rg.grid)));
            opts.push(attr("gridGranularity", json!([4, 3])));
            opts.push(attr("dualEntropy", json!(rg.entropy)));
            opts.push(attr("spatialEntropy", json!(rg.spatial)));
        } else {
            opts.push(entropy_of(0.9, 0.2));
            opts.push(geometry_of(3, 48, 5, 52, 0.6));
        }
        // What the sign is made of as geometric primitives (strokes across and
        // down, diagonals, dots): the sign reader reads it off the concept.
        if let Some(sh) = glyph_shape(r) {
            opts.push(attr("glyphShape", glyph_shape_json(sh)));
        }
        opts.push(aliases([r.to_string()]));
        opts.push(assumed(0.5));
        opts.push(hidden());
        opts.push(attr("glyph", r.to_string()));
        add(&id, &name, &desc, KIND_SYMBOL, &opts);
        if (r >= '0' && r <= '9') || "+-*/=.(),%×÷−".contains(r) {
            // A digit or an operator read on screen is a thing to show: the
            // written 7 is labelled as the written 7 (the key it sits in is
            // another thing, the digit button).
            with_concept(g, &id, |c| {
                c.hidden = false;
                c.salient = true;
                c.probers.push("pixel.letters".into());
            });
        }
        if r >= '0' && r <= '9' {
            e(&id, "digit", REL_IS_A, 0.95, None);
        }
        e(&id, "symbol.glyph", REL_IS_A, 0.95, None);
        e(
            &id,
            "measure.bbox-entropy",
            REL_HAS_PART,
            0.9,
            Some(json!({"note": "measured inside its bounding box", "structural": true})),
        );
        e(
            &id,
            "prober.letters",
            REL_PROBED_BY,
            0.95,
            Some(json!({"note": "the specialized prober that reads it"})),
        );
        e(
            &id,
            "validator.entropy",
            REL_VALIDATED_BY,
            0.95,
            Some(json!({"note": "its bounding-box entropy against its raw ink grid", "granularity": [4, 3], "args": ink_grid_of(&by_rune, r)})),
        );
        id
    };
    // The calculator's digit buttons show a digit: button → primitive form →
    // rectangle; button → digit → the glyph → prober → bounding-box entropy
    // → entropy validator (granularity + raw arguments).
    for d in 0..=9u8 {
        let btn = format!("desktop.button-digit-{d}");
        if !has(g, &btn) {
            continue;
        }
        let sym = symbol_for((b'0' + d) as char);
        // digit button → digit → "7": the button carries the glyph (through its label).
        e(
            &btn,
            &sym,
            REL_HAS_PART,
            0.9,
            Some(json!({"note": "the digit it shows — the glyph on its label", "via": "desktop.label", "structural": true})),
        );
        e(
            &btn,
            "geo.rectangle",
            REL_HAS_SHAPE,
            0.95,
            Some(json!({"hard": true, "attr": "shape", "value": "rectangle", "note": "a button is a rectangle: the primitive form of every control"})),
        );
    }
    // The signs a calculator's keys show are glyphs too (read by the same
    // masks as the digits): + − × ÷ = . ( ) , % and the sign-change key.
    for r in "+-*/=.(),%×÷−".chars() {
        symbol_for(r);
    }
    // The kinds of glyphs a label is made of hang under the generic glyph.
    for r in "abcde".chars() {
        symbol_for(r);
    }

    // ---- Approximate entropy and size of the visual concepts ----------------
    // Color entropy (bits) an instance measures, the spread tolerated, and
    // the size it has on a 1920×1080 screen.
    let profiles: [(&str, f64, f64, i32, i32, i32, i32, f64); 23] = [
        ("display", 3.5, 2.0, 1280, 3840, 720, 2160, 1.78),
        ("desktop", 2.5, 2.0, 1280, 3840, 720, 2160, 1.78),
        ("desktop.window", 3.0, 2.0, 160, 3840, 100, 2160, 1.4),
        ("desktop.window-header", 2.0, 1.2, 160, 3840, 20, 60, 20.0),
        ("desktop.window-button", 0.6, 0.5, 12, 60, 12, 40, 1.0),
        ("desktop.panel", 1.8, 1.5, 200, 3840, 20, 80, 24.0),
        ("desktop.panel-button", 1.4, 0.9, 20, 400, 20, 60, 3.0),
        ("desktop.label", 2.3, 0.6, 8, 800, 6, 60, 6.0),
        ("desktop.text-area", 2.6, 0.8, 40, 1900, 12, 1000, 1.5),
        ("desktop.button", 0.8, 0.6, 16, 400, 14, 120, 2.5),
        ("desktop.press-button", 0.7, 0.6, 16, 200, 14, 80, 1.6),
        ("desktop.icon", 2.4, 1.5, 12, 128, 12, 128, 1.0),
        ("desktop.launcher", 2.2, 1.5, 16, 96, 16, 96, 1.0),
        ("desktop.menu", 2.0, 1.2, 80, 800, 40, 900, 0.6),
        ("desktop.dialog", 2.2, 1.4, 200, 1200, 80, 800, 1.3),
        ("desktop.prompt", 2.2, 0.7, 30, 800, 8, 40, 12.0),
        ("desktop.output", 2.6, 0.8, 40, 1900, 12, 1000, 1.5),
        ("desktop.cursor", 0.3, 0.5, 6, 48, 6, 48, 1.0),
        ("background", 0.2, 0.6, 100, 3840, 100, 2160, 1.78),
        ("desktop.number-pad", 1.2, 0.8, 80, 400, 100, 500, 0.9),
        ("desktop.display-area", 1.6, 0.9, 60, 600, 16, 80, 8.0),
        ("geo.rectangle", 1.0, 1.5, 8, 3840, 8, 2160, 1.0),
        ("ui.resize-handle", 0.4, 0.5, 6, 24, 6, 24, 1.0),
    ];
    for &(id, e_typ, tol, w0, w1, h0, h1, aspect) in &profiles {
        if !has(g, id) {
            continue;
        }
        with_concept(g, id, |c| {
            c.entropy = Some(EntropyProfile {
                typical: e_typ,
                tolerance: tol,
                granularity: 2,
            });
            c.geometry = Some(GeometryProfile {
                w_min: w0,
                w_max: w1,
                h_min: h0,
                h_max: h1,
                aspect,
            });
        });
    }
    // What is recognized by its entropy: text and text-like things carry the
    // entropy prober, so a high-entropy area appearing anywhere is a
    // candidate for them before anything reads it.
    with_concept(g, "desktop.label", |c| c.probers.push("pixel.entropy".into()));
    // Colors have no structure of their own: the least entropy there is.
    for c in g.concepts() {
        if c.kind == KIND_COLOR && c.entropy.is_none() {
            with_concept(g, &c.id, |c| {
                c.entropy = Some(EntropyProfile {
                    typical: 0.0,
                    tolerance: 0.3,
                    granularity: 2,
                });
            });
        }
    }
}

/// The glyph shape as the JSON object Go stores in the `glyphShape`
/// attribute (its `Diag` field carries the json tag `diagonals`; the
/// Rust struct's derived key is `diag`, so the object is built here with the
/// Go key names and omitempty flags).
fn glyph_shape_json(sh: &GlyphShape) -> Value {
    let mut m = serde_json::Map::new();
    m.insert("hStrokes".to_string(), json!(sh.h));
    m.insert("vStrokes".to_string(), json!(sh.v));
    m.insert("diagonals".to_string(), json!(sh.diag));
    m.insert("dots".to_string(), json!(sh.dots));
    if sh.any_axes {
        m.insert("anyAxes".to_string(), json!(true));
    }
    m.insert("arms".to_string(), json!(sh.arms));
    if sh.any_diag {
        m.insert("anyDiag".to_string(), json!(true));
    }
    if sh.any_dots {
        m.insert("anyDots".to_string(), json!(true));
    }
    if sh.dot {
        m.insert("dot".to_string(), json!(true));
    }
    m.insert("aspectLo".to_string(), json!(sh.aspect_lo));
    m.insert("aspectHi".to_string(), json!(sh.aspect_hi));
    Value::Object(m)
}

/// The concept-id suffix of a glyph rune (`symbolID`).
pub fn symbol_id(r: char) -> String {
    if r >= '0' && r <= '9' {
        return format!("digit-{r}");
    }
    if (r >= 'a' && r <= 'z') || (r >= 'A' && r <= 'Z') {
        return format!("letter-{r}");
    }
    format!("char-{}", r as i32)
}

/// The ink grid of a glyph rune's reference (`inkGridOf`).
pub fn ink_grid_of(by_rune: &HashMap<char, ReferenceGlyph>, r: char) -> Vec<Value> {
    match by_rune.get(&r) {
        None => Vec::new(),
        Some(rg) => rg.grid.iter().map(|v| json!(v)).collect(),
    }
}

/// Scales a reference height from 24 px to `to` px (`scaleRef`).
pub fn scale_ref(h: i32, to: i32) -> i32 {
    h * to / 24
}

/// The aspect ratio rounded to two decimals (`aspectOf`).
pub fn aspect_of(w: i32, h: i32) -> f64 {
    if h <= 0 {
        return 1.0;
    }
    round(w as f64 / h as f64, 2.0)
}

/// A string value, or "" when it is not one (`toStr`).
pub fn to_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        _ => String::new(),
    }
}

/// Turns "#rrggbb" into the three integers a display stores.
pub fn rgb_args(hex: &str) -> Vec<Value> {
    match parse_hex_color(hex) {
        None => Vec::new(),
        Some(c) => vec![json!(c.r), json!(c.g), json!(c.b)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The glyph shape attribute carries the Go JSON keys (the `Diag` field
    /// of the Go struct is tagged `diagonals`, not `diag`).
    #[test]
    fn glyph_shape_json_uses_go_keys() {
        let sh = glyph_shape('×').expect("× has a shape");
        let v = glyph_shape_json(sh);
        assert_eq!(v["diagonals"], json!(2));
        assert_eq!(v["hStrokes"], json!(0));
        assert_eq!(v["vStrokes"], json!(0));
        assert_eq!(v["dots"], json!(0));
        assert_eq!(v["arms"], json!(0));
        assert_eq!(v["aspectLo"], json!(0.6));
        assert_eq!(v["aspectHi"], json!(1.6));
        assert!(v.get("diag").is_none(), "no Rust-only key");
        assert!(v.get("anyAxes").is_none(), "omitempty false");
        let star = glyph_shape('*').expect("* has a shape");
        let v = glyph_shape_json(star);
        assert_eq!(v["anyAxes"], json!(true));
        assert_eq!(v["anyDots"], json!(true));
        assert_eq!(v["arms"], json!(2));
        let dot = glyph_shape('.').expect(". has a shape");
        let v = glyph_shape_json(dot);
        assert_eq!(v["dot"], json!(true));
        assert!(v.get("anyAxes").is_none());
    }

    /// Dumps the glyph reference table to `$TH_DUMP_REF` for a diff against
    /// the Go reference (no-op without the env var).
    #[test]
    fn dump_glyph_reference() {
        let Ok(path) = std::env::var("TH_DUMP_REF") else { return };
        let t = glyph_reference().expect("reference table");
        std::fs::write(&path, serde_json::to_string_pretty(&*t).unwrap()).unwrap();
        eprintln!("wrote {path}");
    }
}
