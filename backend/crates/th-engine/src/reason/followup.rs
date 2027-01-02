//! Port of `backend/internal/execution-engine/concept-space/v1/followup.go`.
//!
//! Follow-up requests: a message that names only an action or a wanted change
//! of state ("close it", "maximize", "make it bigger", "again") has no subject
//! of its own. The subject is what the previous request was about.

use crate::*;

use std::sync::LazyLock;

use regex::Regex;

static PRONOUN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(it|them|that|this|one|him|her|same one|same)\b").expect("static regex")
});

static RE_FOLLOWUP_AGAIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(again|repeat|do it again|once more|same thing|the same)$").expect("static regex")
});

/// `isRepeatRequest` reports whether the request asks for the previous step
/// again ("again", "do it again", "repeat", "once more"): a follow-up
/// command, never a question — although "do " opens it like "do you ...".
pub fn is_repeat_request(text: &str) -> bool {
    let lower = text.to_lowercase();
    let clean = lower.replace("please", "").replace("now", "");
    RE_FOLLOWUP_AGAIN.is_match(clean.trim())
}

static RE_CLICK_AGAIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(click|press|tap|push|hit|double-click|right-click)\s+(it|that|this|the same thing)\s+again$")
        .expect("static regex")
});

/// `reOwnFileName` matches a word that is a file name with an extension
/// ("report.txt", "notes.md", "script.sh", "hello-2.12.1.tar.gz").
static RE_OWN_FILE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9_~-][A-Za-z0-9_.~-]*\.[A-Za-z][A-Za-z0-9]{0,5}$").expect("static regex")
});

/// `reCorrectionPrefix` matches the words a user puts before a correction of
/// what was just done: "i mean go to /home/root", "I said open the Downloads
/// folder", "no, /tmp", "actually the right one", "sorry, make it bigger".
static RE_CORRECTION_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:no|nope|not\s+that|sorry|excuse\s+me|i\s+mean|i\s+meant|i\s+said|what\s+i\s+mean(?:\s+is)?|actually|rather)\b[\s,:;.!\-–—]*")
        .expect("static regex")
});

static RE_CALC_REF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(result|answer|total|number|value|it|that)\b").expect("static regex")
});
static RE_CALC_NUM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"-?\d+(?:\.\d+)?").expect("static regex"));
static RE_CALC_ADD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(add|plus)\b").expect("static regex"));
static RE_CALC_SUB: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(subtract|minus|take|less)\b").expect("static regex"));
static RE_CALC_MUL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(multiply|multiplied|times)\b").expect("static regex"));
static RE_CALC_DIV: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(divide|divided|over)\b").expect("static regex"));
static RE_CALC_LAST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(clear|reset|all clear)\b").expect("static regex"));
/// A calculation continued with the operation alone ("divide by 4", "multiply
/// by 3", "add 6", "subtract 1", "times 3", "minus 5"): the number the
/// calculator shows is what it is done to — a person saying just that means
/// the result before.
static RE_CALC_BARE_OP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:please\s+)?(?:(?:then|and|now)\s+)?(divided?|multiply|multiplied|times|add|plus|subtract|minus|take away|less|over)\s*(?:by|to|from|than)?\s*(-?\d+(?:\.\d+)?)\s*[?.!]*$")
        .expect("static regex")
});

/// `previousSubjectIsMenu` reports whether the previous request was about a
/// menu (the applications menu, the open menu surface).
pub fn previous_subject_is_menu(g: &Graph, previous: &str) -> bool {
    let clauses = clauses(previous.trim());
    if clauses.is_empty() {
        return false;
    }
    // Any clause naming a menu counts: "open applications menu->settings" and
    // "open the applications menu and click settings" navigated a menu, so a
    // follow-up naming an entry ("open system", "open multimedia", "hover
    // over system") is about that menu's entry, never "... settings".
    for i in (0..clauses.len()).rev() {
        let Some(res) = resolve_local(g, &clauses[i]) else {
            continue;
        };
        if menu_subject(g, &res.concept_id) {
            return true;
        }
        let name = res.concept_name.trim().to_lowercase();
        if name == "menu" || name == "submenu" || name.ends_with(" menu") {
            return true;
        }
    }
    false
}

/// `menuSubject` reports whether a concept id is a menu (the applications
/// menu, the menu surface): a follow-up that names an entry is about that
/// menu's entry.
pub fn menu_subject(g: &Graph, id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    for m in [
        C_MENU,
        "desktop.applications-menu",
        "ui.menu",
        "ui.submenu",
        "desktop.context-menu",
    ] {
        if id == m || g.is_a(id, m) {
            return true;
        }
    }
    false
}

/// `previousSubject` resolves the thing the previous request was about: the
/// last clause's concept (and where it was), or "" when that named nothing.
pub fn previous_subject(g: &Graph, previous: &str) -> (String, String) {
    let previous = previous.trim();
    if previous.is_empty() {
        return (String::new(), String::new());
    }
    let clauses = clauses(previous);
    let Some(last) = clauses.last() else {
        return (String::new(), String::new());
    };
    let Some(res) = resolve_local(g, last) else {
        return (String::new(), String::new());
    };
    if res.concept_id == "display" || res.concept_id == "desktop" {
        return (String::new(), String::new());
    }
    let where_ = res
        .params
        .get("where")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // A web search is about its topic ("what is vlc" → "VLC"): the next
    // request's "its" is that, not the browser.
    (resolution_subject(Some(g), Some(&res)), where_)
}

/// The things a previous request named when it named several ("open a
/// terminal and a file manager" → "terminal and file manager"): what a plural
/// pronoun ("tile them side by side", "close them") stands for. "" when the
/// previous request named fewer than two things.
pub fn previous_subjects(g: &Graph, previous: &str) -> String {
    let parts = clauses(previous);
    if parts.len() < 2 {
        return String::new();
    }
    let mut names: Vec<String> = Vec::new();
    for c in &parts {
        let Some(r) = resolve_local(g, c) else {
            continue;
        };
        if !is_window_program_ref(Some(&r)) {
            continue;
        }
        let n = resolution_subject(Some(g), Some(&r));
        if n.is_empty() || names.iter().any(|x| x.eq_ignore_ascii_case(&n)) {
            continue;
        }
        names.push(n);
    }
    if names.len() < 2 {
        return String::new();
    }
    names.join(" and ")
}

