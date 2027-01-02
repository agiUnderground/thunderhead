//! Port of `backend/internal/execution-engine/concept-space/v1/compound.go`.
//!
//! Compound requests: conditions, created things and step verification. A
//! request can name several steps ("open a terminal, create a folder, then
//! list it"), a condition ("if the terminal is open, close it"), or refer back
//! to the thing a step just made ("create a file in it", "list it").

use crate::*;

use std::path::PathBuf;
use std::sync::{Arc, LazyLock, OnceLock};

use regex::Regex;

fn re_cond_prefix() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^\s*(if|when|whenever|unless)\s+(.+)$").expect("valid regex")
    })
}

/// Splits the rest of a conditional clause into the condition and the step to
/// do ("if the terminal is open, close it" / "... then close it").
fn re_cond_split() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(.+?)\s*(?:,\s*|\s+\bthen\b\s+)(.+)$").expect("valid regex")
    })
}

/// Finds a condition at the end of a clause ("close the terminal if it is
/// open").
fn re_cond_suffix() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(.+?)\s+\b(if|when|whenever|unless)\s+(.+)$").expect("valid regex")
    })
}

/// Reads a state of a program or window: "no terminal is open", "the terminal
/// is not open", "it is open", "the file manager is closed".
fn re_cond_state() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^(?:there\s+(?:is|are)\s+)?(?:(no|not|any)\s+)?(?:a\s+|an\s+|the\s+|my\s+|your\s+)?(.+?)\s+(?:(?:is|are)\s+)?(not\s+|isn'?t\s+|aren'?t\s+)?(?:already\s+)?(open|opened|closed|running|started|there|present|on\s+(?:the\s+)?screen|visible|active|up)\s*[.!]?$")
            .expect("valid regex")
    })
}

/// Reads the state a condition names: the phrase naming the thing, whether it
/// is expected to be open, and whether the phrase is a state at all.
pub fn cond_state_of(cond: &str) -> (String, bool, bool) {
    let m = match re_cond_state().captures(cond.trim()) {
        Some(m) => m,
        None => return (String::new(), false, false),
    };
    let g1 = m.get(1).map(|x| x.as_str().trim()).unwrap_or("");
    let g3 = m.get(3).map(|x| x.as_str().trim()).unwrap_or("");
    let neg = !g1.is_empty() || !g3.is_empty();
    let state = m
        .get(4)
        .map(|x| x.as_str().trim().to_lowercase())
        .unwrap_or_default();
    let open_state = state != "closed";
    let subject = m
        .get(2)
        .map(|x| x.as_str().trim().to_string())
        .unwrap_or_default();
    (subject, open_state != neg, true)
}

/// Reports whether a clause is only a condition ("if the terminal is open")
/// and carries no step of its own: the clause splitter joins it with the
/// clause after it.
pub fn lone_condition(text: &str) -> bool {
    let m = match re_cond_prefix().captures(text) {
        Some(m) => m,
        None => return false,
    };
    let rest = m.get(2).map(|x| x.as_str().trim()).unwrap_or("");
    if re_cond_split().is_match(rest) {
        return false;
    }
    cond_state_of(rest).2
}

