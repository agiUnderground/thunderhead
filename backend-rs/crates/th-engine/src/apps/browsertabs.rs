//! Port of `backend/internal/execution-engine/concept-space/v1/browsertabs.go`.
//!
//! ---- Requests about the browser's tabs ----------------------------------------
//!
//! "switch to the tab with wikipedia", "close the tab with kernel", "close the
//! last tab", "close other tabs", "reopen the closed tab": the words name one
//! tab of the strip (by its title, by its place) or every tab but one, and the
//! browser's own tab strip is what is acted on — never a link of the page
//! (a request that says "tab" means the strip) and never the browser window.
//! The tab picked is read in the engine from the strip's labels (browsertab.rs).

use crate::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// The words the request's own action, the joiners and the browser's name are
/// made of: not part of the tab's title.
static TAB_STOP_WORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        "the", "a", "an", "this", "that", "these", "those", "my",
        "tab", "tabs", "browser", "chromium", "chrome", "firefox", "web",
        "with", "named", "called", "titled", "showing", "shows", "displaying", "for", "of", "in", "on", "to", "at", "and", "then", "please",
        "open", "opened", "go", "switch", "change", "select", "choose", "click", "press", "tap", "hit", "focus", "activate", "bring", "show", "make",
        "close", "closed", "closing", "kill", "shut", "reopen", "restore", "back",
        "all", "every", "each", "other", "others", "another", "except", "excepting", "but", "apart", "aside", "from", "than", "keep", "keeping", "leaving", "leave", "one", "ones",
        "right", "left", "window", "windows", "page", "site", "website",
        "new", "fresh", "blank", "empty", "me", "us",
        "far", "way", "most", "position", "place", "spot", "side", "edge",
        "towards", "toward", "across", "over", "step", "steps",
    ]
    .into_iter()
    .collect()
});

/// The words that place a tab on the strip (rather than name its title).
static TAB_POS_WORDS: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    [
        ("last", "last"), ("rightmost", "last"), ("end", "last"), ("final", "last"),
        ("first", "first"), ("leftmost", "first"), ("beginning", "first"),
        ("second", "nth:2"), ("third", "nth:3"), ("fourth", "nth:4"), ("fifth", "nth:5"),
        ("sixth", "nth:6"), ("seventh", "nth:7"), ("eighth", "nth:8"), ("ninth", "nth:9"), ("tenth", "nth:10"),
        ("next", "next"), ("following", "next"), ("after", "next"),
        ("previous", "previous"), ("preceding", "previous"), ("before", "previous"), ("prior", "previous"),
        ("active", "active"), ("current", "active"), ("shown", "active"), ("visible", "active"), ("selected", "active"), ("focused", "active"), ("front", "active"),
    ]
    .into_iter()
    .collect()
});

/// Reads which tab a request names: the words that are its title ("wikipedia"
/// in "switch to the tab with wikipedia") and its place on the strip when the
/// request says so ("the last tab", "the second tab", "the next tab", "the
/// active tab"). The request's own words (its action, "tab", the joiners) are
/// not part of the title.
pub fn tab_selector(text: &str) -> (String, String) {
    let words: Vec<String> = text.to_lowercase().split_whitespace().map(|s| s.to_string()).collect();
    let mut sel = String::new();
    let mut pos = String::new();
    let mut sel_words: Vec<String> = Vec::new();
    for w in &words {
        let w = w.trim_matches(|c| ",;:!?\"'()[]".contains(c));
        if w.is_empty() || TAB_STOP_WORDS.contains(w) {
            continue;
        }
        if let Some(p) = TAB_POS_WORDS.get(w) {
            if sel.is_empty() {
                // "the last tab": a place; "the wikipedia tab" has no such
                // word. A number word right before "tab(s)" is a place only
                // for a single tab ("the second tab"); "three tabs" is a
                // count and is left to the count logic.
                if !p.starts_with("nth:") || !tab_count_word(w, &words) {
                    pos = p.to_string();
                }
                continue;
            }
        }
        if is_action_word(w) {
            continue;
        }
        if is_number_word(w) {
            continue; // a count ("three tabs"), not a title
        }
        sel_words.push(w.to_string());
    }
    sel.push_str(&sel_words.join(" "));
    (sel, pos)
}

