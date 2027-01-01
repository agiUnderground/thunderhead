//! Port of `backend/internal/execution-engine/concept-space/v1/seed_image_editor.go`.
//!
//! Image editing knowledge: what an image editor (GIMP) is made of and how
//! its everyday jobs are done — a new image (the canvas one draws on) with
//! Ctrl+N / File > New, the toolbox and its rectangle select tool (R), and
//! dragging a rectangle on the canvas.

use crate::*;
use serde_json::{Value, json};

/// seedImageEditor adds the image editor's concepts and ways to the graph.
pub fn seed_image_editor(g: &Graph) {
    let add = |id: &str, name: &str, desc: &str, kind: &str, opts: &[ConceptOpt]| {
        if has(g, id) {
            return;
        }
        add_concept(g, id, name, desc, kind, opts);
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };

    // The image document an image editor works on: the canvas a new image
    // opens ("create new canvas" is a new image, not a wallpaper setting).
    add("media.image-document", "image document", "an image open in an image editor: the canvas drawing is done on", KIND_SOFTWARE, &[aliases(["image document", "new image", "new canvas", "image canvas", "drawing canvas", "canvas"]), taskable(), probes(["pixel.letters"])]);
    add("gimp.toolbox", "toolbox", "the image editor's box of tools", KIND_DESKTOP, &[aliases(["gimp toolbox", "image editor toolbox", "toolbox", "tools box"]), taskable()]);
    add("gimp.tool.rectangle-select", "rectangle select tool", "the tool that marks a rectangular part of the image", KIND_DESKTOP, &[aliases(["rectangle select tool", "rectangle selection tool", "rectangular selection tool", "rectangle select", "rect select", "rectangle tool"]), taskable()]);


    // "rectangle" is a geometric form one asks to draw: its own word names it
    // as the object of "draw a rectangle".
    if has(g, "geo.rectangle") && !list_contains(&g.concept("geo.rectangle").map(|c| c.aliases.clone()).unwrap_or_default(), "rectangle") {
        with_concept(g, "geo.rectangle", |c| {
            c.aliases.push("rectangle".into());
            c.aliases.push("rect".into());
        });
    }
    // The drawing action: a shape is drawn in an image editor by picking the
    // shape's tool and dragging it out on the canvas.
    add("act.draw", "draw", "make marks or a shape on a canvas", KIND_ACTION, &[aliases(["draw", "paint", "sketch"]), prior(0.5), fpr(0.5)]);
    e("media.image-document", "file.image", REL_IS_A, 0.85, None);
    e("media.image-document", "desktop.window", REL_EXPECT, 0.75, Some(json!({ "after": ["act.create", "act.open"], "minMs": 200, "maxMs": 8000, "note": "a new image opens as a window of its own (GIMP: Untitled)"})));
    e("media.image-document", "act.create", REL_AFFORDS, 0.9, None);
    e("media.image-document", "act.open", REL_AFFORDS, 0.85, None);
    e("media.image-document", "act.draw", REL_AFFORDS, 0.85, None);
    e("desktop.image-viewer", "media.image-document", REL_SHOWS, 0.7, None);

    // GIMP is made for images: its window shows the image document, its
    // toolbox holds the tools, and its own window is titled after the image
    // ("Untitled-1 (imported) - GIMP").
    e("app.gimp", "media.image-document", REL_SHOWS, 0.85, None);
    e("app.gimp", "gimp.toolbox", REL_HAS_PART, 0.9, Some(json!({"note": "GIMP's tools live in its toolbox and in its Tools menu"})));
    e("app.gimp", "act.create", REL_AFFORDS, 0.85, None);
    e("app.gimp", "act.select", REL_AFFORDS, 0.8, None);
    e("app.gimp", "act.draw", REL_AFFORDS, 0.8, None);
    e("gimp.toolbox", "gimp.tool.rectangle-select", REL_HAS_PART, 0.85, None);
    e("gimp.tool.rectangle-select", "act.select", REL_AFFORDS, 0.85, None);
    e("gimp.tool.rectangle-select", "act.click", REL_AFFORDS, 0.8, None);
    e("gimp.tool.rectangle-select", "geo.rectangle", REL_REPRESENTS, 0.7, Some(json!({"note": "the tool marks a rectangle"})));

    // Ways. A new image is Ctrl+N (File > New) in GIMP; the rectangle select
    // tool is R (or its toolbox button); the rectangle is dragged out on the
    // canvas.
    e("act.create", "act.key", REL_MEANS, 0.85, Some(json!({ "scope": "media.image-document", "key": "ctrl+n", "requires": "app.gimp", "note": "GIMP: Ctrl+N (File > New) opens a new image — the new canvas"})));
    e("act.create", "act.click", REL_MEANS, 0.7, Some(json!({ "scope": "media.image-document", "target": "gimp.new-image-menu", "requires": "app.gimp", "note": "GIMP: File > New"})));
    e("act.select", "act.key", REL_MEANS, 0.8, Some(json!({ "scope": "gimp.tool.rectangle-select", "key": "r", "requires": "app.gimp", "note": "GIMP: R picks the rectangle select tool"})));
    e("act.select", "act.click", REL_MEANS, 0.7, Some(json!({ "scope": "gimp.tool.rectangle-select", "target": "gimp.tool.rectangle-select", "requires": "app.gimp"})));
    e("act.draw", "act.key", REL_MEANS, 0.75, Some(json!({ "scope": "geo.rectangle", "key": "r", "requires": "app.gimp", "tool": "rectangle select tool", "note": "GIMP: R is the rectangle select tool; the rectangle is dragged out on the canvas"})));
    e("act.draw", "act.drag", REL_MEANS, 0.8, Some(json!({ "scope": "geo.rectangle", "requires": "app.gimp", "note": "GIMP: drag on the canvas to draw the rectangle"})));

    // A menu entry of GIMP's File menu ("New…"), named for the image it makes.
    add("gimp.new-image-menu", "New", "the image editor's File > New entry", KIND_DESKTOP, &[aliases(["new image menu", "file new", "new entry"]), passive()]);
    e("gimp.new-image-menu", "media.image-document", REL_EXPECT, 0.8, Some(json!({"after": ["act.click"], "minMs": 200, "maxMs": 4000})));
    e("gimp.new-image-menu", "act.click", REL_AFFORDS, 0.9, None);
}