/// Reads a conditional clause into the step to do and the condition that
/// decides whether to do it. Returns `(action, cond, negate, ok)`; ok is false
/// when the clause is not a condition about a program or window being open or
/// closed.
pub fn split_conditional_clause(text: &str) -> (String, String, bool, bool) {
    let t = text.trim();
    if let Some(m) = re_cond_prefix().captures(t) {
        let negate = m
            .get(1)
            .map(|x| x.as_str().eq_ignore_ascii_case("unless"))
            .unwrap_or(false);
        let rest = m.get(2).map(|x| x.as_str().trim()).unwrap_or("");
        let sm = match re_cond_split().captures(rest) {
            Some(sm) => sm,
            None => return (String::new(), String::new(), false, false),
        };
        let cond = sm
            .get(1)
            .map(|x| x.as_str().trim().to_string())
            .unwrap_or_default();
        let action = sm
            .get(2)
            .map(|x| x.as_str().trim().to_string())
            .unwrap_or_default();
        if !cond_state_of(&cond).2 {
            return (String::new(), String::new(), false, false);
        }
        if action.is_empty() {
            return (String::new(), String::new(), false, false);
        }
        return (action, cond, negate, true);
    }
    if let Some(m) = re_cond_suffix().captures(t) {
        let action = m
            .get(1)
            .map(|x| x.as_str().trim().to_string())
            .unwrap_or_default();
        let cond = m
            .get(3)
            .map(|x| x.as_str().trim().to_string())
            .unwrap_or_default();
        let negate = m
            .get(2)
            .map(|x| x.as_str().eq_ignore_ascii_case("unless"))
            .unwrap_or(false);
        if action.is_empty() {
            return (String::new(), String::new(), false, false);
        }
        if !cond_state_of(&cond).2 {
            return (String::new(), String::new(), false, false);
        }
        return (action, cond, negate, true);
    }
    (String::new(), String::new(), false, false)
}

/// Reads a conditional clause as the step it guards, on the thing the
/// condition names: "if the terminal is open, close it" → "close terminal".
/// Non-conditional text is returned as it is.
pub fn conditional_action_text(g: &Graph, text: &str) -> String {
    let (action, cond, _, ok) = split_conditional_clause(text);
    if !ok {
        return text.to_string();
    }
    let (subj, _, good) = cond_state_of(&cond);
    if good && !is_pronoun_word(&subj) {
        let (cid, cname) = window_concept_in_text(g, &subj);
        if !cid.is_empty() && has_bare_pronoun(&action) {
            return replace_pronoun(&action, &cname);
        }
    }
    action
}

/// Reports whether a clause is a conditional request.
pub fn conditional_clause(clause: &str) -> bool {
    split_conditional_clause(clause).3
}

/// Reports whether any clause of a request is conditional.
pub fn has_conditional_clause(clauses: &[String]) -> bool {
    clauses.iter().any(|c| conditional_clause(c))
}

/// Reports whether a concept is a program or a window: the kind of thing a
/// condition asks about ("is the terminal open?").
pub fn is_window_program(g: Option<&Graph>, id: &str) -> bool {
    let g = match g {
        Some(g) if !id.is_empty() => g,
        _ => return false,
    };
    if id == C_WINDOW || id == "window" || id == "desktop.window" {
        return true;
    }
    if g.is_a(id, "desktop.window") {
        return true;
    }
    g.is_a(id, "program") || g.has_part_to(id, "program")
}

/// Finds the program or window a phrase names ("the terminal", "file
/// manager", "text editor") by its name or aliases. Returns `(id, name)`.
pub fn window_concept_in_text(g: &Graph, text: &str) -> (String, String) {
    let idx = alias_index(g);
    static WORD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z0-9]+(?:\+[a-z0-9]+)*").expect("valid word regex"));
    let re = &*WORD_RE;
    let words: Vec<String> = re
        .find_iter(&text.to_lowercase())
        .map(|m| m.as_str().to_string())
        .collect();
    let mut best_len = 0usize;
    let mut id = String::new();
    for n in (1..=3).rev() {
        if words.len() < n {
            continue;
        }
        for i in 0..=words.len() - n {
            let phrase = words[i..i + n].join(" ");
            let cid = match idx.get(&phrase) {
                Some(c) if is_window_program(Some(g), c) => c,
                _ => continue,
            };
            if n > best_len {
                best_len = n;
                id = cid.clone();
            }
        }
    }
    let mut name = String::new();
    if !id.is_empty() {
        if let Some(c) = g.get(&id) {
            name = c.name.clone();
        }
    }
    (id, name)
}

/// Reads the window manager's application windows from the session (the same
/// list the engine acts from).
pub fn app_windows_now(ctx: &Ctx, deps: Option<&RunnerDeps>) -> Vec<X11Window> {
    let deps = match deps {
        Some(d) => d,
        None => return Vec::new(),
    };
    let windows = match &deps.windows {
        Some(f) => f,
        None => return Vec::new(),
    };
    let wj = match windows(ctx) {
        Ok(s) if !s.is_empty() => s,
        _ => return Vec::new(),
    };
    let obs = Observation::new_shared(0, None, None);
    obs.set_windows(wj);
    x11_windows_of(&obs)
}