/// Reports whether a cardinal number word is a count ("three tabs"), not a
/// title (the words of Go's `numberWords`).
fn is_number_word(w: &str) -> bool {
    matches!(
        w,
        "one" | "two" | "couple" | "both" | "three" | "four" | "five" | "six" | "seven" | "eight" | "nine" | "ten"
    )
}

/// Reports whether an ordinal/number word in the request counts tabs ("close
/// three tabs", "the three tabs") rather than placing one ("the second tab"):
/// the word "tab"/"tabs" follows it directly.
pub fn tab_count_word(w: &str, words: &[String]) -> bool {
    for (i, x) in words.iter().enumerate() {
        if x == w && i + 1 < words.len() && (words[i + 1] == "tabs" || words[i + 1] == "tab") {
            return words[i + 1] == "tabs";
        }
    }
    false
}

/// Reports whether a word is one of the request's action words (its bare form
/// or its -e form: "close"/"closee").
pub fn is_action_word(w: &str) -> bool {
    let aw = action_words();
    aw.contains(w) || aw.contains(&format!("{w}e"))
}

/// Reports whether a request that names a website address is about a tab of
/// the browser's strip ("switch to the tab with python.org", "close the tab
/// with example.com", "right click on the tab with example.com") rather than
/// a page to open: the address names the tab, it is not navigated to. "open a
/// new tab and go to example.com" is still a navigation.
pub fn tab_domain_request(text: &str) -> bool {
    let low = text.to_lowercase();
    let mut has_tab = false;
    for w in low.split_whitespace() {
        let w = w.trim_matches(|c| ",;:!?\"'()[]".contains(c));
        if w == "tab" || w == "tabs" {
            has_tab = true;
            break;
        }
    }
    if !has_tab {
        return false;
    }
    for nav in ["new tab", "another tab", "fresh tab", "go to", "navigate", "visit ", "browse ", "load "] {
        if low.contains(nav) {
            return false;
        }
    }
    true
}

