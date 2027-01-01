//! Port of `backend/internal/execution-engine/concept-space/v1/look_resolve.go`.
//!
//! A request that describes what a thing looks like — "click the little blue
//! rectangle", "press the orange button", "open the green round button" — is
//! about the thing described: the colour family, shape and size become the
//! params of a custom look prober built on the fly for that request, and the
//! scope follows the context: the web page content when a browser page is
//! shown, the window when the request names a window, else the whole screen.

use crate::*;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::Value;

/// Maps a described-look request to the thing it describes. None when the
/// request does not describe a look or is not about the described thing (a
/// colour that is only a property value, "change the background to blue", or
/// a request that names a concrete program).
pub fn look_resolution(g: Option<&Graph>, text: &str, tokens: &[String], rc: &ResolveContext) -> Option<Resolution> {
    let g = g?;
    if tokens.is_empty() {
        return None;
    }
    let hints = parse_visual_hints(text)?;
    if hints.colors.is_empty() {
        return None;
    }
    let low = text.trim().to_lowercase();
    let act_click = contains_any_token(tokens, &["click", "press", "tap", "hit", "push", "choose", "select", "pick", "right-click", "double-click"]);
    let act_open = contains_any_token(tokens, &["open", "launch", "start"]);
    let mut q = show_question(&low, "");
    // "show me the yellow circle": a request to show a described thing is a
    // show question even without "where you see".
    if q.is_none() && !act_click && !act_open && re_show_prefix().is_match(&low) {
        q = Some(Question { kind: "show".into(), query: look_query(&hints), text: low.clone(), ..Default::default() });
    }
    if !act_click && !act_open && q.is_none() {
        return None;
    }
    // The description has to be the object of the request: a concrete thing
    // the request names beside it ("the orange calculator") is resolved as
    // that thing, not as a colour.
    if look_names_concrete_thing(g, &low, tokens, &hints) {
        return None;
    }
    let (scope_kind, win_name) = look_scope_of(g, &low, tokens, &hints, rc);
    let concept_id = look_concept_for(g, &scope_kind, &hints);
    if concept_id.is_empty() {
        return None;
    }
    let c = g.get(&concept_id)?;
    let mut params: HashMap<String, Value> = HashMap::new();
    params.insert("look".into(), Value::Bool(true));
    params.insert("scope".into(), Value::from(scope_kind.clone()));
    if let Some(col) = hints.colors.first() {
        params.insert("color".into(), Value::from(col.family.clone()));
    }
    if !hints.kind.is_empty() {
        params.insert("kind".into(), Value::from(hints.kind.clone()));
    }
    if let Some(sh) = hints.shapes.first() {
        params.insert("shape".into(), Value::from(sh.shape.clone()));
    }
    if let Some(sz) = hints.sizes.first() {
        params.insert("size".into(), Value::from(sz.size.clone()));
    }
    if !win_name.is_empty() {
        params.insert("window".into(), Value::from(win_name.clone()));
    }
    let reason = format!("a described look ({}): {}", describe_look(Some(&hints)), look_scope_reason(&scope_kind, &win_name));
    if let Some(mut q) = q {
        q.about = c.id.clone();
        q.query = look_query(&hints);
        return Some(Resolution {
            concept_id: c.id.clone(),
            concept_name: c.name.clone(),
            action_id: "act.ask".into(),
            action_name: "ask".into(),
            confidence: 0.85,
            tokens: tokens.to_vec(),
            act_on: c.id.clone(),
            params,
            question: Some(Box::new(q)),
            reason,
            ..Default::default()
        });
    }
    let (action_id, action_name) = if act_open && !act_click { ("act.open", "open") } else { ("act.click", "click") };
    // The words that pick which thing of that look ("amd64" in "press the
    // orange button amd64").
    let look_words = look_word_set(Some(&hints));
    let actions = action_words();
    let mut selectors: Vec<String> = Vec::new();
    for tok in tokens {
        if actions.contains(tok) || look_words.contains(tok) || is_page_filler(tok) || *tok == win_name {
            continue;
        }
        if tok == "on" || tok == "in" || tok == "at" || tok == "of" || tok == "to" || tok == "with" {
            continue;
        }
        selectors.push(tok.clone());
    }
    let sel = selectors.join(" ");
    if !sel.is_empty() {
        params.insert("select".into(), Value::from(sel.clone()));
        params.insert("query".into(), Value::from(sel));
    }
    Some(Resolution {
        concept_id: c.id.clone(),
        concept_name: c.name.clone(),
        action_id: action_id.into(),
        action_name: action_name.into(),
        confidence: 0.85,
        tokens: tokens.to_vec(),
        act_on: c.id.clone(),
        params,
        reason,
        ..Default::default()
    })
}