/// Counts the open windows of a program now.
pub fn open_window_count(s: &Arc<Space>, ws: &[X11Window], concept_id: &str) -> i32 {
    let rr = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        ..Default::default()
    });
    let mut n = 0;
    for w in ws {
        if !w.app() || w.minimized || w.width <= 0 || w.height <= 0 {
            continue;
        }
        if concept_id == C_WINDOW || concept_id == "window" || concept_id == "desktop.window" {
            n += 1;
            continue;
        }
        if rr.window_names_program(w, concept_id) {
            n += 1;
        }
    }
    n
}

/// Decides a condition against the screen now: whether the program it names
/// has a window open. Returns `(holds, subjectName, why, ok)`.
pub fn condition_holds_now(
    ctx: &Ctx,
    s: &Arc<Space>,
    deps: Option<&RunnerDeps>,
    cond: &str,
    negate: bool,
    action: &str,
) -> (bool, String, String, bool) {
    let (subj_phrase, mut want_open, good) = cond_state_of(cond);
    if !good {
        return (false, String::new(), String::new(), false);
    }
    if negate {
        want_open = !want_open;
    }
    // A pronoun in the condition takes its thing from the step; otherwise the
    // phrase names it.
    let (mut cid, mut name) = window_concept_in_text(s.graph(), &subj_phrase);
    if cid.is_empty() || is_pronoun_word(&subj_phrase) {
        let (c2, n2) = window_concept_in_text(s.graph(), action);
        cid = c2;
        name = n2;
    }
    if cid.is_empty() {
        return (false, String::new(), String::new(), false);
    }
    let ws = app_windows_now(ctx, deps);
    let n = open_window_count(s, &ws, &cid);
    let is_open = n > 0;
    let holds = is_open == want_open;
    let why = if is_open {
        format!("the {} is open ({} window(s))", name, n)
    } else {
        format!("the {} is not open", name)
    };
    (holds, name, why, true)
}

/// Reports whether a phrase is only a pronoun ("it", "them").
pub fn is_pronoun_word(phrase: &str) -> bool {
    matches!(
        phrase.trim().to_lowercase().as_str(),
        "" | "it" | "them" | "that" | "this" | "one" | "him" | "her"
    )
}

/// A file or folder a step of the chain just made: the next step can refer to
/// it with "it" ("create a file in it", "list it").
#[derive(Clone, Debug, Default)]
pub struct CreatedThing {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
}

/// Reads what a finished create step made, from the resolution (its name and
/// folder) and what the step remembered. It checks the thing is really on
/// disk before trusting the path.
pub fn created_thing_from(s: Option<&Space>, res: Option<&Resolution>) -> Option<CreatedThing> {
    let (s, res) = match (s, res) {
        (Some(s), Some(r)) if r.action_id == "act.create" => (s, r),
        _ => return None,
    };
    let name = clean_entry_name(
        res.params
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    );
    if name.is_empty() {
        return None;
    }
    let mut dir = res
        .params
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if dir.is_empty() {
        if let Some(f) = s.memory().get_fact("last.folder") {
            if let Some(p) = f.value.as_str() {
                dir = p.to_string();
            }
        }
    }
    if dir.is_empty() {
        return None;
    }
    let p = PathBuf::from(expand_path(&dir)).join(&name);
    let meta = std::fs::metadata(&p).ok()?;
    Some(CreatedThing {
        path: p.to_string_lossy().into_owned(),
        name,
        is_dir: meta.is_dir(),
    })
}

/// Reports whether a clause's verb acts on a window (closing, minimizing,
/// moving it): after "create a folder ... then close it", "it" is the last
/// window a step worked with, not the folder.
pub fn window_verb(clause: &str) -> bool {
    matches!(
        leading_action_word(&clause.to_lowercase()).as_str(),
        "close"
            | "minimize"
            | "maximize"
            | "restore"
            | "unmaximize"
            | "shade"
            | "move"
            | "resize"
            | "drag"
            | "switch"
            | "activate"
            | "focus"
            | "raise"
            | "lower"
            | "kill"
            | "quit"
    )
}