/// `completeFollowup` gives a subject-less request its subject from the
/// previous request: a pronoun is replaced by it ("make it bigger" → "make
/// terminal bigger"), a bare action gets it appended ("maximize" → "maximize
/// terminal"), and "again"/"repeat" repeats the previous clause. The result is
/// the request as the engine should read it; `None` when the request names a
/// subject of its own or none can be found.
pub fn complete_followup(g: &Graph, request: &str, previous: &str) -> Option<String> {
    let request = request.trim();
    if request.is_empty() {
        return None;
    }
    // A request that names its own file or folder ("rename report.txt to
    // summary.txt", "delete notes.md", "copy notes.md to archive") is about
    // that file: its object is not a missing subject to take from the
    // previous request ("create a new folder called invoices" must not turn
    // the rename into "... to summary.txt folder").
    if request_names_own_file(request) {
        return None;
    }
    // A request about the browser's tabs ("close new tabs", "open the python
    // tab", "move the tab to the right") names its own object — the strip —
    // so the previous request's subject is never appended to it.
    if request_names_own_tab(request) {
        return None;
    }
    // A hover names the thing the pointer rests on ("hover over settings",
    // "hover over system", "point at the icon"): never a missing subject to
    // fill from the previous request — "hover over system" after a settings
    // task is not "hover over system settings".
    if request_is_hover(request) {
        return None;
    }
    let (subject, where_) = previous_subject(g, previous);
    if subject.is_empty() {
        return None;
    }
    // A compound that names its own subject ("search what is gimp, open its
    // official website") is self-contained: its "its" is what the same
    // message just named, not what the previous request was about.
    let req_clauses = clauses(request);
    if req_clauses.len() > 1
        && let Some(first) = resolve_local(g, &req_clauses[0])
        && first.concept_id != "display"
        && first.concept_id != "desktop"
    {
        return None;
    }
    let lower = request.to_lowercase();
    // A complete request names its action and needs no subject: a key ("press
    // escape", "ctrl+c"), a pause, a scroll direction — and the browser's own
    // new window / new tab ("open a new window" after the file manager was
    // opened is still a browser window, never "... file manager": its target
    // is the display and the browser on screen is what it acts on).
    if let Some(own) = resolve_local(g, request)
        && (own.action_id == "act.key"
            || own.action_id == "act.wait"
            || own.action_id == "act.scroll"
            || own.action_id.starts_with("act.scroll-")
            || own.action_id == "act.open-in-new-window"
            || own.action_id == "act.new-tab"
            || own.action_id == "act.reopen-closed-tab")
    {
        return None;
    }
    // "again", "do it again", "repeat that": the previous step once more.
    let clean = lower.replace("please", "").replace("now", "");
    let clean = clean.trim();
    if RE_FOLLOWUP_AGAIN.is_match(clean) {
        let clauses = clauses(previous.trim());
        return clauses.last().cloned();
    }
    // "click it again", "press that again": the same click once more — the
    // thing clicked is the whole previous step (the calculator's button on the
    // panel, a link, an icon), not the generic word "button" its resolution
    // happened to name.
    if RE_CLICK_AGAIN.is_match(clean) {
        let clauses = clauses(previous.trim());
        return clauses.last().cloned();
    }
    // "go to its official website" after "search what is vlc": the possessive
    // is the subject of the previous request (VLC).
    if let Some(eff) = possessive_request(request, &subject)
        && resolve_local(g, &eff).is_some()
    {
        return Some(eff);
    }
    let own = resolve_local(g, request);
    if let Some(own) = &own
        && own.concept_id != "display"
        && own.concept_id != "desktop"
        && !followup_overrides_own(g, request, own)
    {
        return None; // it names its own subject
    }
    // The previous request was about a menu ("open the applications menu") and
    // this one names an entry that is not a concept of its own ("open
    // multimedia", "open system", "hover over system"): it is an entry of the
    // open menu. Appending the menu ("open multimedia applications menu")
    // would reopen the menu instead of acting on its entry — the entry is read
    // from the open menu by its name.
    if let Some(own) = &own
        && (own.concept_id == "display" || own.concept_id == "desktop")
        && !PRONOUN_RE.is_match(request)
        && !menu_entry_name_from_request(own).is_empty()
        && previous_subject_is_menu(g, previous)
    {
        return None;
    }
    // A click that names what to click on ("click on About", "press Submit"):
    // the words are the thing on screen (a link, a button, a line of text on
    // the page), not a missing subject — appending the previous subject would
    // turn "click on About" into "click on About website".
    if let Some(own) = &own
        && matches!(
            own.action_id.as_str(),
            "act.click" | "act.double-click" | "act.right-click"
        )
        && click_names_own_text(request)
    {
        return None;
    }
    if whole_desktop_request(request, own.as_ref()) {
        // "close all", "close everything", "minimize all": every window on
        // the desktop is meant — giving it the previous subject would scope it
        // to that one program and leave every other window open.
        return None;
    }
    // Text written after a colon ("type: hello", "add a new line: three") is
    // literal: only the command before the colon takes the subject, never the
    // text itself ("this" in "write this text: …" is not a pronoun).
    if let (eff, true) = complete_colon_request(g, request, &subject, &where_) {
        return Some(eff);
    }
    // A plural pronoun ("tile them side by side", "close them") after a
    // request that named several things ("open a terminal and a file
    // manager") stands for all of them, not only the last clause's subject
    // (BUG 5: "them" became the file manager alone and the terminal stayed
    // maximized): it is replaced by the list ("tile terminal and file
    // manager side by side").
    let effective = match PRONOUN_RE.find(request) {
        Some(loc) => {
            let word = loc.as_str().to_lowercase();
            let mut subj = subject.clone();
            if word == "them" {
                let many = previous_subjects(g, previous);
                if !many.is_empty() {
                    subj = many;
                }
            }
            format!("{}{}{}", &request[..loc.start()], subj, &request[loc.end()..])
        }
        None => format!("{request} {subject}").trim().to_string(),
    };
    let mut has_where = own.is_some();
    if let Some(own) = &own {
        has_where = own.params.get("where").and_then(|v| v.as_str()).is_some();
    }
    let effective = if !where_.is_empty() && !has_where {
        format!("{effective} on the {where_}").trim().to_string()
    } else {
        effective
    };
    if resolve_local(g, &effective).is_none() {
        return None;
    }
    Some(effective)
}

/// `requestIsHover` reports whether a request hovers a thing it names itself
/// ("hover over settings", "point at the icon", "move the pointer onto it"):
/// the thing hovered is the object of the request, not a missing subject. A
/// bare "hover" (no object) still takes the previous subject; a pronoun
/// ("hover over it") is completed with it as usual.
pub fn request_is_hover(request: &str) -> bool {
    if PRONOUN_RE.is_match(request) {
        return false;
    }
    let toks = tokenize(&request.to_lowercase());
    let mut saw_verb = false;
    for w in toks {
        let w = w.as_str();
        if w == "hover" || w == "hovering" || w == "point" {
            saw_verb = true;
            continue;
        }
        if !saw_verb {
            continue;
        }
        match w {
            "over" | "at" | "on" | "onto" | "upon" | "to" | "into" | "the" | "a" | "an"
            | "mouse" | "pointer" | "cursor" | "please" => continue,
            _ => return true, // a named thing follows the hover verb
        }
    }
    false
}

/// `requestNamesOwnTab` reports whether a request is about the browser's tabs
/// ("tab"/"tabs"): a tab request names its own object (the strip), so it is
/// never completed with the previous request's subject.
pub fn request_names_own_tab(request: &str) -> bool {
    contains_any_token(&tokenize(&request.to_lowercase()), &["tab", "tabs"])
}

/// `requestNamesOwnFile` reports whether a request names a file or a folder of
/// its own: a written path, or a file name with an extension. Such a request
/// is self-contained — the file is its object, never a missing subject filled
/// in from the previous request.
pub fn request_names_own_file(request: &str) -> bool {
    for w in request.split_whitespace() {
        let w = w.trim_matches(|c| {
            matches!(
                c,
                '"' | '\'' | '`' | '(' | ')' | ',' | ';' | ':' | '!' | '?' | '.'
            )
        });
        if w.is_empty() {
            continue;
        }
        if w.starts_with('/') || w.starts_with("~/") || w.starts_with("./") || w.starts_with("../")
        {
            return true;
        }
        if RE_OWN_FILE_NAME.is_match(w) {
            return true;
        }
    }
    false
}

/// `followupOverridesOwn` reports whether a request that names a thing of its
/// own is still about the previous request's subject: a pronoun ("tile it to
/// the right", "make it take the right half", "move it back to workspace 1")
/// names the subject, so another concept the words happen to resolve to — the
/// generic window, the workspace destination, or a homonym the request never
/// writes ("make" resolving to Linux, "snap" to the snap tool) — is not a
/// subject of its own. A request that writes its own thing instead ("maximize
/// firefox", "add 6 to it") is left alone.
pub fn followup_overrides_own(g: &Graph, request: &str, own: &Resolution) -> bool {
    if !PRONOUN_RE.is_match(request) {
        return false;
    }
    if !request_names_own_subject(g, request, own) {
        return true;
    }
    matches!(
        own.action_id.as_str(),
        "act.tile"
            | "act.maximize"
            | "act.restore"
            | "act.minimize"
            | "act.move"
            | "act.drag"
            | "act.center"
            | "act.resize"
            | "act.cover"
            | "act.switch-workspace"
            | "act.move-to-workspace"
    )
}