/// Routes a request about the browser's tabs to the tab strip of the browser
/// open now: the tab named (by title or place) is kept as the target's
/// selector, closing the other tabs, reopening the closed tab and switching
/// to a tab become the browser's own ways, and a question about tabs ("which
/// tab is active?", "what tabs are open?") is answered from the strip.
/// Reports whether `res` was rewritten; false when the request is not about
/// the browser's tabs.
pub fn browser_tab_request(g: &Graph, res: &mut Resolution, text: &str, rc: &ResolveContext) -> bool {
    if res.question.is_some() || !browser_context_on_screen(g, rc) {
        return false;
    }
    let words: Vec<String> = text.to_lowercase().split_whitespace().map(|s| s.to_string()).collect();
    let has = |want: &[&str]| -> bool {
        for t in &words {
            let t = t.trim_matches(|c| ",;:!?\"'()[]".contains(c));
            if want.contains(&t) {
                return true;
            }
        }
        false
    };
    if !has(&["tab", "tabs"]) {
        return false;
    }
    let Some(tab) = g.get("browser.tab") else {
        return false;
    };
    let on_tabs = res.concept_id == tab.id
        || g.is_a(&res.concept_id, &tab.id)
        || res.concept_id == "browser.state"
        || (res.act_on == tab.id || res.act_on == "browser.state");
    let (mut sel, pos) = tab_selector(text);
    let others = has(&["other", "others"])
        || (has(&["all", "every", "each"])
            && has(&["except", "but", "apart", "aside", "than", "excepting"]));
    let mut count = 0i64;
    if let Some(n) = res.params.get("count").and_then(|v| v.as_i64()) {
        count = n;
    }
    let close_verb = has(&["close", "closing", "closed", "shut", "kill", "delete"]);
    // "close new tabs", "close all new tabs", "close the new tab on the
    // right": a new-tab (blank) page is a tab of the strip like any other —
    // the request names the new-tab pages to close, not a new tab to open
    // (the phrase "new tab" matches the new-tab action's alias first).
    if close_verb && has(&["new", "blank", "empty"]) && (has(&["tab", "tabs"]) || on_tabs) {
        let all_new = has(&["all", "every", "each"]) || (has(&["tabs"]) && !has(&["one", "single"]));
        let mut what = "a new-tab page tab of the browser's strip";
        let mut side = "";
        if all_new {
            what = "every new-tab page tab of the browser's strip";
        } else if has(&["left", "leftmost"]) {
            side = "left";
            what = "the new-tab page tab on the left of the browser's strip";
        } else if has(&["right", "rightmost"]) {
            side = "right";
            what = "the new-tab page tab on the right of the browser's strip";
        }
        set_tab(g, res, &tab, &sel, &pos, others, "act.close-tab", what);
        res.params.remove("count");
        res.params.remove("previous");
        res.params.remove("where");
        res.params.insert("newTab".to_string(), Value::Bool(true));
        if all_new {
            res.params.insert("allNew".to_string(), Value::Bool(true));
            res.params.remove("select");
            res.params.remove("tabPos");
        } else if !side.is_empty() {
            res.params.insert("newTabSide".to_string(), Value::String(side.to_string()));
            res.params.remove("select");
        }
        return true;
    }
    // "show the python.org tab", "switch to the kernel.org tab": a site named
    // with "tab" is the tab showing that site, not a page to open.
    if res.concept_id == "web.site"
        && !has(&["new", "another", "fresh"])
        && has(&["switch", "show", "select", "choose", "activate", "focus", "bring", "jump", "go"])
        && !has(&["open", "goto"])
    {
        if let Some(Value::String(domain)) = res.params.get("domain") {
            if !domain.is_empty() {
                sel = domain.clone();
                set_tab(
                    g,
                    res,
                    &tab,
                    &sel,
                    &pos,
                    others,
                    "act.click",
                    &format!("the tab showing {domain} on the browser's strip (a click on its label shows it)"),
                );
                return true;
            }
        }
    }
    match res.action_id.as_str() {
        "act.close" | "act.close-tab" => {
            if !on_tabs {
                return false;
            }
            if others {
                // "close all tabs except the active one", "close other tabs":
                // every tab but the one shown is closed; the one shown stays.
                set_tab(
                    g,
                    res,
                    &tab,
                    &sel,
                    &pos,
                    others,
                    "act.close-tab",
                    "the tabs of the browser's strip except the active one",
                );
                res.params.remove("count");
                res.params.remove("previous");
                return true;
            }
            if count > 1 {
                return false; // "close the previous three tabs": the strip's count logic
            }
            if !sel.is_empty() || !pos.is_empty() {
                let what = if sel.is_empty() { pos.clone() } else { sel.clone() };
                set_tab(
                    g,
                    res,
                    &tab,
                    &sel,
                    &pos,
                    others,
                    "act.close-tab",
                    &format!("the {what} tab of the browser's strip"),
                );
                return true;
            }
            // "close the tab on the left", "close the tab to the left of this
            // one": the tab before the active one (not the active tab itself).
            if pos.is_empty() {
                if let Some(Value::String(where_)) = res.params.get("where") {
                    match where_.as_str() {
                        "left" => {
                            set_tab(
                                g,
                                res,
                                &tab,
                                &sel,
                                &pos,
                                others,
                                "act.close-tab",
                                "the tab before the active one of the browser's strip",
                            );
                            res.params.remove("where");
                            res.params.insert("tabPos".to_string(), Value::String("previous".to_string()));
                            return true;
                        }
                        "right" => {
                            set_tab(
                                g,
                                res,
                                &tab,
                                &sel,
                                &pos,
                                others,
                                "act.close-tab",
                                "the tab after the active one of the browser's strip",
                            );
                            res.params.remove("where");
                            res.params.insert("tabPos".to_string(), Value::String("next".to_string()));
                            return true;
                        }
                        _ => {}
                    }
                }
            }
            // "close the active tab", "close this tab": the tab shown now.
            if has(&["active", "current", "this", "shown"]) && pos.is_empty() {
                set_tab(
                    g,
                    res,
                    &tab,
                    &sel,
                    &pos,
                    others,
                    "act.close-tab",
                    "the active tab of the browser's strip",
                );
                res.params.insert("tabPos".to_string(), Value::String("active".to_string()));
                return true;
            }
        }
        "act.close-other-tabs" | "act.close-others" | "act.close-all" => {
            if on_tabs || res.concept_id == "display" || res.concept_id == "desktop" || has(&["tab", "tabs"]) {
                set_tab(
                    g,
                    res,
                    &tab,
                    &sel,
                    &pos,
                    others,
                    "act.close-tab",
                    "the tabs of the browser's strip except the active one",
                );
                res.params.insert("others".to_string(), Value::Bool(true));
                res.params.remove("count");
                return true;
            }
        }
        "act.reopen-closed-tab" | "act.reopen" | "act.restore" => {
            set_tab(
                g,
                res,
                &tab,
                &sel,
                &pos,
                others,
                "act.reopen-closed-tab",
                "the tab closed last in the browser (Ctrl+Shift+T)",
            );
            res.params.remove("select");
            res.params.remove("tabPos");
            return true;
        }
        "act.right-click" | "act.double-click" => {
            // "right click on the tab with wikipedia": the tab is picked by
            // its name on the strip; the click itself (and the menu it opens)
            // is the generic path's.
            if on_tabs && (!sel.is_empty() || !pos.is_empty()) {
                res.params.insert("select".to_string(), Value::String(sel.clone()));
                if !pos.is_empty() {
                    res.params.insert("tabPos".to_string(), Value::String(pos.clone()));
                }
            }
            return false;
        }
        "act.move" | "act.drag" => {
            // "move the python tab all the way to the right", "drag the last
            // tab to the left end": the tab is carried in the strip by its
            // label, not the window (a tab is not a window's frame).
            if (on_tabs || has(&["tab", "tabs"])) && (!sel.is_empty() || !pos.is_empty()) {
                let place = tab_move_place(text, &pos);
                if place.is_empty() {
                    return false;
                }
                let what = if sel.is_empty() { pos.clone() } else { sel.clone() };
                set_tab(
                    g,
                    res,
                    &tab,
                    &sel,
                    &pos,
                    others,
                    "act.move",
                    &format!(
                        "drag the {} tab to the {} place on the browser's strip",
                        what,
                        tab_place_name(&place)
                    ),
                );
                res.params.remove("tabPos");
                res.params.remove("where");
                res.params.remove("corner");
                res.params.remove("dx");
                res.params.remove("dy");
                res.params.insert("tabPlace".to_string(), Value::String(place));
                return true;
            }
        }
        "act.enable" | "act.select" | "act.click" | "act.switch-window" | "act.open" | "act.show" | "act.focus" => {
            if !on_tabs
                && !has(&["switch", "go", "show", "activate", "select", "choose", "focus", "bring", "click", "jump"])
            {
                return false;
            }
            if !has(&[
                "switch", "go", "show", "activate", "select", "choose", "focus", "bring", "click", "jump", "make",
                "tab", "tabs",
            ]) {
                return false;
            }
            // "open a new tab" is the browser's new-tab way (browserTabAction).
            if has(&["new", "another", "fresh"]) {
                return false;
            }
            if res.action_id == "act.open" && sel.is_empty() && pos.is_empty() {
                return false; // "open the tab" alone: nothing picks one
            }
            let what = if sel.is_empty() { pos.clone() } else { sel.clone() };
            set_tab(
                g,
                res,
                &tab,
                &sel,
                &pos,
                others,
                "act.click",
                &format!("the {} tab of the browser's strip (a click on its label shows it)", what),
            );
            return true;
        }
        _ => {}
    }
    false
}