/// Picks what a bare pronoun in a clause stands for: the thing the chain just
/// made (its path), when the clause is about that thing, or the subject of
/// the step before.
pub fn pronoun_target(
    clause: &str,
    last: Option<&Resolution>,
    made: Option<&CreatedThing>,
) -> String {
    // A window verb ("close it") after a program step is about the program
    // the step before opened or acted on, never the folder it made.
    if window_verb(clause) {
        if let Some(l) = last {
            if is_window_program_ref(Some(l)) {
                return l.concept_name.clone();
            }
        }
    }
    if let Some(m) = made {
        return m.path.clone();
    }
    if let Some(l) = last {
        // A web search is about its topic, a program's website about the
        // program: "download it" after either is the program's download.
        return resolution_subject(None, Some(l));
    }
    String::new()
}

/// The plural pronouns a clause can point at something named earlier or in
/// the clause itself.
fn re_plural_pronoun() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(?:them|those|these)\b").expect("valid regex"))
}

/// Reports whether a clause with a plural pronoun names the plural thing that
/// pronoun refers to itself: "list files but arrange them in table" — "them"
/// is the files of that clause, not the terminal the step before was about.
pub fn clause_owns_pronoun_object(g: Option<&Graph>, clause: &str) -> bool {
    let g = match g {
        Some(g) => g,
        None => return false,
    };
    let low = clause.to_lowercase();
    if !re_plural_pronoun().is_match(&low) {
        return false;
    }
    let toks = tokenize(&low);
    let mut plural = false;
    for w in &toks {
        match w.as_str() {
            "them" | "those" | "these" | "this" => continue,
            _ => {}
        }
        if w.chars().count() > 3
            && w.ends_with('s')
            && !w.ends_with("ss")
            && !w.ends_with("us")
            && !w.ends_with("is")
        {
            plural = true;
            break;
        }
    }
    if !plural {
        return false;
    }
    let res = match resolve_local_ctx(g, clause, &ResolveContext::default()) {
        Some(r) => r,
        None => return false,
    };
    let c = match g.get(&res.concept_id) {
        Some(c) => c,
        None => return false,
    };
    let mut names: Vec<String> = vec![c.name.clone()];
    names.extend(c.aliases.clone());
    for a in names {
        for w in tokenize(&a) {
            if w.is_empty() {
                continue;
            }
            for t in &toks {
                if *t == w || *t == format!("{}s", w) || *t == format!("{}es", w) {
                    return true;
                }
            }
        }
    }
    false
}

/// Reports whether a resolution is about a window or a program (a desktop.*
/// or app.* concept).
pub fn is_window_program_ref(res: Option<&Resolution>) -> bool {
    let res = match res {
        Some(r) => r,
        None => return false,
    };
    let mut id = res.concept_id.as_str();
    if !res.act_on.is_empty() {
        id = res.act_on.as_str();
    }
    id.starts_with("desktop.") || id.starts_with("app.")
}

/// Reports whether a resolution is about a program other than the terminal:
/// after "open the file manager" the terminal is no longer the context the
/// next step acts in.
pub fn res_names_other_program(s: Option<&Space>, res: Option<&Resolution>) -> bool {
    let (s, res) = match (s, res) {
        (Some(s), Some(r)) => (s, r),
        _ => return false,
    };
    for id in [res.concept_id.as_str(), res.act_on.as_str()] {
        if id.is_empty() || is_terminal_concept(s.graph(), id) {
            continue;
        }
        if is_window_program(Some(s.graph()), id)
            && !s.graph().is_a(id, C_WINDOW)
            && id != C_WINDOW
            && id != "window"
            && id != "desktop.window"
        {
            return true;
        }
    }
    false
}