/// `requestNamesOwnSubject` reports whether the thing a resolution names is
/// written in the request itself (its name or an alias), rather than a generic
/// window/workspace the words name only as a destination.
pub fn request_names_own_subject(g: &Graph, request: &str, own: &Resolution) -> bool {
    if matches!(
        own.concept_id.as_str(),
        "display" | "desktop" | "workspace" | "background"
    ) || own.concept_id == C_WINDOW
    {
        return false;
    }
    let low = request.to_lowercase();
    let has = |s: &str| -> bool {
        let s = s.trim().to_lowercase();
        !s.is_empty() && low.contains(&s)
    };
    if has(&own.concept_name) {
        return true;
    }
    if let Some(c) = g.get(&own.concept_id) {
        if has(&c.name) {
            return true;
        }
        for a in &c.aliases {
            if has(a) {
                return true;
            }
        }
    }
    false
}

/// `clickNamesOwnText` reports whether a click request names the words to
/// click on ("click on About", "press Submit"): the words after the action are
/// a thing on screen, not a subject to take from the previous request. Words
/// that name the browser's own interface ("click on the tab", "the address
/// bar") and pronouns ("click on it") are not such a name.
pub fn click_names_own_text(request: &str) -> bool {
    if PRONOUN_RE.is_match(request) {
        return false;
    }
    let actions = action_words();
    let mut named = 0;
    for tok in tokenize(request) {
        if actions.contains(&tok) {
            continue;
        }
        if chrome_word(&tok) {
            return false;
        }
        named += 1;
    }
    named > 0
}

/// `wholeDesktopRequest` reports whether the request itself is about every
/// window on the desktop ("close all", "close everything", "minimize all"): it
/// has no subject to take from the previous request.
pub fn whole_desktop_request(request: &str, own: Option<&Resolution>) -> bool {
    let Some(own) = own else {
        return false;
    };
    match own.action_id.as_str() {
        "act.close-all" | "act.minimize-all" | "act.show-desktop" => true,
        "act.close" => {
            if own.concept_id == "display" || own.concept_id == "desktop" {
                for w in tokenize(&request.to_lowercase()) {
                    match w.as_str() {
                        "all" | "every" | "everything" | "both" | "window" | "windows" | "app"
                        | "apps" | "application" | "applications" => return true,
                        _ => {}
                    }
                }
            }
            false
        }
        _ => false,
    }
}

/// `completeAssist` completes a user-assist message ("close it") with the
/// subject of the task it assists: the whole request's clauses are looked at
/// from the last to the first, and the thing the user can point at on screen —
/// a program, a window, a desktop thing — is preferred over a notion the task
/// was about in passing (after "open terminal and update packages", "it" is
/// the terminal, not the packages).
pub fn complete_assist(g: &Graph, msg: &str, context_of: &str, current: &str) -> Option<String> {
    let (subject, where_) = assist_subject(g, context_of, current);
    if !subject.is_empty()
        && let Some(eff) = complete_with(g, msg, &subject, &where_)
    {
        return Some(eff);
    }
    complete_followup(g, msg, current)
}

/// `assistSubject` is what a follow-up of the task is about.
pub fn assist_subject(g: &Graph, context_of: &str, current: &str) -> (String, String) {
    for text in [context_of, current] {
        if text.trim().is_empty() {
            continue;
        }
        let clauses = clauses(text);
        let mut fallback = String::new();
        let mut fallback_where = String::new();
        for i in (0..clauses.len()).rev() {
            let Some(res) = resolve_local(g, &clauses[i]) else {
                continue;
            };
            if res.concept_id == "display" || res.concept_id == "desktop" {
                continue;
            }
            if fallback.is_empty() {
                fallback = res.concept_name.clone();
                fallback_where = where_of(Some(&res));
            }
            let is_program = g.is_a(&res.concept_id, "program")
                || res.concept_id == C_WINDOW
                || g.is_a(&res.concept_id, C_WINDOW);
            if is_program {
                if let Some(c) = g.get(&res.concept_id) {
                    return (c.name.clone(), where_of(Some(&res)));
                }
            }
        }
        if !fallback.is_empty() {
            return (fallback, fallback_where);
        }
    }
    (String::new(), String::new())
}