/// Rewrites `res` to act on the browser's tab strip: the action, the tab
/// concept, the reason and the selector parameters (`select`, `tabPos`,
/// `others`).
#[allow(clippy::too_many_arguments)]
fn set_tab(
    g: &Graph,
    res: &mut Resolution,
    tab: &Concept,
    sel: &str,
    pos: &str,
    others: bool,
    act_id: &str,
    reason: &str,
) {
    if let Some(a) = g.get(act_id) {
        res.action_id = a.id.clone();
        res.action_name = a.name.clone();
    }
    res.concept_id = tab.id.clone();
    res.concept_name = tab.name.clone();
    res.act_on = tab.id.clone();
    res.reason = reason.to_string();
    res.params.remove("select");
    res.params.remove("tabPos");
    if !sel.is_empty() {
        res.params.insert("select".to_string(), Value::String(sel.to_string()));
    }
    if !pos.is_empty() {
        res.params.insert("tabPos".to_string(), Value::String(pos.to_string()));
    }
    if others {
        // The tab kept is the one shown; no tab is named.
        res.params.remove("tabPos");
        res.params.remove("select");
        res.params.insert("others".to_string(), Value::Bool(true));
    }
}

/// Marks a question about the browser's tabs ("which tab is active?", "what
/// tabs are open?", "how many tabs?"): the strip is read for the answer.
/// Reports whether the question is about tabs (and rewrites it in place).
pub fn tab_question(q: &mut Question, text: &str) -> bool {
    let t = text.to_lowercase();
    if !t.contains("tab") {
        return false;
    }
    if q.kind != "what" && q.kind != "count" && q.kind != "exists" && q.kind != "where" {
        return false;
    }
    q.kind = "tabs".to_string();
    q.active = t.contains("active")
        || t.contains("current")
        || t.contains("shown")
        || t.contains("which tab");
    q.count = q.kind == "count" || t.contains("how many");
    q.new_tabs = t.contains("new tab")
        || t.contains("new tabs")
        || t.contains("blank tab")
        || t.contains("empty tab");
    true
}