/// The thing a show question asks about, in words ("small blue rectangle").
pub fn look_query(hints: &VisualHints) -> String {
    let mut parts: Vec<String> = Vec::new();
    for sz in &hints.sizes {
        parts.push(sz.size.clone());
    }
    for c in &hints.colors {
        if !c.word.is_empty() {
            parts.push(c.word.clone());
        } else {
            parts.push(c.family.clone());
        }
    }
    for s in &hints.shapes {
        parts.push(s.shape.clone());
    }
    if !hints.kind.is_empty() {
        parts.push(hints.kind.clone());
    }
    parts.join(" ")
}

/// The words of a request that describe the look (colour, shape, size, kind,
/// the container and the screen words): what is left over picks which thing
/// of that look ("amd64").
pub fn look_word_set(h: Option<&VisualHints>) -> HashSet<String> {
    let mut set: HashSet<String> = [
        "rectangle", "rect", "square", "circle", "round", "box", "oval", "button", "btn", "icon", "thing", "element",
        "window", "screen", "page", "little", "small", "tiny", "mini", "big", "large", "huge", "giant", "where", "see",
        "you", "visible", "shown", "x", "cross", "left", "right", "top", "bottom", "center", "middle", "corner", "side", "half",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let h = match h {
        Some(h) => h,
        None => return set,
    };
    for c in &h.colors {
        if !c.family.is_empty() {
            set.insert(c.family.clone());
        }
        if !c.word.is_empty() {
            for w in c.word.to_lowercase().split_whitespace() {
                set.insert(w.to_string());
            }
        }
    }
    for sh in &h.shapes {
        set.insert(sh.shape.clone());
        if !sh.word.is_empty() {
            set.insert(sh.word.to_lowercase());
        }
    }
    for sz in &h.sizes {
        set.insert(sz.size.clone());
        if !sz.word.is_empty() {
            set.insert(sz.word.to_lowercase());
        }
    }
    if !h.kind.is_empty() {
        set.insert(h.kind.clone());
    }
    set
}

/// Reports whether the request names a concrete taskable thing of the graph
/// beside its description ("the orange calculator", "the blue terminal"): such
/// a request is about that thing, not about a look.
pub fn look_names_concrete_thing(g: &Graph, low: &str, tokens: &[String], hints: &VisualHints) -> bool {
    let look_words = look_word_set(Some(hints));
    let actions = action_words();
    for tok in tokens {
        if look_words.contains(tok) || is_page_filler(tok) {
            continue;
        }
        if tok == "on" || tok == "in" || tok == "at" || tok == "of" || tok == "to" {
            continue;
        }
        // A word that names a program is the context the look is in ("in the
        // browser window", "in the terminal"), not the thing described;
        // without a window or a place word it is the thing itself.
        if program_word(g, tok) {
            if program_context(low, tok, tokens, Some(hints)) {
                continue;
            }
            return true;
        }
        if actions.contains(tok) {
            continue;
        }
        // A word that names a taskable concept (not a generic element kind)
        // is what the request is about.
        for c in g.concepts() {
            if !c.taskable || c.kind == KIND_ACTION || !hints_apply_to_concept(&c.id) {
                continue;
            }
            for alias in &c.aliases {
                let t = tokenize(alias);
                if t.len() == 1 && t[0] == *tok {
                    return true;
                }
            }
        }
    }
    false
}

/// Reports whether the program word names where the look is looked for rather
/// than the thing described: a window is named ("the terminal window", "in
/// the window") or the word follows a place phrase ("in the terminal").
pub fn program_context(low: &str, tok: &str, tokens: &[String], hints: Option<&VisualHints>) -> bool {
    if let Some(h) = hints {
        if h.container == "window" {
            return true;
        }
    }
    for w in tokens {
        if w == "window" || w == "windows" {
            return true;
        }
    }
    for pre in ["in the ", "in my ", "in a ", "in ", "on the ", "on my ", "on ", "inside the ", "inside ", "within the ", "within ", "of the "] {
        if low.contains(&format!("{}{}", pre, tok)) {
            return true;
        }
    }
    false
}

/// The context a described look is looked for in: the window when the request
/// names one ("in the window", "in the terminal window"), the web page content
/// when a browser page is shown, else the whole screen. Returns `(kind, window)`.
pub fn look_scope_of(g: &Graph, low: &str, tokens: &[String], hints: &VisualHints, rc: &ResolveContext) -> (String, String) {
    let mut window = String::new();
    let mut named_window = hints.container == "window" || contains_any_token(tokens, &["window"]);
    for tok in tokens {
        if tok == "window" {
            continue;
        }
        // A program word names the window even where it is also an action
        // word's spelling ("terminal"), when the request places the look in it.
        if program_word(g, tok) && program_context(low, tok, tokens, Some(hints)) {
            if window.is_empty() {
                window = tok.clone();
            }
            named_window = true;
        }
    }
    if named_window {
        return ("window".into(), window);
    }
    let page = !rc.site.is_empty()
        || rc.on_screen.as_ref().map(|f| f("web.page") || f("browser.viewport")).unwrap_or(false);
    if page {
        return ("page".into(), String::new());
    }
    ("screen".into(), String::new())
}

/// Says in words where the look was looked for.
pub fn look_scope_reason(kind: &str, window: &str) -> String {
    match kind {
        "window" => {
            if !window.is_empty() {
                format!("in the {} window", window)
            } else {
                "in the window on screen".to_string()
            }
        }
        "page" => "on the page the browser shows".to_string(),
        _ => "on the screen".to_string(),
    }
}

/// The concept a described thing stands for in its context: the page's own
/// element on a web page, a clickable button (or an icon) of a window or the
/// desktop.
pub fn look_concept_for(g: &Graph, scope_kind: &str, hints: &VisualHints) -> String {
    let _ = g;
    let icon_like = hints.kind == "icon";
    // A round or X thing is no rectangle: a button concept requires a
    // rectangular shape (a hard requirement), so a described circle or X is
    // an element of the screen / the page that acts when clicked.
    let not_rect = hints.shapes.first().map(|s| s.shape == "circle" || s.shape == "x").unwrap_or(false);
    match scope_kind {
        "page" => {
            if icon_like || not_rect {
                "web.page.element".to_string()
            } else {
                "web.page.button".to_string()
            }
        }
        "window" | "screen" => {
            if icon_like {
                C_ICON.to_string()
            } else if not_rect {
                "desktop.actionable".to_string()
            } else {
                "desktop.button".to_string()
            }
        }
        _ => String::new(),
    }
}

/// Reports whether a word names a program (a word of a program concept's name
/// or aliases): "terminal", "browser", "firefox".
pub fn program_word(g: &Graph, tok: &str) -> bool {
    if tok.is_empty() || tok.chars().count() < 3 {
        return false;
    }
    for c in g.concepts() {
        if c.id != "desktop.web-browser" && c.kind != KIND_SOFTWARE && !is_program_concept(g, &c.id) {
            continue;
        }
        for alias in &c.aliases {
            let w = tokenize(alias);
            if w.len() == 1 && w[0] == tok {
                return true;
            }
        }
    }
    false
}

/// The look words of a described look (kind + shape + colour words), for
/// callers that need them.
pub fn look_words_of(h: &VisualHints) -> HashSet<String> {
    look_word_set(Some(h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hints_of(text: &str) -> VisualHints {
        parse_visual_hints(text).unwrap_or_default()
    }

    #[test]
    fn look_query_joins_size_colour_shape_kind() {
        let h = hints_of("click the small blue rectangle");
        let q = look_query(&h);
        assert!(q.contains("blue"), "look query = {:?}", q);
        assert!(q.contains("rectangle"), "look query = {:?}", q);
        assert!(q.contains("small"), "look query = {:?}", q);
    }

    #[test]
    fn look_word_set_has_the_look_words() {
        let h = hints_of("press the orange button");
        let set = look_word_set(Some(&h));
        assert!(set.contains("button"));
        assert!(set.contains("orange"));
        assert!(set.contains("rectangle"));
    }

    #[test]
    fn look_concept_depends_on_scope_and_shape() {
        let rect = hints_of("click the blue rectangle");
        assert_eq!(look_concept_for(&seed_graph(), "screen", &rect), "desktop.button");
        assert_eq!(look_concept_for(&seed_graph(), "page", &rect), "web.page.button");
        let circle = hints_of("click the yellow circle");
        assert_eq!(look_concept_for(&seed_graph(), "screen", &circle), "desktop.actionable");
        assert_eq!(look_concept_for(&seed_graph(), "page", &circle), "web.page.element");
        let icon = hints_of("click the small yellow icon");
        assert_eq!(look_concept_for(&seed_graph(), "screen", &icon), C_ICON);
    }

    #[test]
    fn scope_reason_wording() {
        assert_eq!(look_scope_reason("window", "terminal"), "in the terminal window");
        assert_eq!(look_scope_reason("window", ""), "in the window on screen");
        assert_eq!(look_scope_reason("page", ""), "on the page the browser shows");
        assert_eq!(look_scope_reason("screen", ""), "on the screen");
    }

    #[test]
    fn look_resolution_requires_a_colour_and_an_action() {
        let g = seed_graph();
        let toks: Vec<String> = tokenize("click the little blue rectangle");
        let res = look_resolution(Some(&g), "click the little blue rectangle", &toks, &ResolveContext::default());
        assert!(res.is_some(), "a described-look click must resolve");
        let r = res.unwrap();
        assert_eq!(r.action_id, "act.click");
        assert_eq!(r.params.get("look").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(r.params.get("color").and_then(|v| v.as_str()), Some("blue"));
        assert_eq!(r.params.get("scope").and_then(|v| v.as_str()), Some("screen"));
        // No colour: not a described look.
        let toks: Vec<String> = tokenize("click the button");
        assert!(look_resolution(Some(&g), "click the button", &toks, &ResolveContext::default()).is_none());
    }
}