/// Checks that a create/delete step that named a folder and a name really
/// changed the file system as reported: a step that says "done" while the
/// file is missing stops the chain instead of letting later steps build on
/// it.
pub fn verify_step_on_disk(res: Option<&Resolution>) -> Option<anyhow::Error> {
    let res = res?;
    let name = clean_entry_name(
        res.params
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
    );
    let dir = res
        .params
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    match res.action_id.as_str() {
        "act.create" => {
            if name.is_empty() || dir.is_empty() {
                return None;
            }
            let target = PathBuf::from(expand_path(dir)).join(&name);
            if std::fs::symlink_metadata(&target).is_err() {
                return Some(anyhow::anyhow!(
                    "the step reported success but {} is not there",
                    target.display()
                ));
            }
        }
        "act.delete" => {
            if name.is_empty() || dir.is_empty() {
                return None;
            }
            let target = PathBuf::from(expand_path(dir)).join(&name);
            if std::fs::symlink_metadata(&target).is_ok() {
                return Some(anyhow::anyhow!(
                    "the step reported success but {} is still there",
                    target.display()
                ));
            }
        }
        _ => {}
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn conditional_states_and_clauses() {
        assert_eq!(
            cond_state_of("no terminal is open"),
            ("terminal".into(), false, true)
        );
        assert_eq!(
            cond_state_of("the terminal is not open"),
            ("terminal".into(), false, true)
        );
        assert_eq!(cond_state_of("it is open"), ("it".into(), true, true));
        assert_eq!(
            cond_state_of("the file manager is closed"),
            ("file manager".into(), false, true)
        );
        assert!(!cond_state_of("open the terminal").2);

        assert!(lone_condition("if the terminal is open"));
        assert!(!lone_condition("if the terminal is open, close it"));

        let (action, cond, negate, ok) =
            split_conditional_clause("if the terminal is open, close it");
        assert!(ok && !negate);
        assert_eq!(action, "close it");
        assert_eq!(cond, "the terminal is open");

        let (action, cond, negate, ok) =
            split_conditional_clause("close the terminal if it is open");
        assert!(ok && !negate);
        assert_eq!(action, "close the terminal");
        assert_eq!(cond, "it is open");

        let (_, _, negate, ok) = split_conditional_clause("unless the terminal is open, close it");
        assert!(ok && negate);

        assert!(!conditional_clause("open a terminal"));
        assert!(has_conditional_clause(&[
            "open a terminal".into(),
            "if it is open, close it".into()
        ]));
    }

    #[test]
    fn pronoun_words_and_window_verbs() {
        for w in ["", "it", "them", "that", "This", "one", "him", "her"] {
            assert!(is_pronoun_word(w), "{} is a pronoun", w);
        }
        assert!(!is_pronoun_word("terminal"));
        assert!(window_verb("close it"));
        assert!(window_verb("minimize the window"));
        assert!(!window_verb("list the files"));
    }

    #[test]
    fn window_concept_in_text_finds_programs() {
        let g = seed_graph();
        let (id, name) = window_concept_in_text(&g, "close the terminal window");
        // Go: the longest phrase that names a window concept wins — "terminal
        // window" (the window of a terminal, `terminal.window`) is in the alias
        // index (seed_common_desktop) and is a window, so it beats "terminal".
        assert_eq!(id, "terminal.window");
        assert!(!name.is_empty());
        let (id, _) = window_concept_in_text(&g, "open the file manager");
        assert!(!id.is_empty());
        let (id, _) = window_concept_in_text(&g, "hello world");
        assert!(id.is_empty());
    }

    #[test]
    fn verify_step_on_disk_checks_create_and_delete() {
        let dir = std::env::temp_dir().join(format!("th-compound-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.to_string_lossy().into_owned();
        let res = Resolution {
            action_id: "act.create".into(),
            params: [
                ("name".to_string(), Value::from("nope.txt")),
                ("path".to_string(), Value::from(path.clone())),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        assert!(
            verify_step_on_disk(Some(&res)).is_some(),
            "a missing created file is an error"
        );
        let f = dir.join("nope.txt");
        std::fs::write(&f, b"x").unwrap();
        assert!(verify_step_on_disk(Some(&res)).is_none());
        let del = Resolution {
            action_id: "act.delete".into(),
            ..res.clone()
        };
        assert!(
            verify_step_on_disk(Some(&del)).is_some(),
            "a file that is still there is an error"
        );
        std::fs::remove_file(&f).unwrap();
        assert!(verify_step_on_disk(Some(&del)).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The compound_test.go cases of the conditional clause splitter.
#[cfg(test)]
mod compound_tests {
    use super::*;
    use serde_json::Value;

    /// "if X, do Y", "unless X, do Y" and "do Y if X" split into the action and
    /// its condition (with the negation of "unless"); a bare condition or a
    /// non-condition sentence is not a conditional clause.
    ///
    /// Go: `TestSplitConditionalClause` (compound_test.go).
    #[test]
    fn split_conditional_clause_cases() {
        for (text, action, cond, negate, ok) in [
            (
                "if the terminal is open, close it",
                "close it",
                "the terminal is open",
                false,
                true,
            ),
            (
                "if no terminal is open, open one",
                "open one",
                "no terminal is open",
                false,
                true,
            ),
            (
                "if the terminal is not open, open it",
                "open it",
                "the terminal is not open",
                false,
                true,
            ),
            (
                "unless the terminal is open, open it",
                "open it",
                "the terminal is open",
                true,
                true,
            ),
            (
                "close the terminal if it is open",
                "close the terminal",
                "it is open",
                false,
                true,
            ),
            (
                "if the file manager is open, close it",
                "close it",
                "the file manager is open",
                false,
                true,
            ),
            ("if the terminal is open", "", "", false, false),
            ("open a terminal", "", "", false, false),
            ("if I am tired, close it", "", "", false, false),
        ] {
            let (act, c, neg, got_ok) = split_conditional_clause(text);
            assert!(
                got_ok == ok && act == action && c == cond && neg == negate,
                "splitConditionalClause({text:?}) = {act:?}, {c:?}, {neg}, {got_ok}; want {action:?}, {cond:?}, {negate}, {ok}"
            );
        }
    }

    /// The state a condition names: its subject and whether it is open.
    ///
    /// Go: `TestCondStateOf` (compound_test.go).
    #[test]
    fn cond_state_of_cases() {
        for (cond, subj, open, ok) in [
            ("the terminal is open", "terminal", true, true),
            ("no terminal is open", "terminal", false, true),
            ("the terminal is not open", "terminal", false, true),
            ("the terminal isn't open", "terminal", false, true),
            ("it is open", "it", true, true),
            ("the file manager is closed", "file manager", false, true),
            ("there is no terminal open", "terminal", false, true),
            ("the terminal is already open", "terminal", true, true),
            ("open the file manager", "", false, false),
        ] {
            let (s, o, got_ok) = cond_state_of(cond);
            assert!(
                s == subj && o == open && got_ok == ok,
                "condStateOf({cond:?}) = {s:?}, {o}, {got_ok}; want {subj:?}, {open}, {ok}"
            );
        }
    }
}

/// Go: compound_test.go — conditional steps, the semantic reading and the
/// file-manager window choice.
#[cfg(test)]
mod compound_runner_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;

    /// "if the terminal is open, close it" (Go: TestConditionalClosesTerminalOnlyWhenOpen).
    #[test]
    fn conditional_closes_terminal_only_when_open() {
        // Open: closes it.
        {
            let d = WdDesktop::new();
            let s = new_test_space();
            let (_id, act) = wd_terminal_running(&s, &d);
            let mut task = Task {
                id: "c-open".into(),
                message: "if the terminal is open, close it".into(),
                ..Default::default()
            };
            let rep = run_task(&s, &d, act, &mut task);
            assert_eq!(
                rep.status(),
                STATUS_COMPLETED,
                "status = {:?} ({:?})",
                rep.status(),
                rep.detail()
            );
            assert!(
                d.ids().is_empty(),
                "the terminal should be closed: windows = {:?}",
                d.ids()
            );
            assert!(
                rep.detail().contains("done") || rep.detail().contains("closed 1 window"),
                "detail = {:?}, want it to report the step done",
                rep.detail()
            );
        }
        // Closed: nothing is done, no error.
        {
            let d = WdDesktop::new();
            let s = new_test_space();
            let act: Arc<dyn Actuator> = WdTermActuator::new(d.clone());
            let mut task = Task {
                id: "c-closed".into(),
                message: "if the terminal is open, close it".into(),
                ..Default::default()
            };
            let rep = run_task(&s, &d, act, &mut task);
            assert_eq!(
                rep.status(),
                STATUS_COMPLETED,
                "status = {:?} ({:?})",
                rep.status(),
                rep.detail()
            );
            assert!(
                d.ids().is_empty(),
                "no terminal should have been opened: windows = {:?}",
                d.ids()
            );
            assert!(
                rep.detail().contains("not open"),
                "detail = {:?}, want it to say the terminal is not open",
                rep.detail()
            );
        }
    }

    /// "close the terminal if it is open" (Go: TestConditionalSuffixForm).
    #[test]
    fn conditional_suffix_form() {
        // Open: closes it.
        {
            let d = WdDesktop::new();
            let s = new_test_space();
            let (_id, act) = wd_terminal_running(&s, &d);
            let mut task = Task {
                id: "cs-open".into(),
                message: "close the terminal if it is open".into(),
                ..Default::default()
            };
            let rep = run_task(&s, &d, act, &mut task);
            assert!(
                rep.status() == STATUS_COMPLETED && d.ids().is_empty(),
                "status={:?} detail={:?} windows={:?}",
                rep.status(),
                rep.detail(),
                d.ids()
            );
        }
        // Closed: completes, says not open, does not open one.
        {
            let d = WdDesktop::new();
            let s = new_test_space();
            let act: Arc<dyn Actuator> = WdTermActuator::new(d.clone());
            let mut task = Task {
                id: "cs-closed".into(),
                message: "close the terminal if it is open".into(),
                ..Default::default()
            };
            let rep = run_task(&s, &d, act, &mut task);
            assert_eq!(
                rep.status(),
                STATUS_COMPLETED,
                "status = {:?} ({:?})",
                rep.status(),
                rep.detail()
            );
            assert!(
                d.ids().is_empty() && rep.detail().contains("not open"),
                "detail = {:?} windows = {:?}",
                rep.detail(),
                d.ids()
            );
        }
    }

    /// "if no terminal is open, open one" (Go: TestConditionalOpensTerminalOnlyWhenClosed).
    #[test]
    fn conditional_opens_terminal_only_when_closed() {
        // Closed: opens one.
        {
            let d = WdDesktop::new();
            let s = new_test_space();
            let act: Arc<dyn Actuator> = WdTermActuator::new(d.clone());
            let mut task = Task {
                id: "co-closed".into(),
                message: "if no terminal is open, open one".into(),
                ..Default::default()
            };
            let rep = run_task(&s, &d, act, &mut task);
            assert_eq!(
                rep.status(),
                STATUS_COMPLETED,
                "status = {:?} ({:?})",
                rep.status(),
                rep.detail()
            );
            assert!(
                !d.ids().is_empty(),
                "a terminal should have been opened: {:?}",
                rep.detail()
            );
        }
        // Open: leaves it be (still one terminal).
        {
            let d = WdDesktop::new();
            let s = new_test_space();
            let (_id, act) = wd_terminal_running(&s, &d);
            let mut task = Task {
                id: "co-open".into(),
                message: "if no terminal is open, open one".into(),
                ..Default::default()
            };
            let rep = run_task(&s, &d, act, &mut task);
            assert_eq!(
                rep.status(),
                STATUS_COMPLETED,
                "status = {:?} ({:?})",
                rep.status(),
                rep.detail()
            );
            assert_eq!(
                d.ids().len(),
                1,
                "windows = {:?}, want the one terminal untouched",
                d.ids()
            );
            assert!(
                rep.detail().contains("not done"),
                "detail = {:?}, want it to say the step was not done",
                rep.detail()
            );
        }
    }

    /// The semantic reading of a conditional clause is the step it guards
    /// (Go: TestConditionalSemanticsReadsTheGuardedStep).
    #[test]
    fn conditional_semantics_reads_the_guarded_step() {
        let g = seed_graph();
        for (text, action) in [
            ("if the terminal is open, close it", "act.close"),
            ("if no terminal is open, open one", "act.open"),
            ("close the terminal if it is open", "act.close"),
        ] {
            let f = parse_semantics(&g, text);
            let intent_action = f
                .intent
                .as_ref()
                .map(|i| i.action_id.clone())
                .unwrap_or_default();
            assert_eq!(
                intent_action, action,
                "{text:?}: intent = {:?}, want action {action}",
                f.intent
            );
            assert!(
                f.clauses.len() == 1
                    && f.clauses[0].intent.as_ref().map(|i| i.action_id.as_str()) == Some(action),
                "{text:?}: clause intent = {:?}, want action {action}",
                f.clauses
            );
            assert_eq!(f.clauses[0].kind, SEM_COMMAND, "{text:?}: clause kind");
            assert!(f.clauses[0].conditional, "{text:?}: clause conditional");
        }
    }

    /// With two file manager windows open, the active/topmost one is worked in
    /// (Go: TestFileManagerWindowPrefersActiveAndTopmost).
    #[test]
    fn file_manager_window_prefers_active_and_topmost() {
        let d = WdDesktop::new();
        let old = d.add(WdWin {
            id: 11,
            title: "root - Thunar".into(),
            class: "Thunar".into(),
            instance: "Thunar".into(),
            rect: Rect::new(100, 100, 1000, 800),
            stack_rank: 2,
            ..Default::default()
        });
        let cur = d.add(WdWin {
            id: 12,
            title: "projects - Thunar".into(),
            class: "Thunar".into(),
            instance: "thunar".into(),
            rect: Rect::new(100, 100, 800, 600),
            active: true,
            stack_rank: 3,
            ..Default::default()
        });
        let s = new_test_space();
        let d_cap = d.clone();
        let d_win = d.clone();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            no_sentinel: true,
            capture: Some(Arc::new(move |_ctx: &Ctx| Ok(d_cap.screen()))),
            windows: Some(Arc::new(move |_ctx: &Ctx| Ok(d_win.windows_json()))),
            ..Default::default()
        });
        let fm = r
            .file_manager_window(&Ctx::background())
            .expect("file manager window");
        assert_eq!(
            fm.id, cur,
            "fileManagerWindow = {fm:?}, want the active/topmost window {cur} (not {old})"
        );
    }
}

/// Go: `chain_test.go` — `TestChainReporterHoldsStatus`. (The chain reporter
/// lives in `runner/engine.rs`; the test sits with the clause/chain code
/// because the engine module's test block is owned by another porter.)
#[cfg(test)]
mod chain_reporter_tests {
    use super::*;
    use crate::test_support::*;

    /// The chain of tasks is reported as one task: the per-clause runners'
    /// status reports never reach the task, only the chain's own final report
    /// does.
    #[test]
    fn chain_reporter_holds_status() {
        let rep = FakeReporter::new();
        let chain = ChainReporter::new(Some(rep.clone()));
        Reporter::update_subtask(&chain, "t", 1, "Task 1 of 2", true, None);
        Reporter::update_task_status(&chain, "t", STATUS_COMPLETED, "first clause done");
        Reporter::update_task_status(&chain, "t", STATUS_BROKEN, "second clause failed");
        assert_eq!(
            rep.status(),
            "",
            "a clause's status leaked to the task: {:?}",
            rep.status()
        );
        assert!(
            !rep.subtasks().is_empty(),
            "progress must be forwarded: {:?}",
            rep.subtasks()
        );
        // Go: `chain.Reporter.UpdateTaskStatus(..)` — the embedded reporter,
        // not the chain wrapper that holds clause statuses back.
        chain.report_status("t", STATUS_BROKEN, "1. open — done; 2. close — failed");
        assert_eq!(rep.status(), STATUS_BROKEN, "final status = {:?}", rep.status());
    }
}