/// `whereOf` is the placement a resolution carries ("left", "right", ...).
pub fn where_of(res: Option<&Resolution>) -> String {
    res.and_then(|r| r.params.get("where"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// `completeWith` completes a subject-less message with a given subject.
pub fn complete_with(g: &Graph, msg: &str, subject: &str, where_: &str) -> Option<String> {
    let request = msg.trim();
    if request.is_empty() {
        return None;
    }
    if request_names_own_tab(request) {
        return None;
    }
    if request_is_hover(request) {
        return None;
    }
    let own = resolve_local(g, request);
    if let Some(own) = &own
        && own.concept_id != "display"
        && own.concept_id != "desktop"
        && !followup_overrides_own(g, request, own)
    {
        return None; // it names its own subject
    }
    // A click that names what to click on ("click on About", "press Submit"):
    // the words are the thing on screen (a link, a button, a line of text on
    // the page), not a missing subject — appending the previous subject would
    // turn "click on About" into "click on About website".
    if let Some(own) = &own
        && matches!(
            own.action_id.as_str(),
            "act.click" | "act.double-click" | "act.right-click"
        )
        && click_names_own_text(request)
    {
        return None;
    }
    if whole_desktop_request(request, own.as_ref()) {
        return None;
    }
    if let (eff, true) = complete_colon_request(g, request, subject, where_) {
        return Some(eff);
    }
    let effective = match PRONOUN_RE.find(request) {
        Some(loc) => format!(
            "{}{}{}",
            &request[..loc.start()],
            subject,
            &request[loc.end()..]
        ),
        None => format!("{request} {subject}").trim().to_string(),
    };
    let has_where = own
        .as_ref()
        .is_some_and(|o| o.params.get("where").and_then(|v| v.as_str()).is_some());
    let effective = if !where_.is_empty() && !has_where {
        format!("{effective} on the {where_}").trim().to_string()
    } else {
        effective
    };
    if resolve_local(g, &effective).is_none() {
        return None;
    }
    Some(effective)
}

/// `calcBareOperation` reads a request that is only an operation and a number
/// ("divide by 4", "multiply by 3", "add 6", "subtract 1") into the operator
/// and the number; `None` for anything else.
pub fn calc_bare_operation(request: &str) -> Option<(char, String)> {
    let m = RE_CALC_BARE_OP.captures(request.trim())?;
    let op = match m[1].to_lowercase().as_str() {
        "divide" | "divided" | "over" => '/',
        "multiply" | "multiplied" | "times" => '*',
        "add" | "plus" => '+',
        _ => '-',
    };
    Some((op, m[2].to_string()))
}

/// `calcFollowup` reads a calculation that continues from the result of the
/// one before ("then add 6 to the result", "multiply the result by 2") into
/// the calculation itself ("compute 12 + 6"): the last value the calculator
/// showed is the starting number. A request that is only an operation and a
/// number ("divide by 4") continues the same way.
pub fn calc_followup(mem: &ConceptMemory, request: &str) -> Option<String> {
    let low = request.trim().to_lowercase();
    if low.is_empty() || RE_CALC_LAST.is_match(&low) {
        return None;
    }
    if let Some((op, num)) = calc_bare_operation(&low) {
        let f = mem.get_fact("last.calc")?;
        let last = f.value.as_str().unwrap_or("").trim().to_string();
        if last.is_empty() || !is_numeric_reading(&last) {
            return None;
        }
        return Some(format!("compute {last} {op} {num}"));
    }
    if !RE_CALC_REF.is_match(&low) {
        return None;
    }
    let op = if RE_CALC_ADD.is_match(&low) {
        "+"
    } else if RE_CALC_SUB.is_match(&low) {
        "-"
    } else if RE_CALC_MUL.is_match(&low) {
        "*"
    } else if RE_CALC_DIV.is_match(&low) {
        "/"
    } else {
        return None;
    };
    let num = RE_CALC_NUM.find(&low).map(|m| m.as_str().to_string())?;
    if num.is_empty() {
        return None;
    }
    let f = mem.get_fact("last.calc")?;
    let last = f.value.as_str().unwrap_or("").trim().to_string();
    if last.is_empty() {
        return None;
    }
    Some(format!("compute {last} {op} {num}"))
}

/// `prevRequest` is what the previous request asked for: the action word, the
/// target it named and where it was.
#[derive(Clone, Debug, Default)]
pub struct PrevRequest {
    pub action_id: String,
    pub action_name: String,
    pub concept_id: String,
    pub concept_name: String,
    pub where_: String,
    pub clause: String,
}

/// `previousRequestOf` resolves the last clause of the previous request, so a
/// follow-up can name the same action and thing.
pub fn previous_request_of(g: &Graph, previous: &str) -> PrevRequest {
    let previous = previous.trim();
    if previous.is_empty() {
        return PrevRequest::default();
    }
    let clauses = clauses(previous);
    let Some(clause) = clauses.last() else {
        return PrevRequest::default();
    };
    let Some(res) = resolve_local(g, clause) else {
        return PrevRequest {
            clause: clause.clone(),
            ..Default::default()
        };
    };
    PrevRequest {
        action_id: res.action_id.clone(),
        action_name: res.action_name.clone(),
        concept_id: res.concept_id.clone(),
        concept_name: res.concept_name.clone(),
        where_: res
            .params
            .get("where")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        clause: clause.clone(),
    }
}

/// `CompleteFollowupWith` resolves a message that names no subject against the
/// previous request and against memory. Beyond `CompleteFollowup` (a pronoun
/// or a bare action), it understands:
///
/// - "the other one" / "the other window": the same thing on the other side;
/// - "the one on the left": the same thing on that side;
/// - "the folder I created" / "the program I opened": the thing remembered
///   from an earlier task;
/// - "do the same for X": the previous action on X;
/// - "use X instead": the previous action with X.
pub fn complete_followup_with(
    g: &Graph,
    mem: &ConceptMemory,
    request: &str,
    previous: &str,
) -> Option<String> {
    let request = request.trim();
    if request.is_empty() {
        return None;
    }
    // "then add 6 to the result": the calculation before it is the starting
    // value ("compute 12 + 6").
    if let Some(eff) = calc_followup(mem, request) {
        return Some(eff);
    }
    if let Some(eff) = complete_followup(g, request, previous) {
        return Some(eff);
    }
    let prev = previous_request_of(g, previous);
    let refs = parse_references(g, request);
    // "do the same for X": the previous action on X.
    for r in &refs {
        if r.kind != REF_SAME_FOR || r.target.is_empty() || prev.action_name.is_empty() {
            continue;
        }
        let eff = format!("{} {}", prev.action_name, r.target)
            .trim()
            .to_string();
        if resolve_local(g, &eff).is_some() {
            return Some(eff);
        }
    }
    // "the folder I created": replace the reference with the remembered name.
    for r in &refs {
        if r.kind != REF_MEMORY {
            continue;
        }
        let name = remembered_thing(mem, &r.hint, &r.concept_id);
        if name.is_empty() {
            continue;
        }
        // Keep the noun as well ("the folder My_Project-1"): the remembered
        // name alone reads as a digit or a program, the noun says what it is.
        let noun = noun_of_reference(r, Some(g));
        let replacement = if noun.is_empty() {
            name.clone()
        } else {
            format!("{noun} {name}")
        };
        let replaced = replace_first_fold(request, &r.text, &replacement);
        if resolve_local(g, &replaced).is_some() {
            return Some(replaced);
        }
    }
    // "the other one": the same thing on the other side (only when the
    // previous request said where it was: guessing which one is worse than
    // asking).
    for r in &refs {
        if r.kind != REF_OTHER || prev.concept_name.is_empty() {
            continue;
        }
        let where_ = opposite_side(&prev.where_);
        if where_.is_empty() {
            continue;
        }
        let eff = format!(
            "{} {} on the {}",
            prev.action_name, prev.concept_name, where_
        )
        .trim()
        .to_string();
        if resolve_local(g, &eff).is_some() {
            return Some(eff);
        }
    }
    // "the one on the left": the previous thing on that side.
    for r in &refs {
        if r.kind != REF_DEFINITE || prev.concept_name.is_empty() {
            continue;
        }
        let mut action = prev.action_name.clone();
        if let Some(res) = resolve_local(g, request)
            && !res.action_id.is_empty()
            && res.action_id != "act.key"
        {
            action = res.action_name.clone();
        }
        let eff = format!("{} {} on the {}", action, prev.concept_name, r.hint)
            .trim()
            .to_string();
        if resolve_local(g, &eff).is_some() {
            return Some(eff);
        }
    }
    // "use firefox instead": the previous action with the new thing.
    if request.to_lowercase().contains("instead") {
        let mut target = request.to_lowercase();
        for w in ["instead", "use", "please", "now"] {
            target = target.replace(w, " ");
        }
        let target = target.split_whitespace().collect::<Vec<_>>().join(" ");
        let target = target
            .trim_matches(|c| matches!(c, ',' | '.' | '!'))
            .to_string();
        if !target.is_empty() && !prev.action_name.is_empty() {
            let eff = format!("{} {target}", prev.action_name);
            if resolve_local(g, &eff).is_some() {
                return Some(eff);
            }
        }
    }
    None
}

/// `CorrectionRest` reads a message that corrects the previous request ("i mean
/// go to /home/root", "I said open the Downloads folder", "no, /root/ctx"): the
/// rest of the message is what the user meant, to be done instead of the
/// previous request (the previous place or subject is replaced, never kept
/// alongside). `None` when the message is not a correction, or names nothing
/// after the correction words ("no", "i mean", "sorry").
pub fn correction_rest(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let m = RE_CORRECTION_PREFIX.find(t)?;
    let rest = t[m.end()..].trim();
    let rest = rest.trim_start_matches([' ', ',', ';', ':', '.', '-', '–', '—']);
    if rest.is_empty() {
        return None;
    }
    Some(rest.to_string())
}

/// `CompleteCorrection` reads a correction given with feedback ("no, the left
/// one", "the right window") as the previous request done differently.
pub fn complete_correction(g: &Graph, correction: &str, previous: &str) -> Option<String> {
    let correction = correction.trim();
    if correction.is_empty() {
        return None;
    }
    if !leading_action_word(correction).is_empty() && resolve_local(g, correction).is_some() {
        return Some(correction.to_string());
    }
    // A correction of what was clicked on a page ("no, at the sha512 one", "I
    // mean the second link"): the previous request named a page element (a
    // link, a button, a page) and the correction names it by other words. The
    // same kind of element is clicked again, matched by the correction's words
    // ("click on the link sha512") — the page context of the previous task is
    // kept, never "digit 1 button".
    let prev_clause = {
        let cs = clauses(previous);
        match cs.last() {
            Some(c) => c.trim().to_string(),
            None => previous.trim().to_string(),
        }
    };
    let kind = page_element_kind_word(&prev_clause);
    if !kind.is_empty() {
        let mut verb = leading_action_word(&prev_clause);
        if verb.is_empty() {
            verb = "click".to_string();
        }
        let sel = page_correction_words(correction);
        if !sel.is_empty() {
            let eff = format!("{verb} on the {kind} {sel}").trim().to_string();
            if resolve_local(g, &eff).is_some() {
                return Some(eff);
            }
        }
    }
    let prev = previous_request_of(g, previous);
    let mut action = prev.action_name.clone();
    if action.is_empty() {
        action = first_action_word(correction);
    }
    if action.is_empty() {
        return None;
    }
    let low = correction.to_lowercase();
    let side = if low.contains("left") {
        "left"
    } else if low.contains("right") {
        "right"
    } else if low.contains("top") {
        "top"
    } else if low.contains("bottom") {
        "bottom"
    } else if low.contains("middle") || low.contains("center") {
        "center"
    } else {
        ""
    };
    let mut concept = prev.concept_name.clone();
    if let Some(res) = resolve_local(g, correction)
        && !res.concept_name.is_empty()
        && res.concept_name != "display"
        && res.concept_name != "desktop"
    {
        concept = res.concept_name.clone();
    }
    if !concept.is_empty() {
        let mut eff = format!("{action} {concept}").trim().to_string();
        if !side.is_empty() {
            eff.push_str(&format!(" on the {side}"));
        }
        if resolve_local(g, &eff).is_some() {
            return Some(eff);
        }
    }
    let eff = format!("{action} {correction}").trim().to_string();
    if resolve_local(g, &eff).is_some() {
        return Some(eff);
    }
    None
}

/// `completeAssistWith` is `complete_assist` with memory: a user assist that
/// names a thing remembered from an earlier task ("close the folder I
/// created") or the other side ("no, the left one") is understood as well.
pub fn complete_assist_with(
    g: &Graph,
    mem: &ConceptMemory,
    msg: &str,
    context_of: &str,
    current: &str,
) -> Option<String> {
    // "no, the left one" during a task: the correction is the task done
    // differently ("close the left window").
    if let Some(fb) = parse_feedback(msg)
        && !fb.correction.is_empty()
    {
        if let Some(eff) = complete_correction(g, &fb.correction, current) {
            return Some(eff);
        }
        if let Some(eff) = complete_correction(g, &fb.correction, context_of) {
            return Some(eff);
        }
    }
    let (subject, where_) = assist_subject(g, context_of, current);
    if !subject.is_empty() {
        if let Some(eff) = complete_with(g, msg, &subject, &where_) {
            return Some(eff);
        }
        if let Some(eff) = complete_followup_with(g, mem, msg, current) {
            return Some(eff);
        }
        if let Some(eff) = complete_followup_with(g, mem, msg, context_of) {
            return Some(eff);
        }
    }
    complete_followup_with(g, mem, msg, current)
}

/// `oppositeSide` names the side across from a side ("left" → "right",
/// "top-left" → "bottom-right"); "" for a place with no across.
pub fn opposite_side(where_: &str) -> &'static str {
    match where_.trim().to_lowercase().as_str() {
        "left" => "right",
        "right" => "left",
        "top" => "bottom",
        "bottom" => "top",
        "top-left" => "bottom-right",
        "top-right" => "bottom-left",
        "bottom-left" => "top-right",
        "bottom-right" => "top-left",
        _ => "",
    }
}

/// `rememberedThing` returns the name of the thing the user last created,
/// opened or found — from the session facts, then from the semantic memory of
/// names.
pub fn remembered_thing(mem: &ConceptMemory, verb: &str, concept_id: &str) -> String {
    let verb = verb.trim().to_lowercase();
    let key = match verb.as_str() {
        "created" | "create" | "made" | "make" => "last.created",
        "opened" | "open" => "last.opened",
        "found" | "find" | "searched" | "search" => "last.found",
        _ => "",
    };
    if !key.is_empty()
        && let Some(f) = mem.get_fact(key)
    {
        if let Some(s) = f.value.as_str()
            && !s.trim().is_empty()
        {
            return s.to_string();
        }
        if let Some(list) = f.value.as_array()
            && let Some(first) = list.first().and_then(|v| v.as_str())
            && !first.trim().is_empty()
        {
            return first.to_string();
        }
    }
    for pass in [true, false] {
        for el in mem.elements_of_kind(ELEM_VALUE) {
            if pass
                && !concept_id.is_empty()
                && !el.concept_id.is_empty()
                && el.concept_id != concept_id
            {
                continue;
            }
            if !verb.is_empty() {
                let mut hit = false;
                for e in &el.evidence {
                    let le = e.to_lowercase();
                    for form in verb_forms(&verb) {
                        if le.contains(&form) {
                            hit = true;
                            break;
                        }
                    }
                    if hit {
                        break;
                    }
                }
                if !hit {
                    continue;
                }
            }
            if !el.text.trim().is_empty() {
                return el.text.clone();
            }
        }
    }
    String::new()
}

/// `replaceFirstFold` replaces the first occurrence of old in s regardless of
/// case (the reference in the request rarely matches the canonical case).
pub fn replace_first_fold(s: &str, old: &str, replacement: &str) -> String {
    if old.is_empty() {
        return s.to_string();
    }
    let ls = s.to_lowercase();
    let lo = old.to_lowercase();
    if let Some(i) = ls.find(&lo)
        && i + old.len() <= s.len()
    {
        return format!("{}{}{}", &s[..i], replacement, &s[i + old.len()..]);
    }
    s.replacen(old, replacement, 1)
}

/// `nounOfReference` returns the noun phrase a reference names ("the folder"
/// for "the folder I created"), so a remembered name can be said with it.
pub fn noun_of_reference(r: &SemReference, g: Option<&Graph>) -> String {
    for w in WORD_SPLIT.find_iter(&r.text.to_lowercase()) {
        let w = w.as_str();
        match w {
            "the" | "a" | "an" | "that" | "this" | "i" | "you" | "we" | "just" | "created"
            | "opened" | "found" | "closed" | "minimized" | "maximized" | "moved" | "typed"
            | "searched" | "used" | "named" | "called" | "selected" | "one" | "other" | "first"
            | "second" | "third" | "fourth" | "fifth" | "last" | "next" | "previous" => continue,
            _ => {}
        }
        if let Some(g) = g
            && !concept_for_noun(g, w).is_empty()
        {
            return w.to_string();
        }
        return w.to_string();
    }
    String::new()
}

/// `verbForms` lists the forms a past-tense verb may take in evidence
/// ("created" → "created", "create").
pub fn verb_forms(verb: &str) -> Vec<String> {
    let verb = verb.trim().to_lowercase();
    match verb.as_str() {
        "found" => return vec!["found".into(), "find".into()],
        "made" => return vec!["made".into(), "make".into(), "create".into()],
        _ => {}
    }
    let mut out = vec![verb.clone()];
    if verb.ends_with("ied") {
        out.push(format!("{}y", verb.trim_end_matches("ied")));
    } else if verb.ends_with("ed") {
        let stem = verb.trim_end_matches("ed").to_string();
        out.push(stem.clone());
        out.push(format!("{stem}e"));
    } else if verb.ends_with('d') {
        out.push(verb.trim_end_matches('d').to_string());
    }
    out
}

/// `pageElementKindWord` names the kind of page element a request names
/// ("link", "button"), or "" when it names none. A page named by its content
/// ("the download page") is a link to that page.
pub fn page_element_kind_word(text: &str) -> String {
    let toks = tokenize(&text.to_lowercase());
    for w in &toks {
        match w.as_str() {
            "link" | "links" | "hyperlink" => return "link".to_string(),
            "button" | "buttons" | "btn" => return "button".to_string(),
            _ => {}
        }
    }
    for w in &toks {
        if matches!(w.as_str(), "page" | "pages" | "webpage" | "webpages") {
            return "link".to_string();
        }
    }
    String::new()
}

/// `pageCorrectionWords` are the content words of a correction that names the
/// thing to act on instead ("at the sha512 one" → "sha512", "checksum sha512
/// link" → "checksum sha512"): filler, action and element-kind words dropped.
pub fn page_correction_words(text: &str) -> String {
    let actions = action_words();
    let mut out: Vec<String> = Vec::new();
    for w in tokenize(&text.to_lowercase()) {
        if is_page_filler(&w) || actions.contains(&w) || page_word(&w) {
            continue;
        }
        match w.as_str() {
            "link" | "links" | "button" | "buttons" | "btn" | "hyperlink" => continue,
            _ => {}
        }
        out.push(w);
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration;

    use serde_json::Value;

    /// Calculations: "then add 6 to the result" continues the last one
    /// (Go: TestCalcFollowupFromResult).
    #[test]
    fn calc_followup_from_result() {
        let g = seed_graph();
        let m = ConceptMemory::new();
        m.set_fact(
            "last.calc",
            "calc.series",
            Value::String("12".into()),
            0.95,
            "action",
            Duration::from_secs(3600),
        );
        let cases = [
            ("then add 6 to the result", "compute 12 + 6"),
            ("add 6 to the result", "compute 12 + 6"),
            ("subtract 2 from the result", "compute 12 - 2"),
            ("multiply the result by 3", "compute 12 * 3"),
            ("divide the result by 4", "compute 12 / 4"),
        ];
        for (text, want) in cases {
            let got = complete_followup_with(&g, &m, text, "compute 144 divided by 12");
            assert_eq!(got.as_deref(), Some(want), "follow-up {text:?}");
        }
        // Without a remembered calculation it is not a calculation follow-up.
        let m2 = ConceptMemory::new();
        assert!(
            complete_followup_with(&g, &m2, "then add 6 to the result", "open the calculator")
                .is_none(),
            "follow-up with no calculation must not be completed"
        );
    }

    /// "do the same for X" carries the previous step over to X
    /// (Go: TestDoTheSameForFollowup).
    #[test]
    fn do_the_same_for_followup() {
        let g = seed_graph();
        let m = ConceptMemory::new();
        let eff = complete_followup_with(
            &g,
            &m,
            "do the same for the file manager",
            "open a terminal",
        )
        .expect("do the same for the file manager after open a terminal");
        assert!(
            eff.contains("file manager") && eff.starts_with("open"),
            "do the same for the file manager after open a terminal = {eff:?}"
        );
    }

    /// Corrections: the words after the correction prefix are what was meant.
    #[test]
    fn correction_rest_after_the_prefix() {
        for (text, want) in [
            ("i mean go to /home/root", Some("go to /home/root")),
            (
                "I said open the Downloads folder",
                Some("open the Downloads folder"),
            ),
            ("no, /root/ctx", Some("/root/ctx")),
            ("actually the right one", Some("the right one")),
            ("sorry, make it bigger", Some("make it bigger")),
            ("no", None),
            ("i mean", None),
            ("open the terminal", None),
        ] {
            assert_eq!(
                correction_rest(text).as_deref(),
                want,
                "correctionRest({text:?})"
            );
        }
    }

    /// A side's across.
    #[test]
    fn opposite_sides() {
        assert_eq!(opposite_side("left"), "right");
        assert_eq!(opposite_side("right"), "left");
        assert_eq!(opposite_side("top-left"), "bottom-right");
        assert_eq!(opposite_side("bottom-right"), "top-left");
        assert_eq!(opposite_side("center"), "");
    }

    /// Bare operations continued from the result ("divide by 4", "add 6").
    #[test]
    fn calc_bare_operations() {
        assert_eq!(
            calc_bare_operation("divide by 4"),
            Some(('/', "4".to_string()))
        );
        assert_eq!(
            calc_bare_operation("multiply by 3"),
            Some(('*', "3".to_string()))
        );
        assert_eq!(calc_bare_operation("add 6"), Some(('+', "6".to_string())));
        assert_eq!(
            calc_bare_operation("subtract 1"),
            Some(('-', "1".to_string()))
        );
        assert_eq!(calc_bare_operation("times 3"), Some(('*', "3".to_string())));
        assert_eq!(calc_bare_operation("minus 5"), Some(('-', "5".to_string())));
        assert_eq!(calc_bare_operation("open terminal"), None);
    }
}

#[cfg(test)]
mod r3an_followup_tests {
    use super::*;

    /// A request that names its own file ("rename report.txt to summary.txt",
    /// "delete notes.md", "move summary.txt to archive") is self-contained:
    /// the follow-up completion must not append the previous request's
    /// subject.
    ///
    /// Go: `TestR3anFollowupKeepsOwnFileName` (r3an_fixes_test.go).
    #[test]
    fn test_r3an_followup_keeps_own_file_name() {
        let g = seed_graph();
        for (req, prev) in [
            (
                "rename report.txt to summary.txt",
                "create a new folder called invoices",
            ),
            (
                "rename invoices to bills",
                "rename report.txt to summary.txt",
            ),
            ("delete notes.md", "move summary.txt to archive"),
            ("delete budget.csv to trash", "delete notes.md"),
            ("move summary.txt to archive", "copy notes.md to archive"),
            (
                "copy notes.md to archive",
                "create a new folder called invoices",
            ),
            (
                "change the permissions of script.sh to executable",
                "find all .txt files in /root/docs",
            ),
        ] {
            let got = complete_followup(&g, req, prev);
            let unchanged = got.as_deref() == Some(req) || got.is_none();
            // Go: ok false and eff == req (or ok true with eff == req: both mean unchanged)
            assert!(
                unchanged,
                "CompleteFollowup({req:?} after {prev:?}) = {got:?}, want the request unchanged"
            );
            if let Some(eff) = &got {
                assert_eq!(
                    eff, req,
                    "CompleteFollowup({req:?} after {prev:?}) changed the request"
                );
            }
        }
        // A subject-less follow-up still takes the previous subject.
        match complete_followup(&g, "maximize", "open a calculator") {
            Some(eff) if eff.contains("calculator") => {}
            other => panic!(
                "CompleteFollowup(maximize after open a calculator) = {other:?}, want the calculator maximized"
            ),
        }
    }
}

#[cfg(test)]
mod r4a_correction_tests {
    use super::*;
    use crate::test_support::*;

    fn browser_ctx(site: &str) -> ResolveContext {
        ResolveContext {
            site: site.to_string(),
            on_screen: Some(std::sync::Arc::new(|id: &str| {
                id == "desktop.web-browser"
                    || id == "web.page"
                    || id == "browser.viewport"
                    || id == "browser.tab"
            })),
            ..Default::default()
        }
    }

    /// The corrections after "click on checksum link, sha512 one" keep the
    /// page context of the previous request: "no, at the sha512 one" and
    /// "I mean checksum sha512 link" click the sha512 link, never the "digit
    /// 1 button".
    ///
    /// Go: `TestR4aChecksumCorrections` (r4a_fixes_test.go).
    #[test]
    fn test_r4a_checksum_corrections() {
        let g = seed_graph();
        let prev = "click on checksum link, sha512 one";
        let ctx = browser_ctx("download.freebsd.org");
        for (correction, eff_want) in [
            ("at the sha512 one", "click on the link sha512"),
            ("checksum sha512 link", "click on the link checksum sha512"),
        ] {
            let Some(eff) = complete_correction(&g, correction, prev) else {
                panic!("CompleteCorrection({correction:?}) found nothing");
            };
            assert_eq!(
                eff, eff_want,
                "CompleteCorrection({correction:?}) = {eff:?}, want {eff_want:?}"
            );
            match resolve_local_ctx(&g, &eff, &ctx) {
                Some(res) if res.concept_id == "web.page.link" && res.action_id == "act.click" => {
                    let sel = param_str(&res, "select");
                    assert!(
                        sel == "sha512" || sel == "checksum sha512",
                        "{eff:?} select = {sel:?}, want sha512"
                    );
                }
                other => panic!("{eff:?} -> {other:?}, want web.page.link/act.click"),
            }
        }
        // The correction text as a request in the page's context is a page link.
        match resolve_local_ctx(&g, "checksum sha512 link", &ctx) {
            Some(res) if res.concept_id == "web.page.link" => {}
            other => panic!("checksum sha512 link -> {other:?}, want web.page.link"),
        }
    }
}

/// Go: followup_memory_test.go — follow-ups with the other side, a remembered
/// name, "do the same for", "use X instead", corrections and the assist.
#[cfg(test)]
mod followup_memory_tests {
    use super::*;
    use serde_json::Value;

    use std::time::Duration;

    fn empty_mem() -> ConceptMemory {
        ConceptMemory::new()
    }

    /// `complete_followup_with` "the other one" (Go: TestCompleteFollowupWithOtherSide).
    #[test]
    fn complete_followup_with_other_side() {
        let g = seed_graph();
        for req in ["close the other one", "close the other window"] {
            let eff = complete_followup_with(&g, &empty_mem(), req, "close the left window")
                .unwrap_or_else(|| panic!("{req:?}: no follow-up resolved"));
            assert!(
                eff.contains("window") && eff.contains("right"),
                "{req:?} -> {eff:?}, want the window on the other side"
            );
            let res = resolve_local_ctx(&g, &eff, &ResolveContext::default())
                .unwrap_or_else(|| panic!("{req:?} -> {eff:?} does not resolve"));
            assert_eq!(res.action_id, "act.close", "{req:?} resolved as {res:?}");
            assert_eq!(
                res.params.get("where").and_then(|v| v.as_str()),
                Some("right"),
                "{req:?} where"
            );
        }
        // Without the previous side there is nothing to take the other of.
        assert!(
            complete_followup_with(
                &g,
                &empty_mem(),
                "close the other window",
                "close the window"
            )
            .is_none(),
            "'the other one' resolved without knowing which one was meant"
        );
    }

    /// "the one on the left" (Go: TestCompleteFollowupWithDefiniteSide).
    #[test]
    fn complete_followup_with_definite_side() {
        let g = seed_graph();
        let eff = complete_followup_with(
            &g,
            &empty_mem(),
            "maximize the one on the left",
            "close the window",
        )
        .expect("no follow-up resolved");
        assert!(
            eff.contains("maximize") && eff.contains("window") && eff.contains("left"),
            "effective request = {eff:?}"
        );
        let res = resolve_local_ctx(&g, &eff, &ResolveContext::default()).expect("resolves");
        assert_eq!(
            (
                res.action_id.as_str(),
                res.params.get("where").and_then(|v| v.as_str())
            ),
            ("act.maximize", Some("left")),
            "resolved = {res:?}"
        );
    }

    /// "the folder I created" (Go: TestCompleteFollowupWithMemoryRef).
    #[test]
    fn complete_followup_with_memory_ref() {
        let g = seed_graph();
        let mem = ConceptMemory::new();
        mem.set_fact(
            "last.created",
            "folder",
            Value::String("My_Project-1".into()),
            0.95,
            "action",
            Duration::ZERO,
        );
        for req in ["close the folder I created", "open the folder I created"] {
            let eff = complete_followup_with(&g, &mem, req, "create a folder named My_Project-1")
                .unwrap_or_else(|| panic!("{req:?}: no follow-up resolved"));
            assert!(
                eff.contains("My_Project-1"),
                "{req:?} -> {eff:?}, want the remembered name"
            );
            assert!(
                resolve_local_ctx(&g, &eff, &ResolveContext::default()).is_some(),
                "{req:?} -> {eff:?} does not resolve"
            );
        }
        // Without the fact the reference cannot be completed (no guessing).
        assert!(
            complete_followup_with(
                &g,
                &empty_mem(),
                "close the folder I created",
                "create a folder"
            )
            .is_none(),
            "completed a reference with nothing remembered"
        );
    }

    /// "do the same for X" and "use X instead"
    /// (Go: TestCompleteFollowupWithSameForAndInstead).
    #[test]
    fn complete_followup_with_same_for_and_instead() {
        let g = seed_graph();
        let eff = complete_followup_with(
            &g,
            &empty_mem(),
            "do the same for firefox",
            "close the terminal",
        )
        .expect("same-for not completed");
        let res = resolve_local_ctx(&g, &eff, &ResolveContext::default()).expect("resolves");
        assert_eq!(
            (res.action_id.as_str(), res.concept_id.as_str()),
            ("act.close", "app.firefox"),
            "same-for -> {eff:?}"
        );
        let eff =
            complete_followup_with(&g, &empty_mem(), "use firefox instead", "open the terminal")
                .expect("instead not completed");
        let res = resolve_local_ctx(&g, &eff, &ResolveContext::default()).expect("resolves");
        assert_eq!(
            (res.action_id.as_str(), res.concept_id.as_str()),
            ("act.open", "app.firefox"),
            "instead -> {eff:?}"
        );
    }

    /// A correction with feedback (Go: TestCompleteCorrection).
    #[test]
    fn complete_correction_left_side() {
        let g = seed_graph();
        let eff = complete_correction(&g, "the left one", "close the right window")
            .expect("correction not completed");
        let res = resolve_local_ctx(&g, &eff, &ResolveContext::default()).expect("resolves");
        assert_eq!(
            res.action_id, "act.close",
            "correction -> {eff:?} -> {res:?}"
        );
        assert_eq!(
            res.params.get("where").and_then(|v| v.as_str()),
            Some("left"),
            "correction -> {eff:?}"
        );
        // A correction that names its own action is taken as it is.
        let eff = complete_correction(&g, "open firefox", "close the terminal")
            .expect("action correction");
        assert_eq!(eff, "open firefox", "action correction");
    }

    /// User assist with memory (Go: TestCompleteAssistWithMemory).
    #[test]
    fn complete_assist_with_memory_ref() {
        let g = seed_graph();
        let mem = ConceptMemory::new();
        mem.set_fact(
            "last.created",
            "folder",
            Value::String("My_Project-1".into()),
            0.95,
            "action",
            Duration::ZERO,
        );
        let eff = complete_assist_with(
            &g,
            &mem,
            "close the folder I created",
            "create a folder named My_Project-1",
            "create a folder named My_Project-1",
        )
        .expect("assist");
        assert!(eff.contains("My_Project-1"), "assist -> {eff:?}");
        // The plain pronoun assist still works as before.
        let eff = complete_assist_with(
            &g,
            &mem,
            "close it",
            "open the file manager",
            "open the file manager",
        )
        .expect("pronoun assist");
        assert!(
            eff.to_lowercase().contains("file manager"),
            "pronoun assist -> {eff:?}"
        );
    }

    /// The remembered name from the semantic memory
    /// (Go: TestRememberedThingFromSemanticMemory).
    #[test]
    fn remembered_thing_from_semantic_memory() {
        let mem = ConceptMemory::new();
        let now = chrono::Utc::now();
        mem.remember_element(SemanticElement {
            kind: ELEM_VALUE.into(),
            text: "Quarterly_Report".into(),
            concept_id: "desktop.file".into(),
            importance: 0.8,
            tier: TIER_LONG.into(),
            source: "action".into(),
            evidence: vec!["act.create name".into()],
            last_seen: now,
            first_seen: now,
            updated_at: now,
            ..Default::default()
        });
        assert_eq!(
            remembered_thing(&mem, "created", "desktop.file"),
            "Quarterly_Report"
        );
        assert_eq!(remembered_thing(&mem, "opened", ""), "");
    }

    /// "open a terminal, type ls": the second clause is done on the terminal
    /// opened before (Go: TestClauseContextForTypingAfterTerminal).
    #[test]
    fn clause_context_for_typing_after_terminal() {
        let g = seed_graph();
        let eff = complete_with(&g, "type ls", "terminal", "")
            .expect("type ls was not completed with the terminal");
        let res = resolve_local_ctx(&g, &eff, &ResolveContext::default()).expect("resolves");
        assert_eq!(
            res.action_id, "act.type",
            "type ls in context -> {eff:?} -> {res:?}"
        );
        assert_eq!(
            res.params.get("text").and_then(|v| v.as_str()),
            Some("ls"),
            "type ls in context -> {eff:?}"
        );
    }
}

#[cfg(test)]
mod browser_page_nav_followup_tests {
    use super::*;
    use crate::test_support::*;

    /// Follow-up completion keeps a click that names its own words ("click on
    /// About" after "go to freebsd.org") as written: the previous request's
    /// subject ("website") is not appended, and the words become the page
    /// link to click.
    ///
    /// Go: `TestClickOnNamedTextIsNotCompletedWithThePreviousSubject` (browser_page_nav_test.go).
    #[test]
    fn test_click_on_named_text_is_not_completed_with_the_previous_subject() {
        let g = seed_graph();
        if let Some(eff) = complete_followup(&g, "click on About", "go to freebsd.org") {
            panic!("click on About was completed as {eff:?}, want it kept as written");
        }
        match complete_followup(&g, "click on it", "go to freebsd.org") {
            Some(eff) if eff.contains("website") => {}
            other => panic!("click on it = {other:?}, want the previous subject appended"),
        }
        // The words still pick the page content, never a browser tab.
        let rc = ResolveContext {
            site: "freebsd.org".to_string(),
            on_screen: Some(std::sync::Arc::new(|id: &str| {
                matches!(
                    id,
                    "desktop.web-browser" | "browser.tab" | "browser.tab-bar" | "browser.chrome" | "web.page" | "web.site"
                )
            })),
            ..Default::default()
        };
        let res = resolve_local_ctx(&g, "click on About website", &rc).expect("click on About website");
        assert!(
            res.act_on == "web.page.link" && res.action_id == "act.click",
            "click on About website -> {res:?}, want act.click on web.page.link"
        );
        let sel = param_str(&res, "select");
        assert_eq!(sel.trim(), "about", "select = {sel:?}, want just the named words (about)");
    }
}

/// Go: `r4b_tab_fixes_test.go` — `TestR4bFollowupKeepsTabRequestsWhole`: a
/// tab request is a whole request of its own; the follow-up completion never
/// appends the previous subject to it (it used to turn "close new tabs" after
/// "close the new tab on the right" into "close new tabs on the right").
#[cfg(test)]
mod r4b_followup_tests {
    use super::*;

    #[test]
    fn r4b_followup_keeps_tab_requests_whole() {
        let g = seed_graph();
        for req in ["close new tabs", "close all new tabs", "open python tab"] {
            let out = complete_followup(&g, req, "close the new tab on the right");
            // Go: `ok || out != req` fails — the request comes back unchanged
            // and not completed (`None` in the port).
            assert!(
                out.is_none(),
                "CompleteFollowup({req:?}) = ({out:?}), want it unchanged"
            );
        }
    }
}

/// Go: `r3ah_fixes_test.go` — a bare operation continued from the last result
/// ("divide by 4") and "click it again" repeating the previous click.
#[cfg(test)]
mod r3ah_followup_tests {
    use super::*;

    use std::time::Duration;

    use serde_json::Value;

    /// "divide by 4" after a calculation continues from its result; with no
    /// result remembered it is not a calculation at all.
    ///
    /// Go: `TestCalcFollowupBareOperation` (r3ah_fixes_test.go).
    #[test]
    fn calc_followup_bare_operation() {
        let mem = ConceptMemory::new();
        mem.set_fact(
            "last.calc",
            "calc.series",
            Value::String("100".into()),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        for (input, want) in [
            ("divide by 4", "compute 100 / 4"),
            ("multiply by 3", "compute 100 * 3"),
            ("add 6", "compute 100 + 6"),
            ("subtract 1", "compute 100 - 1"),
            ("minus 5", "compute 100 - 5"),
            ("times 3", "compute 100 * 3"),
            ("then divide by 2", "compute 100 / 2"),
            ("Divide by 4.", "compute 100 / 4"),
        ] {
            let got = calc_followup(&mem, input);
            assert_eq!(got.as_deref(), Some(want), "calcFollowup({input:?})");
        }
        for input in [
            "divide by 4 then open the calculator",
            "clear the calculator",
            "add 6 to the file",
            "open divide by 4",
            "add",
        ] {
            if let Some(got) = calc_followup(&mem, input) {
                panic!("calcFollowup({input:?}) = {got:?}; want None");
            }
        }
        // Go also checks `calcFollowup(nil, "divide by 4")`: the Rust
        // signature takes `&ConceptMemory`, so the no-memory case is the
        // empty memory below.
        let empty = ConceptMemory::new();
        assert!(
            calc_followup(&empty, "divide by 4").is_none(),
            "a bare operation continued with no result remembered"
        );
        // The old forms still work.
        mem.set_fact(
            "last.calc",
            "calc.series",
            Value::String("12".into()),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        assert_eq!(
            calc_followup(&mem, "then add 6 to the result").as_deref(),
            Some("compute 12 + 6"),
            "calcFollowup(then add 6 to the result)"
        );
    }

    /// "click it again" after a taskbar-button click repeats that click: the
    /// thing clicked is the whole previous step ("click the calculator button
    /// on the panel"), not the generic word "button".
    ///
    /// Go: `TestClickItAgainRepeatsThePreviousClick` (r3ah_fixes_test.go).
    #[test]
    fn click_it_again_repeats_the_previous_click() {
        let g = seed_graph();
        let prev = "click the calculator button on the panel";
        for req in ["click it again", "click that again", "press it again"] {
            let eff = complete_followup(&g, req, prev);
            assert_eq!(
                eff.as_deref(),
                Some(prev),
                "CompleteFollowup({req:?}, {prev:?}) = {eff:?}; want the previous click once more"
            );
        }
        // A plain "again" still repeats the previous clause.
        assert_eq!(
            complete_followup(&g, "again", prev).as_deref(),
            Some(prev),
            "CompleteFollowup(again)"
        );
    }

    /// BUG 5: "tile them side by side" after "open a terminal and a file
    /// manager" tiles BOTH windows, not only the last one named.
    #[test]
    fn plural_pronoun_is_every_thing_the_previous_request_named() {
        let g = seed_graph();
        let eff = complete_followup(&g, "tile them side by side", "open a terminal and a file manager")
            .expect("tile them side by side completed");
        assert!(
            eff.contains("terminal") && eff.contains("file manager"),
            "effective = {eff:?}, want both windows"
        );
        let res = resolve_local_ctx(&g, &eff, &ResolveContext::default())
            .unwrap_or_else(|| panic!("{eff:?} does not resolve"));
        assert_eq!(res.action_id, "act.tile", "{eff:?} -> {res:?}");
        assert!(
            res.params.contains_key("left") && res.params.contains_key("right"),
            "{eff:?} -> {res:?}, want the left and right window named"
        );
        // A previous request naming one thing keeps the single subject.
        let eff = complete_followup(&g, "tile them side by side", "open the file manager")
            .expect("single subject completed");
        assert!(
            eff.contains("file manager") && !eff.contains("terminal"),
            "effective = {eff:?}"
        );
    }
}
