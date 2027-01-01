//! Port of `backend/internal/execution-engine/concept-space/v1/seed_layers.go`.
//!
//! seedLayers adds the vocabulary of stacked desktop surfaces: layers, complete
//! and partial occlusion, visible fragments of a split object, overlays such as
//! window menus and context menus, and browser-tab content replacement.
//!
//! The concepts are hidden from the terse on-screen summary (they are aspects of
//! other things, not separate things to name), but they are taskable and
//! recognized by the layer prober when requested.

use crate::*;
use serde_json::{Value, json};

/// seedLayers adds the vocabulary of stacked desktop surfaces.
pub fn seed_layers(g: &Graph) {
    let add = |id: &str, name: &str, desc: &str, alias: &[&str], prober: &[&str]| {
        add_concept(
            g,
            id,
            name,
            desc,
            KIND_DESKTOP,
            &[
                aliases(alias),
                probes(prober),
                prior(0.5),
                fpr(0.3),
                taskable(),
                hidden(),
                passive(),
            ],
        );
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };

    add("ui.layer", "layer", "one surface of the screen stack; which layer is in front decides what can be seen and clicked", &["layer", "layers", "stack layer", "layer stack", "z-order layer", "surface layer"], &["pixel.layers"]);
    e("ui.layer", "information", REL_IS_A, 0.8, None);
    e("ui.layer", "ui.stacking", REL_HAS_PART, 0.9, Some(json!({"optional": true, "note": "the stacking order is the ordered list of layers"})));

    add("ui.occluded", "occluded", "something else lies over it, wholly or in part, so it cannot be fully seen", &["occluded", "covered by a layer", "hidden behind a window", "partly covered", "obscured by another layer"], &["pixel.layers"]);
    e("ui.occluded", "covered", REL_IS_A, 0.95, None);
    e("ui.occluded", "occlusion", REL_REQUIRES, 0.9, Some(json!({"optional": true})));

    add("ui.fully-occluded", "fully occluded", "another opaque layer covers the whole thing, so none of it is visible", &["fully occluded", "completely covered", "totally hidden", "fully hidden", "completely obscured"], &["pixel.layers"]);
    e("ui.fully-occluded", "ui.occluded", REL_IS_A, 0.98, None);

    add("ui.visible-fragment", "visible fragment", "one connected visible part of an object whose middle is covered by another layer", &["visible fragment", "visible part", "visible piece", "exposed fragment", "remaining part", "split fragment"], &["pixel.layers"]);
    e("ui.visible-fragment", "visible", REL_REQUIRES, 0.95, Some(json!({"optional": true})));
    e("ui.visible-fragment", "ui.layer", REL_REQUIRES, 0.8, Some(json!({"optional": true})));
    e("ui.occluded", "ui.visible-fragment", REL_HAS_PART, 0.85, Some(json!({"optional": true, "count": -1, "note": "a split occluded object is seen as two or more fragments"})));

    add("ui.overlay", "overlay", "a surface drawn over another one: a menu over a window, a context menu over the desktop", &["overlay", "overlaid panel", "surface over", "floating layer", "popup layer"], &["pixel.layers"]);
    e("ui.overlay", "ui.layer", REL_IS_A, 0.95, None);
    e("ui.overlay", "occlusion", REL_CAUSES, 0.85, Some(json!({"optional": true})));

    add("ui.window-menu", "window menu", "a menu opened from a window's menu bar or title area; it lies over the window's working area", &["window menu", "application menu", "menu bar dropdown", "dropdown menu of a window", "window dropdown"], &["pixel.layers"]);
    e("ui.window-menu", C_MENU, REL_IS_A, 0.95, None);
    e("ui.window-menu", "ui.overlay", REL_IS_A, 0.9, None);
    e("desktop.window", "ui.window-menu", REL_HAS_PART, 0.55, Some(json!({"optional": true})));
    e("ui.window-menu", "desktop.window-content", REL_COVERS, 0.8, Some(json!({"optional": true, "note": "an open window menu covers part of the working area"})));

    add("ui.tab-content", "tab content", "the working area of a window after a tab or page was selected; the chrome stays and almost all of the content changes", &["tab content", "page content", "selected tab content", "replacement content", "content area after switching tabs"], &["pixel.layers"]);
    e("ui.tab-content", "desktop.window-content", REL_IS_A, 0.95, None);
    e("desktop.tab", "ui.tab-content", REL_CAUSES, 0.85, Some(json!({"optional": true, "note": "selecting a tab replaces the content the window shows"})));
    e("ui.tab-content", "desktop.window-content", REL_COVERS, 0.9, Some(json!({"optional": true, "note": "the new tab content covers the previous content in the same working area"})));

    // Menus and popups cover what lies below them.
    e(C_MENU, "desktop.window-content", REL_COVERS, 0.7, Some(json!({"optional": true, "note": "a menu opened over a window covers its working area"})));
    e("desktop.context-menu", C_ICON, REL_COVERS, 0.65, Some(json!({"optional": true, "note": "a context menu can cover desktop icons"})));
    e("desktop.context-menu", "desktop.window-content", REL_COVERS, 0.55, Some(json!({"optional": true})));
    e("desktop.dialog", "ui.occluded", REL_HAS_STATE, 0.5, Some(json!({"optional": true})));
    e(C_WINDOW, "ui.occluded", REL_HAS_STATE, 0.6, Some(json!({"optional": true})));
    e("ui.stacking", "ui.layer", REL_HAS_PART, 0.95, Some(json!({"optional": true, "count": -1})));

    // The layer prober also answers for window content, because a tab switch
    // is recognized by comparing the working area while the chrome stays.
    if has(g, "desktop.window-content") {
        with_concept(g, "desktop.window-content", |c| {
            if !list_contains(&c.probers, "pixel.layers") {
                c.probers.push("pixel.layers".into());
            }
        });
    }
    if has(g, "ui.stacking") {
        with_concept(g, "ui.stacking", |c| {
            if !list_contains(&c.probers, "pixel.layers") {
                c.probers.push("pixel.layers".into());
            }
        });
    }
}