/// Where a move request carries a tab: "last" (all the way to the right, the
/// far right, the right end), "first" (the left end), "next" / "previous"
/// (one step), or the position tabSelector already read ("last", "first",
/// "nth:N").
pub fn tab_move_place(text: &str, pos: &str) -> String {
    let low = text.to_lowercase();
    let has = |ps: &[&str]| -> bool { ps.iter().any(|p| low.contains(p)) };
    let right = has(&["right"]);
    let left = has(&["left"]);
    // The bare word "end" is read as "last" by tabSelector: the side the
    // request names ("the left end", "the right end") says which end it is.
    if has(&[
        "far left",
        "left end",
        "left-hand end",
        "left end of",
        "first position",
        "beginning",
        "front of the strip",
    ]) {
        return "first".to_string();
    }
    if has(&[
        "far right",
        "right end",
        "right-hand end",
        "right end of",
        "last position",
    ]) {
        return "last".to_string();
    }
    if has(&["all the way", "rightmost", "leftmost"]) {
        if left && !right {
            return "first".to_string();
        }
        if right && !left {
            return "last".to_string();
        }
        return pos.to_string();
    }
    if has(&[
        "one step",
        "one place",
        "one position",
        "by one",
        "a step",
        "slightly",
        "one spot",
    ]) {
        if left && !right {
            return "previous".to_string();
        }
        return "next".to_string();
    }
    if has(&["to the right", "rightwards"]) {
        return "last".to_string();
    }
    if has(&["to the left", "leftwards"]) {
        return "first".to_string();
    }
    if pos == "first" || pos == "last" || pos == "next" || pos == "previous" || pos.starts_with("nth:") {
        return pos.to_string();
    }
    if right && !left {
        return "last".to_string();
    }
    if left && !right {
        return "first".to_string();
    }
    String::new()
}

/// Names a tab place for the report.
pub fn tab_place_name(place: &str) -> String {
    match place {
        "last" => return "last (far right)".to_string(),
        "first" => return "first (far left)".to_string(),
        "next" => return "next".to_string(),
        "previous" => return "previous".to_string(),
        _ => {}
    }
    if let Some(rest) = place.strip_prefix("nth:") {
        return ordinal_name(must_atoi(rest) as i64);
    }
    place.to_string()
}

/// Parses the leading digits of a string (0 when there are none).
pub fn must_atoi(s: &str) -> i32 {
    let mut n = 0i32;
    for c in s.chars() {
        if !c.is_ascii_digit() {
            return n;
        }
        n = n * 10 + (c as i32 - '0' as i32);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_selector_reads_title_and_place() {
        assert_eq!(tab_selector("switch to the tab with wikipedia"), ("wikipedia".to_string(), String::new()));
        assert_eq!(
            tab_selector("close the tab with example.com"),
            ("example.com".to_string(), String::new())
        );
        assert_eq!(tab_selector("close the last tab"), (String::new(), "last".to_string()));
        assert_eq!(tab_selector("close the second tab"), (String::new(), "nth:2".to_string()));
        assert_eq!(tab_selector("switch to the next tab"), (String::new(), "next".to_string()));
        assert_eq!(tab_selector("close the active tab"), (String::new(), "active".to_string()));
        // "close three tabs" is a count, not a place nor a title.
        assert_eq!(tab_selector("close three tabs"), (String::new(), String::new()));
        assert_eq!(tab_selector("close the three tabs"), (String::new(), String::new()));
        assert_eq!(tab_selector("close the previous tab"), (String::new(), "previous".to_string()));
    }

    #[test]
    fn tab_move_place_and_place_name() {
        assert_eq!(tab_move_place("move python tab all the way to the right", ""), "last");
        assert_eq!(tab_move_place("move the python tab to the far right", ""), "last");
        assert_eq!(tab_move_place("move the python tab to the left end", ""), "first");
        assert_eq!(tab_move_place("move the python tab one position to the right", ""), "next");
        assert_eq!(tab_move_place("move the python tab to the right", ""), "last");
        assert_eq!(tab_move_place("move the python tab to the left", ""), "first");
        assert_eq!(tab_place_name("last"), "last (far right)");
        assert_eq!(tab_place_name("first"), "first (far left)");
        assert_eq!(tab_place_name("next"), "next");
        assert_eq!(tab_place_name("previous"), "previous");
        assert_eq!(tab_place_name("nth:3"), ordinal_name(3));
        assert_eq!(tab_place_name("here"), "here");
    }

    #[test]
    fn tab_domain_request_only_for_tab_requests() {
        assert!(tab_domain_request("switch to the tab with python.org"));
        assert!(tab_domain_request("close the tab with example.com"));
        assert!(tab_domain_request("right click on the tab with example.com"));
        assert!(!tab_domain_request("open a new tab and go to example.com"));
        assert!(!tab_domain_request("open example.com"));
        assert!(!tab_domain_request("go to python.org"));
    }

    #[test]
    fn must_atoi_reads_digits() {
        assert_eq!(must_atoi("12"), 12);
        assert_eq!(must_atoi("7x"), 7);
        assert_eq!(must_atoi(""), 0);
        assert_eq!(must_atoi("x"), 0);
    }
}
