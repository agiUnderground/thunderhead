//! Port of `backend/internal/execution-engine/concept-space/v1/resolve.go`.
//!
//! The request → concept/action/params resolver: the tokenizer (with its
//! memo), lemmatization guided by the concept space's vocabulary, the alias
//! match that names the object and the goal, the context routing of shared
//! aliases, parameter extraction (keys, text, paths, counts, destinations),
//! website addresses, window-placement geometry, and the fuzzy reading of a
//! word that is a near miss of a concept word.

use crate::*;
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

/// wordSplit keeps key combinations such as "ctrl+c" in one token.
pub static WORD_SPLIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("[a-z0-9]+(?:\\+[a-z0-9]+)*").expect("static regex"));

/// quoted matches a phrase in double or single quotes (group 1 / group 2).
pub static QUOTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("\"([^\"]*)\"|'([^']*)'").expect("static regex"));

/// isStopWord reports whether a word carries no object or goal meaning.
pub fn is_stop_word(w: &str) -> bool {
    matches!(
        w,
        "the"
            | "a"
            | "an"
            | "please"
            | "can"
            | "you"
            | "could"
            | "would"
            | "on"
            | "of"
            | "to"
            | "in"
            | "and"
            | "it"
            | "its"
            | "that"
            | "is"
            | "for"
            | "with"
            | "at"
            | "by"
            | "this"
            | "me"
            | "i"
            | "want"
            | "need"
            | "now"
            | "then"
            | "out"
    )
}

/// keyNames maps request words to the key names the host understands (f1..f12
/// included).
pub static KEY_NAMES: LazyLock<HashMap<String, &'static str>> = LazyLock::new(|| {
    let mut m: HashMap<String, &'static str> = HashMap::new();
    for (k, v) in [
        ("escape", "esc"),
        ("esc", "esc"),
        ("enter", "enter"),
        ("return", "enter"),
        ("tab", "tab"),
        ("space", "space"),
        ("backspace", "backspace"),
        ("delete", "delete"),
        ("del", "delete"),
        ("insert", "insert"),
        ("up", "up"),
        ("down", "down"),
        ("left", "left"),
        ("right", "right"),
        ("home", "home"),
        ("end", "end"),
        ("pageup", "pageup"),
        ("pagedown", "pagedown"),
        ("printscreen", "printscreen"),
        ("ctrl", "ctrl"),
        ("control", "ctrl"),
        ("alt", "alt"),
        ("shift", "shift"),
        ("super", "cmd"),
        ("win", "cmd"),
        ("cmd", "cmd"),
        ("meta", "cmd"),
    ] {
        m.insert(k.to_string(), v);
    }
    for i in 1..=12 {
        m.insert(format!("f{i}"), F_KEYS[i - 1]);
    }
    m
});

/// The names of the function keys, as `'static` literals for `KEY_NAMES`.
static F_KEYS: [&str; 12] = [
    "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12",
];

/// keyName is the host key name a request word names (None when it is no key).
pub fn key_name(tok: &str) -> Option<&'static str> {
    KEY_NAMES.get(tok).copied()
}

/// isModifierKey reports whether a key name (as `KEY_NAMES` gives it) is a
/// modifier of a combination.
pub fn is_modifier_key(k: &str) -> bool {
    matches!(k, "ctrl" | "alt" | "shift" | "cmd")
}

/// normalizeKey turns a token into a key and its modifiers ("ctrl+c" → c with
/// ctrl). Single letters and digits are keys themselves. None when the token
/// names no key the host knows.
pub fn normalize_key(tok: &str) -> Option<(String, Vec<String>)> {
    // A way written with no modifiers may carry a bare leading "+"
    // ("+delete"): the key is the word after it.
    let tok = tok.trim().trim_start_matches('+');
    let parts: Vec<&str> = tok.split('+').collect();
    let mut key = String::new();
    let mut mods: Vec<String> = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        // A single letter or digit is a key itself.
        let k: String = match key_name(p) {
            Some(k) => k.to_string(),
            None => {
                let bytes = p.as_bytes();
                if bytes.len() == 1 && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
                {
                    (*p).to_string()
                } else {
                    return None;
                }
            }
        };
        if i == parts.len() - 1 {
            key = k;
        } else {
            if !is_modifier_key(&k) {
                return None;
            }
            mods.push(k);
        }
    }
    if key.is_empty() {
        None
    } else {
        Some((key, mods))
    }
}

// ---- vocabulary and lemmas -----------------------------------------------------

/// vocabulary lists every word the concept space knows (concept names and
/// aliases), cached per graph size so `resolve_local` stays fast even with
/// 10k+ concepts (the cache mirrors the Go one: it is keyed by the concept
/// count alone).
pub fn vocabulary(g: &Graph) -> Arc<HashSet<String>> {
    static CACHE: Mutex<Option<(usize, Arc<HashSet<String>>)>> = Mutex::new(None);
    let n = g.concept_count();
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((count, vocab)) = cache.as_ref()
        && *count == n
    {
        return vocab.clone();
    }
    let mut vocab: HashSet<String> = HashSet::with_capacity(n);
    for c in g.concepts() {
        if c.passive || c.hidden {
            continue;
        }
        for w in tokenize(&c.name) {
            vocab.insert(w);
        }
        for a in &c.aliases {
            for w in tokenize(a) {
                vocab.insert(w);
            }
        }
    }
    let vocab = Arc::new(vocab);
    *cache = Some((n, vocab.clone()));
    vocab
}

// ---- alias phrase cache -------------------------------------------------------

/// One alias of a concept, tokenized and lemmatized once.
pub struct AliasPhrase {
    pub c: Arc<Concept>,
    /// The lemmatized words of the alias (never empty).
    pub phrase: Vec<String>,
    /// Index into `c.aliases`; `None` when the phrase is the concept's name.
    pub alias: Option<usize>,
}

impl AliasPhrase {
    /// The alias text as written on the concept.
    pub fn text(&self) -> &str {
        match self.alias {
            Some(i) => self.c.aliases.get(i).map_or("", |s| s.as_str()),
            None => self.c.name.as_str(),
        }
    }
}

/// The aliases of the graph that the resolver matches requests against,
/// tokenized and lemmatized once per graph state. Every request walks all of
/// them (goal, object, program, folder, property, typo suggestions), and
/// tokenizing and lemmatizing thousands of aliases per request was the largest
/// cost of a resolve.
pub struct AliasTable {
    /// The concepts the table was built from: a graph whose concept list is
    /// pointer-identical is unchanged (a mutated concept is a new `Arc`, and
    /// holding the old ones here keeps its address from being reused).
    concepts: Vec<Arc<Concept>>,
    pub phrases: Vec<AliasPhrase>,
    /// Aliases of action concepts (`kind == KIND_ACTION`), in graph order.
    pub actions: Vec<usize>,
    /// Aliases of object concepts (`is_object`), in graph order.
    pub objects: Vec<usize>,
    /// Names and aliases of program concepts (`is_a "program"`), in graph order.
    pub programs: Vec<usize>,
    /// Names and aliases of folder concepts, in graph order.
    pub folders: Vec<usize>,
    /// Aliases of colour / state concepts (`named_property`), in graph order.
    pub properties: Vec<usize>,
    /// Every single-word token of every name and alias (unlemmatized), used by
    /// `fuzzy_expand_request` to tell known words from near misses.
    pub fuzzy_known: HashSet<String>,
    /// Distinct words of four or more letters of the non-action names and
    /// aliases (unlemmatized), in graph order: what a near miss is expanded to.
    pub fuzzy_words: Vec<String>,
}

impl AliasTable {
    pub fn matches(&self, concepts: &[Arc<Concept>]) -> bool {
        self.concepts.len() == concepts.len()
            && self
                .concepts
                .iter()
                .zip(concepts.iter())
                .all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

const ALIAS_TABLE_MAX: usize = 8;

static ALIAS_TABLE_CACHE: Mutex<Option<(HashMap<usize, Arc<AliasTable>>, Vec<usize>)>> =
    Mutex::new(None);

/// Returns the alias table of the graph, rebuilding it when the graph's
/// concepts changed (the cache mirrors `alias_index` / `vocabulary`: keyed by
/// the graph, valid for one concept state).
pub fn alias_table(g: &Graph) -> Arc<AliasTable> {
    let key = g as *const Graph as usize;
    let concepts = g.concepts();
    {
        let guard = ALIAS_TABLE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((by_g, _)) = guard.as_ref()
            && let Some(table) = by_g.get(&key)
            && table.matches(&concepts)
        {
            return table.clone();
        }
    }
    let table = Arc::new(build_alias_table(g, &concepts));
    let mut guard = ALIAS_TABLE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let (by_g, keys) = guard.get_or_insert_with(|| (HashMap::new(), Vec::new()));
    if keys.len() >= ALIAS_TABLE_MAX && !by_g.contains_key(&key) {
        let old = keys.remove(0);
        by_g.remove(&old);
    }
    if !by_g.contains_key(&key) {
        keys.push(key);
    }
    by_g.insert(key, table.clone());
    table
}

fn build_alias_table(g: &Graph, concepts: &[Arc<Concept>]) -> AliasTable {
    let vocab = vocabulary(g);
    let mut t = AliasTable {
        concepts: concepts.to_vec(),
        phrases: Vec::new(),
        actions: Vec::new(),
        objects: Vec::new(),
        programs: Vec::new(),
        folders: Vec::new(),
        properties: Vec::new(),
        fuzzy_known: HashSet::new(),
        fuzzy_words: Vec::new(),
    };
    t.fuzzy_known.insert("open".to_string());
    t.fuzzy_known.extend(action_words().iter().cloned());
    let mut fuzzy_seen: HashSet<String> = HashSet::new();
    let phrase = |t: &mut AliasTable, c: &Arc<Concept>, text: &str, alias: Option<usize>| -> Option<usize> {
        let words = lemmatize_all(&tokenize(text), &vocab);
        if words.is_empty() {
            return None;
        }
        t.phrases.push(AliasPhrase {
            c: c.clone(),
            phrase: words,
            alias,
        });
        Some(t.phrases.len() - 1)
    };
    for c in concepts {
        let is_action = c.kind == KIND_ACTION;
        let is_object = c.is_object();
        let is_program = g.is_a(&c.id, "program");
        let is_folder = !is_action && c.id != "folder" && g.is_a(&c.id, "folder");
        let is_property = c.kind == KIND_COLOR || c.id.starts_with("state.");
        // The fuzzy word lists use the bare tokens of every name and alias,
        // not the lemmatized phrases: they tell whether a word the request
        // writes is known at all, and what a misspelling is expanded to.
        for text in std::iter::once(&c.name).chain(c.aliases.iter()) {
            let ws = tokenize(text);
            if ws.len() == 1
                && let Some(w) = ws.first()
            {
                t.fuzzy_known.insert(w.clone());
            }
            if !is_action {
                for w in ws {
                    if w.len() >= 4 && fuzzy_seen.insert(w.clone()) {
                        t.fuzzy_words.push(w);
                    }
                }
            }
        }
        for (i, alias) in c.aliases.iter().enumerate() {
            if is_action
                && let Some(idx) = phrase(&mut t, c, alias, Some(i))
            {
                t.actions.push(idx);
            }
            if is_object
                && let Some(idx) = phrase(&mut t, c, alias, Some(i))
            {
                t.objects.push(idx);
            }
            if is_property
                && let Some(idx) = phrase(&mut t, c, alias, Some(i))
            {
                t.properties.push(idx);
            }
        }
        if is_program || is_folder {
            if let Some(idx) = phrase(&mut t, c, &c.name, None) {
                if is_program {
                    t.programs.push(idx);
                }
                if is_folder {
                    t.folders.push(idx);
                }
            }
            for (i, alias) in c.aliases.iter().enumerate() {
                if is_program
                    && let Some(idx) = phrase(&mut t, c, alias, Some(i))
                {
                    t.programs.push(idx);
                }
                if is_folder
                    && let Some(idx) = phrase(&mut t, c, alias, Some(i))
                {
                    t.folders.push(idx);
                }
            }
        }
    }
    t
}

/// actionWords are the words that name a goal in any request: every word of
/// every action concept's name and aliases of the seed graph.
pub fn action_words() -> &'static HashSet<String> {
    static WORDS: LazyLock<HashSet<String>> = LazyLock::new(|| {
        let mut set = HashSet::new();
        for c in seed_graph().concepts() {
            if c.kind != KIND_ACTION {
                continue;
            }
            for w in tokenize(&c.name) {
                set.insert(w);
            }
            for a in &c.aliases {
                for w in tokenize(a) {
                    set.insert(w);
                }
            }
        }
        set
    });
    &WORDS
}

/// irregularLemmas are English words whose lemma is not reached by rules.
fn irregular_lemma(w: &str) -> Option<&'static str> {
    Some(match w {
        "mice" => "mouse",
        "men" => "man",
        "women" => "woman",
        "children" => "child",
        "feet" => "foot",
        "were" | "is" | "are" | "was" => "be",
        "has" | "have" | "had" => "have",
        "does" | "did" | "done" => "do",
        "made" => "make",
        "went" => "go",
        "got" => "get",
        "put" => "put",
        _ => return None,
    })
}

/// lemmatizeAll lemmatizes every word of a phrase, so an alias written in
/// the plural ("applications button") matches the request's lemmatized words.
pub fn lemmatize_all(words: &[String], vocab: &HashSet<String>) -> Vec<String> {
    words.iter().map(|w| lemmatize(w, vocab)).collect()
}

/// lemmatize reduces a word to its dictionary form, guided by the vocabulary
/// of the concept space: the first candidate form that is a known word wins
/// ("files" → "file", "opening" → "open", "clicked" → "click", "typing" →
/// "type", "directories" → "directory"). Unknown words are kept as they are,
/// so names the engine does not know are never mangled into something else.
pub fn lemmatize(w: &str, vocab: &HashSet<String>) -> String {
    if vocab.contains(w) {
        // A plural that is a word of some name ("Windows" in "Windows file
        // system") still folds onto its singular when that is a word too.
        if let Some(stem) = w.strip_suffix('s')
            && w.len() > 3
            && vocab.contains(stem)
        {
            return stem.to_string();
        }
        // An inflected verb ("scrolling" in "smooth scrolling") still folds
        // onto its base action word ("scroll") so action recognition works.
        if let Some(stem) = w.strip_suffix("ing")
            && w.len() > 4
        {
            let actions = action_words();
            if actions.contains(stem) {
                return stem.to_string();
            }
            if actions.contains(&format!("{stem}e")) {
                return format!("{stem}e");
            }
            let bytes = stem.as_bytes();
            if bytes.len() >= 2
                && bytes[bytes.len() - 1] == bytes[bytes.len() - 2]
                && actions.contains(&stem[..bytes.len() - 1])
            {
                return stem[..bytes.len() - 1].to_string();
            }
        }
        return w.to_string();
    }
    if let Some(base) = irregular_lemma(w)
        && vocab.contains(base)
    {
        return base.to_string();
    }
    if w.len() <= 3 {
        return w.to_string();
    }
    let mut candidates: Vec<String> = Vec::new();
    let mut add = |c: String| {
        if c.len() >= 2 && c != w {
            candidates.push(c);
        }
    };
    if let Some(stem) = w.strip_suffix("ies") {
        add(format!("{stem}y"));
    } else if ["ches", "shes", "xes", "ses", "zes"]
        .iter()
        .any(|s| w.ends_with(s))
    {
        add(w[..w.len() - 2].to_string());
    } else if let Some(stem) = w.strip_suffix("ing") {
        add(stem.to_string());
        add(format!("{stem}e")); // typing → type, closing → close
        let bytes = stem.as_bytes();
        if bytes.len() >= 2
            && bytes[bytes.len() - 1] == bytes[bytes.len() - 2]
            && !"aeiou".contains(bytes[bytes.len() - 1] as char)
        {
            add(stem[..bytes.len() - 1].to_string()); // running → run, dragging → drag
        }
    } else if let Some(stem) = w.strip_suffix("ed") {
        add(stem.to_string());
        add(format!("{stem}e")); // typed → type
        let bytes = stem.as_bytes();
        if bytes.len() >= 2
            && bytes[bytes.len() - 1] == bytes[bytes.len() - 2]
            && !"aeiou".contains(bytes[bytes.len() - 1] as char)
        {
            add(stem[..bytes.len() - 1].to_string()); // stopped → stop
        }
    } else if let Some(stem) = w.strip_suffix("es") {
        add(stem.to_string());
    } else if let Some(stem) = w.strip_suffix('s') {
        add(stem.to_string());
    }
    // A verb with a third-person ending ("opens") is a plural-looking word.
    if let Some(stem) = w.strip_suffix('s') {
        let c = lemmatize(stem, vocab);
        if vocab.contains(&c) {
            candidates.push(c);
        }
    }
    for c in candidates {
        if vocab.contains(&c) {
            return c;
        }
    }
    w.to_string()
}

// ---- clauses -------------------------------------------------------------------

/// placementAndRe matches a placement of two things joined by "and" ("tile
/// the terminal and the file manager side by side", "move the calculator and
/// the terminal to the left half"): one task, not two.
pub static PLACEMENT_AND_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:tile|snap|split|arrange|place|put|move)\b[^,;]*?\s+\band\b\s+[^,;]*?\b(?:side by side|left half|right half|top half|bottom half)\b").expect("static regex")
});

/// clauseSplit separates a request into the tasks it names, in order:
/// "open a menu and click settings" is two tasks, the second after the first.
pub static CLAUSE_SPLIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s+(?:and\s+then|and|then|afterwards|after\s+that)\s+|\s*[;,]\s*")
        .expect("static regex")
});

/// listLayoutRe matches a layout phrase in a listing request ("arrange them in
/// table", "in a table", "as table", "in columns", "formatted as a table"): the
/// table (or the columns) says how the listing is laid out, not what is listed.
static LIST_LAYOUT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:in|into|as|arrange[ds]?|format(?:ted)?|laid\s+out|layout)\b[\w\s]*\b(?:table|grid|columns?|tabular)\b").expect("static regex")
});

/// debugResolve traces the request resolver.
pub static DEBUG_RESOLVE: bool = false;

static KEY_JOIN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(ctrl|control|alt|shift|super|win|cmd|meta|escape|esc|enter|return|tab|space|delete|del|backspace|up|down|left|right|home|end|[a-z0-9]|f\d{1,2})\s+\+?\s*(and|plus)\s+\+?\s*(ctrl|control|alt|shift|super|win|cmd|meta|escape|esc|enter|return|tab|space|delete|del|backspace|up|down|left|right|home|end|[a-z0-9]|f\d{1,2})\b")
        .expect("static regex")
});

/// protectKeyJoins keeps a spoken key combination ("ctrl and shift and n",
/// "control plus c") in one piece: the joiner becomes "+", so the clause
/// splitter does not cut the combination into steps.
pub fn protect_key_joins(text: &str) -> String {
    KEY_JOIN_RE
        .replace_all(text, |caps: &regex::Captures| {
            let m = caps.get(0).map_or("", |g| g.as_str());
            KEY_JOIN_RE.replace_all(m, "$1+$3").into_owned()
        })
        .into_owned()
}

/// Clauses splits a request into its tasks while preserving original case
/// (important for filenames, paths, and text to type); conjunctions inside a
/// name ("drag and drop") are not separations, so a clause must carry a goal
/// of its own to count.
pub fn clauses(text: &str) -> Vec<String> {
    clause_segments(text).into_iter().map(|s| s.text).collect()
}

static SIZE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(\d{3,4})\s*[x×]\s*(\d{3,4})\b").expect("static regex"));

/// atoi reads a decimal number the way the Go code does (no sign, no check:
/// the callers only pass digit runs).
fn atoi(s: &str) -> i64 {
    s.chars()
        .fold(0i64, |n, c| n * 10 + c.to_digit(10).unwrap_or(0) as i64)
}

static KEY_SEQUENCE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?i)(press|click|hit|push|enter)\s+([0-9+\-*/=().,\s]+?)\s*(on (the )?(calculator|calc|keypad|number pad))?$").expect("static regex")
});

/// keySeqName is the spoken name of a key sequence's operator ("+" is
/// "plus"); other keys keep their name.
fn key_seq_name(k: &str) -> &str {
    match k {
        "+" => "plus",
        "-" => "minus",
        "*" => "multiply",
        "x" => "multiply",
        "/" => "divide",
        "=" => "equals",
        "." => "point",
        "(" => "left parenthesis",
        ")" => "right parenthesis",
        "," => "comma",
        _ => k,
    }
}

/// keySequence expands "press 4 + 4" into the steps it names, when the text
/// after the verb is a sequence of at least two keys (digits and operators).
pub fn key_sequence(clause: &str) -> Option<Vec<String>> {
    let m = KEY_SEQUENCE_RE.captures(clause.trim())?;
    let keys_str = match m.get(2) {
        Some(g) => g.as_str(),
        None => "",
    };
    let keys: Vec<&str> = keys_str.split_whitespace().collect();
    if keys.len() < 2 {
        return None;
    }
    let verb = m.get(1).map_or("", |g| g.as_str()).to_lowercase();
    let mut out = Vec::with_capacity(keys.len());
    for k in keys {
        let kl = k.to_lowercase();
        let named = key_seq_name(&kl);
        let k = if named != kl {
            named.to_string()
        } else {
            k.to_string()
        };
        out.push(format!("{verb} {k}"));
    }
    Some(out)
}

// ---- tokenizing ----------------------------------------------------------------

const TOKENIZE_MEMO_LIMIT: usize = 65536;

static TOKENIZE_MEMO: Mutex<Option<HashMap<String, Vec<String>>>> = Mutex::new(None);

fn tokenize_uncached(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let normalized = normalize_measures(&lower);
    let mut words: Vec<String> = Vec::new();
    for w in WORD_SPLIT.find_iter(&normalized) {
        words.push(w.as_str().to_string());
    }
    // Two-word keys ("page up") become one token.
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        if i + 1 < words.len()
            && words[i] == "page"
            && (words[i + 1] == "up" || words[i + 1] == "down")
        {
            out.push(format!("page{}", words[i + 1]));
            i += 1;
        } else if !is_stop_word(&words[i]) {
            out.push(words[i].clone());
        }
        i += 1;
    }
    out
}

/// Tokenize splits a request into lower-case words without stop words. It is
/// a pure function of its text, and the same aliases and requests are
/// tokenized again for every label a screen shows, so the result is memoized
/// (the memo is bounded and, when full, new texts are simply not cached).
pub fn tokenize(text: &str) -> Vec<String> {
    {
        let memo = TOKENIZE_MEMO.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(out) = memo.as_ref().and_then(|m| m.get(text)) {
            return out.clone();
        }
    }
    let out = tokenize_uncached(text);
    let mut memo = TOKENIZE_MEMO.lock().unwrap_or_else(|e| e.into_inner());
    let map = memo.get_or_insert_with(|| HashMap::with_capacity(1024));
    if map.len() < TOKENIZE_MEMO_LIMIT {
        map.insert(text.to_string(), out.clone());
    }
    // A fresh Vec every call: the resolver lemmatizes the words in place, so
    // the memoized words must never be handed out mutably.
    out
}

/// QuotedText returns the first quoted phrase of a request (the text to type).
pub fn quoted_text(text: &str) -> String {
    if let Some(m) = QUOTED.captures(text) {
        if let Some(g1) = m.get(1)
            && !g1.as_str().is_empty()
        {
            return g1.as_str().to_string();
        }
        return m.get(2).map_or(String::new(), |g| g.as_str().to_string());
    }
    String::new()
}

// ---- phrases, paths, places ----------------------------------------------------

/// hoverPreposition reports whether a word is a preposition that says where
/// the pointer rests ("hover over X", "point at X"), not the thing itself.
pub fn hover_preposition(w: &str) -> bool {
    matches!(
        w,
        "over" | "on" | "at" | "onto" | "upon" | "into" | "to" | "above" | "under"
    )
}

/// containsPhrase reports at which index the token sequence of `phrase`
/// appears in `tokens` (None when it does not).
pub fn contains_phrase(tokens: &[String], phrase: &[String]) -> Option<usize> {
    if phrase.is_empty() || phrase.len() > tokens.len() {
        return None;
    }
    (0..=tokens.len() - phrase.len()).find(|&i| tokens[i..i + phrase.len()] == *phrase)
}

/// pathLiteralRe matches a path written out in a request ("/root/a.txt",
/// "~/notes", "./x", "../y").
static PATH_LITERAL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[\s(])((?:~/|\.\.?\/|/)[^\s,;)]+)").expect("static regex"));

/// aliasSurfaceMatch reports whether an alias's own words are exactly the
/// words written at `at`: an alias written plural ("files") that only matches
/// a singular word ("file") after lemmatizing is not a surface match.
pub fn alias_surface_match(raw_tokens: &[String], at: usize, alias_words: &[String]) -> bool {
    if alias_words.is_empty() || at + alias_words.len() > raw_tokens.len() {
        return false;
    }
    raw_tokens[at..at + alias_words.len()] == *alias_words
}

/// pathIsKnownFolder reports whether a literal path is one a folder concept
/// stands for ("/etc" for dir.etc, "~/Downloads" for place.downloads).
pub fn path_is_known_folder(g: &Graph, p: &str) -> bool {
    let p = p.trim().trim_end_matches('/');
    if p.is_empty() {
        return false;
    }
    for c in g.concepts() {
        if let Some(cp) = c.attributes.get("path").and_then(|v| v.as_str())
            && !cp.is_empty()
            && cp.trim_end_matches('/') == p
        {
            return true;
        }
    }
    false
}

/// maskPaths hides literal paths from concept matching: the path's words are
/// not the concepts they spell. A path a folder concept stands for keeps its
/// words, so "/etc" still names dir.etc.
pub fn mask_paths(g: &Graph, text: &str) -> String {
    PATH_LITERAL_RE
        .replace_all(text, |caps: &regex::Captures| {
            let m = caps.get(0).map_or("", |g| g.as_str());
            let trimmed = m.trim();
            if path_is_known_folder(g, trimmed) {
                m.to_string()
            } else {
                " ".to_string()
            }
        })
        .into_owned()
}

/// cornerForms are how a corner of the screen is said (in a fixed order so
/// the first corner whose form is found is read deterministically).
pub static CORNER_FORMS: &[(&str, &[&str])] = &[
    (
        "top-left",
        &[
            "top left",
            "top-left",
            "upper left",
            "upper-left",
            "left top",
        ],
    ),
    (
        "top-right",
        &["top right", "top-right", "upper right", "upper-right"],
    ),
    (
        "bottom-left",
        &["bottom left", "bottom-left", "lower left", "lower-left"],
    ),
    (
        "bottom-right",
        &["bottom right", "bottom-right", "lower right", "lower-right"],
    ),
];

/// qualifierSide is the side word that names which window a move/drag acts on
/// ("move the left calculator window to the right side": "left" picks the
/// window, "to the right side" is the destination). It is "" when no side
/// word comes before the destination phrase.
pub fn qualifier_side(tokens: &[String]) -> String {
    let mut dest = tokens.len();
    for (i, t) in tokens.iter().enumerate() {
        if matches!(
            t.as_str(),
            "to" | "into" | "towards" | "toward" | "onto" | "at"
        ) {
            dest = i;
            break;
        }
    }
    for i in 0..dest {
        if let "left" | "right" | "top" | "bottom" = tokens[i].as_str()
            && i + 1 < dest
            && matches!(
                tokens[i + 1].as_str(),
                "calculator"
                    | "calc"
                    | "window"
                    | "windows"
                    | "terminal"
                    | "browser"
                    | "file"
                    | "manager"
                    | "editor"
                    | "instance"
                    | "app"
                    | "application"
                    | "player"
            )
        {
            return tokens[i].clone();
        }
    }
    String::new()
}

/// locationOf names the screen region an object is said to be in: a corner,
/// a side, or the middle — only when the request is not a move to it (that is
/// a destination, parsed elsewhere).
pub fn location_of(tokens: &[String]) -> String {
    let joined = tokens.join(" ");
    for (corner, forms) in CORNER_FORMS {
        for f in *forms {
            if joined.contains(f) {
                return corner.to_string();
            }
        }
    }
    // A side word, but not as a destination ("to the left", "left by 200").
    for (i, w) in tokens.iter().enumerate() {
        if matches!(
            w.as_str(),
            "left" | "right" | "top" | "bottom" | "middle" | "center"
        ) {
            if i > 0
                && matches!(
                    tokens[i - 1].as_str(),
                    "to" | "by" | "towards" | "move" | "drag" | "shift"
                )
            {
                continue;
            }
            if i + 1 < tokens.len() && matches!(tokens[i + 1].as_str(), "by" | "to") {
                continue;
            }
            return w.clone();
        }
    }
    String::new()
}

/// destination parses where something is moved to: a corner of the screen
/// ("top left", "bottom-right", "center"), a point ("to 500 300"), or a
/// shift along a direction ("right by 200", "up 50 pixels", "down").
pub fn destination(tokens: &[String]) -> HashMap<String, Value> {
    let mut out: HashMap<String, Value> = HashMap::new();
    let joined = tokens.join(" ");
    // A corner said in two words ("to the bottom right of the screen") is a
    // corner, not the bare side its first word names.
    for (corner, forms) in CORNER_FORMS {
        if forms.iter().any(|f| joined.contains(f)) {
            out.insert("corner".to_string(), Value::String(corner.to_string()));
            return out;
        }
    }
    if let Some(side) = towards_side(&joined) {
        out.insert(
            "corner".to_string(),
            Value::String(format!("{side}-center")),
        );
        return out;
    }
    for i in 0..tokens.len() {
        let w = tokens[i].as_str();
        match w {
            "top" | "bottom" => {
                if i + 1 < tokens.len() && matches!(tokens[i + 1].as_str(), "left" | "right") {
                    out.insert(
                        "corner".to_string(),
                        Value::String(format!("{w}-{}", tokens[i + 1])),
                    );
                    return out;
                }
                if i + 1 < tokens.len()
                    && matches!(
                        tokens[i + 1].as_str(),
                        "center" | "side" | "edge" | "half" | "screen"
                    )
                {
                    out.insert("corner".to_string(), Value::String(format!("{w}-center")));
                    return out;
                }
            }
            "left" | "right" => {
                if i + 1 < tokens.len() && matches!(tokens[i + 1].as_str(), "top" | "bottom") {
                    out.insert(
                        "corner".to_string(),
                        Value::String(format!("{}-{w}", tokens[i + 1])),
                    );
                    return out;
                }
                if i + 1 < tokens.len()
                    && matches!(
                        tokens[i + 1].as_str(),
                        "end" | "side" | "edge" | "half" | "screen" | "part"
                    )
                {
                    out.insert("corner".to_string(), Value::String(format!("{w}-center")));
                    return out;
                }
            }
            "center" | "middle" => {
                out.insert("corner".to_string(), Value::String("center".to_string()));
                return out;
            }
            "top-left" | "top-right" | "bottom-left" | "bottom-right" | "top-center"
            | "bottom-center" | "left-center" | "right-center" => {
                out.insert("corner".to_string(), Value::String(w.to_string()));
                return out;
            }
            _ => {}
        }
        if let Some(n) = pixel_count(w)
            && i + 1 < tokens.len()
            && let Some(n2) = pixel_count(&tokens[i + 1])
            && !(i + 2 < tokens.len() && matches!(tokens[i + 2].as_str(), "by" | "x"))
        {
            out.insert("toX".to_string(), Value::from(n));
            out.insert("toY".to_string(), Value::from(n2));
            return out;
        }
    }
    // A shift: a direction word (with an optional amount) or an amount
    // followed by a direction.
    // "wider"/"taller" and their opposites size a window along the same axes.
    let dirs: &[(&str, (i64, i64))] = &[
        ("left", (-1, 0)),
        ("right", (1, 0)),
        ("up", (0, -1)),
        ("down", (0, 1)),
        ("wider", (1, 0)),
        ("broader", (1, 0)),
        ("narrower", (-1, 0)),
        ("thinner", (-1, 0)),
        ("taller", (0, 1)),
        ("higher", (0, 1)),
        ("shorter", (0, -1)),
        ("lower", (0, -1)),
        ("smaller", (-1, -1)),
        ("shrink", (-1, -1)),
        ("bigger", (1, 1)),
        ("larger", (1, 1)),
        ("grow", (1, 1)),
    ];
    let (mut amount, mut frac, mut has_frac) = (0i64, 0.0f64, false);
    for w in tokens {
        if let Some(n) = pixel_count(w) {
            amount = n;
        }
        if let Some(f) = frac_token_value(w) {
            frac = f;
            has_frac = true;
        }
    }
    let (mut by_rel, mut neg) = (false, false);
    for w in tokens {
        if w == "by" {
            by_rel = true;
        }
        if w == "neg" || w == "minus" {
            neg = true;
        }
    }
    for w in tokens {
        if let Some((_, d)) = dirs.iter().find(|(name, _)| name == w) {
            if has_frac {
                // "by a third" moves by a fraction of the screen; "to the left third"
                // places the window at that fraction of it.
                if neg {
                    frac = -frac;
                }
                for (axis, v) in [("x", d.0 as f64 * frac), ("y", d.1 as f64 * frac)] {
                    if v == 0.0 {
                        continue;
                    }
                    if by_rel {
                        out.insert(format!("f{axis}"), Value::from(v));
                    } else {
                        out.insert(format!("toF{axis}"), Value::from(v));
                    }
                }
                return out;
            }
            let mut n = amount;
            if n == 0 {
                n = 150;
            }
            if neg {
                n = -n;
            }
            if d.0 != 0 {
                out.insert("dx".to_string(), Value::from(d.0 * n));
            }
            if d.1 != 0 {
                out.insert("dy".to_string(), Value::from(d.1 * n));
            }
            return out;
        }
    }
    out
}

/// towardsSideRe matches a side said as a place ("to the left").
static TOWARDS_SIDE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(to|towards|into)\s+(the\s+|a\s+)?(left|right|top|bottom)\b\s*(by|[0-9]+)?")
        .expect("static regex")
});

/// towardsSide matches "to the left" in the raw request: towards a side of the
/// screen (a place), unless an amount follows ("to the left by 200").
pub fn towards_side(raw: &str) -> Option<String> {
    for m in TOWARDS_SIDE_RE.captures_iter(&raw.to_lowercase()) {
        if m.get(4).map_or(true, |g| g.as_str().is_empty()) {
            return Some(m.get(3).map_or("", |g| g.as_str()).to_string());
        }
    }
    None
}

pub fn side_word(w: &str) -> bool {
    matches!(
        w,
        "left" | "right" | "top" | "bottom" | "center" | "middle" | "side" | "edge" | "corner"
    )
}

pub fn is_pixel_count(w: &str) -> bool {
    pixel_count(w).is_some()
}

/// pixelCount reads a number of pixels ("200"): one to five digits.
pub fn pixel_count(w: &str) -> Option<i64> {
    if w.is_empty() || w.len() > 5 {
        return None;
    }
    let mut n = 0i64;
    for c in w.chars() {
        if !c.is_ascii_digit() {
            return None;
        }
        n = n * 10 + c.to_digit(10).unwrap_or(0) as i64;
    }
    Some(n)
}

/// primaryAffordance returns the most probable action a concept affords
/// (through its lineage): its id and name.
pub fn primary_affordance(g: &Graph, concept_id: &str) -> Option<(String, String)> {
    let mut best: Option<Arc<Edge>> = None;
    for cid in g.lineage(concept_id) {
        for e in g.out(&cid, REL_AFFORDS) {
            if best.as_ref().is_none_or(|b| e.p > b.p) {
                best = Some(e);
            }
        }
    }
    let best = best?;
    match g.get(&best.to) {
        Some(c) => Some((best.to.clone(), c.name.clone())),
        None => Some((best.to.clone(), best.to.clone())),
    }
}

/// ResolveContext is what an ambiguous alias is routed by: the whole request
/// (a clause is resolved in the light of the task it belongs to), what is on
/// screen, and what the user approved before.
#[derive(Clone, Default)]
pub struct ResolveContext {
    /// the whole request
    pub whole: String,
    /// the concept is identified on screen now
    pub on_screen: Option<Arc<dyn Fn(&str) -> bool + Send + Sync>>,
    /// approved by the user before (0 = never)
    pub history: Option<Arc<dyn Fn(&str) -> f64 + Send + Sync>>,
    /// the site shown in the browser open now (its domain), "" when none
    pub site: String,
    /// a terminal is the context now (an earlier step of the task opened one)
    pub in_terminal: bool,
}

impl ResolveContext {
    /// Whether `id` is identified on screen now (false when nothing reports
    /// the screen).
    pub fn on_screen(&self, id: &str) -> bool {
        self.on_screen.as_ref().is_some_and(|f| f(id))
    }

    /// Whether anything reports the screen.
    pub fn has_on_screen(&self) -> bool {
        self.on_screen.is_some()
    }

    /// What the user approved for `id` before (0 = never, also when nothing
    /// reports history).
    pub fn history_of(&self, id: &str) -> f64 {
        self.history.as_ref().map_or(0.0, |f| f(id))
    }
}

impl std::fmt::Debug for ResolveContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolveContext")
            .field("whole", &self.whole)
            .field("site", &self.site)
            .field("in_terminal", &self.in_terminal)
            .field("on_screen", &self.on_screen.is_some())
            .field("history", &self.history.is_some())
            .finish()
    }
}



/// ResolveLocal maps a request to a concept and an action with the local
/// tokenizer alone (no context).
pub fn resolve_local(g: &Graph, text: &str) -> Option<Resolution> {
    resolve_local_ctx(g, text, &ResolveContext::default())
}

/// ResolveLocalCtx maps a request to a concept and an action, routing
/// ambiguous aliases (several concepts share one) by context. A request that
/// names no concept of the desktop but is an edit in Neovim ("comment this
/// line in neovim", "split the window in neovim", "duplicate this line in
/// neovim") resolves to Neovim with the action its planned keys mean: the
/// editor step types the sequence.
pub fn resolve_local_ctx(g: &Graph, text: &str, rc: &ResolveContext) -> Option<Resolution> {
    let res = resolve_local_ctx_inner(g, text, rc);
    match res {
        None => match neovim_edit_resolution(g, text) {
            Some(nr) => with_semantics(g, text, Some(nr)),
            None => None,
        },
        Some(r) => Some(r),
    }
}

/// neovimEditResolution is the target of a Neovim edit whose words name no
/// desktop concept: app.neovim with the action the planned key sequence does
/// (the keys themselves are typed by the Neovim edit step). None when the
/// request does not name Neovim or is not a Neovim edit the planner knows.
fn neovim_edit_resolution(g: &Graph, text: &str) -> Option<Resolution> {
    if !neovim_mentioned(text) {
        return None;
    }
    let p = neovim_plan_for(text)?;
    let mut name = "Neovim".to_string();
    let mut action_name = p.action.clone();
    if let Some(c) = g.get("app.neovim") {
        name = c.name.clone();
    }
    if let Some(c) = g.get(&p.action) {
        action_name = c.name.clone();
    }
    Some(Resolution {
        concept_id: "app.neovim".to_string(),
        concept_name: name,
        action_id: p.action.clone(),
        action_name,
        act_on: "app.neovim".to_string(),
        confidence: 0.85,
        params: HashMap::new(),
        by: "local".to_string(),
        reason: format!("an edit in Neovim: {}", p.what),
        tokens: Vec::new(),
        question: None,
        semantics: None,
    })
}

/// One object alias matched in the request: the concept, the (lemmatized)
/// alias phrase, where it sits, its context score when the alias is shared,
/// and whether the alias matched the words as written (not only lemmatized).
#[derive(Clone)]
struct Match {
    c: Arc<Concept>,
    phrase: Vec<String>,
    at: usize,
    /// context score when the alias is shared
    route: f64,
    /// the alias matched the words as written, not only lemmatized
    exact: bool,
}

/// inAction reports whether token `i` lies inside the matched action phrase.
fn in_action(action_at: isize, action_phrase: &[String], i: usize) -> bool {
    action_at >= 0
        && (i as isize) >= action_at
        && (i as isize) < action_at + action_phrase.len() as isize
}

fn new_resolution(
    concept_id: &str,
    concept_name: &str,
    action_id: &str,
    action_name: &str,
    confidence: f64,
    tokens: Vec<String>,
    reason: &str,
    act_on: &str,
) -> Resolution {
    Resolution {
        concept_id: concept_id.to_string(),
        concept_name: concept_name.to_string(),
        action_id: action_id.to_string(),
        action_name: action_name.to_string(),
        by: String::new(),
        confidence,
        tokens,
        reason: reason.to_string(),
        params: HashMap::new(),
        act_on: act_on.to_string(),
        question: None,
        semantics: None,
    }
}

/// resolve_local_ctx_inner is the resolver proper: the request is tokenized,
/// the goal (the longest action alias) and the object (the longest object
/// alias, routed by context when shared) are matched, and the parameters
/// (keys, text, paths, counts, destinations) are read from what remains.
fn resolve_local_ctx_inner(g: &Graph, text: &str, rc: &ResolveContext) -> Option<Resolution> {
    let mut text = text.to_string();
    // A placement condition ("move the calculator to the right side, where
    // entropy is low", "where there is space") is not the object of the
    // request: its words never name the thing acted on ("entropy" is not a
    // "menu entry"). The condition is kept as a flag, and the object is
    // matched from the request without it.
    let free_place = free_place_requested(&text);
    if free_place {
        let stripped = FREE_PLACE_RE
            .replace_all(&text, " ")
            .trim()
            .trim_matches([' ', ',', ';'])
            .to_string();
        if !stripped.is_empty() {
            text = stripped;
        }
    }
    // Text written after a colon ("type: hello", "write this text: a\nb",
    // "add a new line: three") is the literal text to type: the words in it
    // never name concepts or actions. "go to the end" is the caret going to
    // the end of the document, and "run /root/hello.sh" runs that script.
    if let Some(res) = editor_text_request(g, &text) {
        return with_semantics(g, &text, Some(res));
    }
    if let Some(res) = write_text_to_file_resolution(g, &text) {
        return with_semantics(g, &text, Some(res));
    }
    // "create a file todo.txt on the desktop saying buy milk": a file made
    // with its content writes the text into it (BUG 4: the "saying ..." was
    // silently dropped and an empty file was made).
    if let Some(res) = create_file_with_text_resolution(g, &text) {
        return with_semantics(g, &text, Some(res));
    }
    if let Some(res) = script_run_resolution(g, &text) {
        return with_semantics(g, &text, Some(res));
    }
    // The official website of a program ("go to VLC's official website") is
    // the program's site, never the program: "open the official website of
    // vlc" must not install VLC.
    if let Some(res) = official_website_request(g, &text) {
        return with_semantics(g, &text, Some(res));
    }
    // A word that is no concept of the space but a near miss of one ("worksp"
    // → workspace, "backgrnd" → background, "term" → terminal): the closest
    // known word is read in its place, scaled by how close it is.
    let expanded = fuzzy_expand_request(g, &text);
    if expanded != text {
        logf(&format!("fuzzy concept match: {text:?} → {expanded:?}"));
        text = expanded;
    }
    // Strip quoted literals and explicit name values ("named photos",
    // "called terminal") before matching objects/actions so user-supplied
    // names never hijack the target concept or action.
    let mut match_text = QUOTED.replace_all(&text, " ").into_owned();
    // "close all windows without closing the terminal": the "without ..." part
    // says what not to do, not what to act on. The constraint is kept in the
    // semantic frame of the whole text; the resolver matches without it.
    if let Some(m) = RE_WITHOUT.find(&match_text) {
        match_text = match_text[..m.start()].trim().to_string();
    }
    if let Some(loc) = RE_NAMED_PHRASE.find(&match_text) {
        // Keep any trailing path clause ("in /tmp") while hiding the literal name.
        let mut tail = String::new();
        if let Some(pm) = RE_EXPLICIT_PATH.find(&match_text[loc.start()..]) {
            tail = format!(" {}", pm.as_str());
        }
        match_text = format!("{}{}", &match_text[..loc.start()], tail);
    }
    // A literal path names a place on disk, not the concepts its words happen
    // to spell ("root" in /root/greeting.txt is not the root directory, "notes"
    // not the Notes app, "txt" not a text file): the path's words are hidden
    // from object matching and kept as the path parameter. A path that is a
    // folder the space knows ("/etc", "~/Downloads") still names that folder.
    match_text = mask_paths(g, &match_text);
    // A file name written out ("notes.txt", "hello.sh") is a file on disk,
    // not the concepts its words spell ("notes" is not the Notes app).
    match_text = mask_file_names(g, &match_text);
    // A website address in a request about a tab ("switch to the tab with
    // python.org", "close the tab with kernel.org", "right click on the tab
    // with example.com") names that tab, not the site: the address is hidden
    // from alias matching ("python" in python.org is not the Python app,
    // "kernel" not the kernel) and read as the tab's selector from the
    // request's own text (browserTabRequest).
    if site_domain_in(&text).is_some() && tab_domain_request(&text) {
        for re in [&*RE_SITE_IP, &*RE_SITE_HOST_PORT, &*RE_SITE_DOMAIN] {
            match_text = re.replace_all(&match_text, " ").into_owned();
        }
    }
    let mut tokens = tokenize(&match_text);
    if tokens.is_empty() {
        tokens = tokenize(&text);
    }
    if tokens.is_empty() {
        return None;
    }
    let raw_tokens = tokens.clone(); // the words as written (before lemmatizing)

    let vocab = vocabulary(g);
    for t in tokens.iter_mut() {
        *t = lemmatize(t, &vocab);
    }
    // A request to read a file's contents ("show me the contents of
    // /root/greeting.txt", "cat notes.txt") is reading THAT file: the file is
    // the target and its path the parameter, whatever the other words would
    // otherwise resolve to (the file manager's listing of a folder).
    if let Some(q) = file_ask_question(&text) {
        let mut res = new_resolution(
            "file",
            "file",
            "act.read",
            "read",
            0.9,
            tokens.clone(),
            "read the file's contents",
            "file",
        );
        res.question = Some(Box::new(q.clone()));
        let p = q.query.trim();
        if !p.is_empty() {
            res.params
                .insert("path".to_string(), Value::String(p.to_string()));
        }
        return with_semantics(g, &text, Some(res));
    }
    // A misspelled word the vocabulary does not know ("mneu", "temirnal") is
    // read as the word it was one slip away from, when that word is
    // unambiguous: a request is not refused for a typo.
    let fixed = correct_typos(&tokens, &vocab);
    if !same_tokens(&fixed, &tokens) {
        tokens = fixed;
    }

    // A website address in the request names the site ("go to kernel.org",
    // "open example.com", "download from kernel.org"): the words its address
    // is made of are not other concepts ("kernel" in "kernel.org" is not the
    // Linux kernel), so the domain is read before any alias is matched.
    if let Some((domain, url)) = site_domain_in(&text)
        && !tab_domain_request(&text)
    {
        if let Some(mut res) = site_resolution(g, &text, &domain, &url, &tokens, rc) {
            // "show the python.org tab" names a tab of the strip, not a page
            // to open (browserTabRequest); other site requests stay as they
            // are.
    if browser_tab_request(g, &mut res, &text, rc) {
                return with_semantics(g, &text, Some(res));
            }
            return Some(res);
        }
    }
    // A request about what the open page shows ("download latest stable
    // kernel" while kernel.org is open, "click on the button amd64") is read
    // in the page's context: what it asks for is an element of that page — a
    // link, a button, a field, a text block — not the word's concept
    // elsewhere in the world.
    // The page is the context even when its site is not known (a long
    // address whose host the letter reader cannot read from the address
    // bar): a browser page on screen is enough, or "click on the button
    // amd64" fell back to the desktop's button and clicked the first button
    // of any kind on the screen.
    if !rc.site.is_empty() || browser_context_on_screen(g, rc) {
        // The words name a program whose own window is on screen now ("click
        // on vlc media player" with VLC open): it is that window, not a page
        // link whose title happens to have the words.
        let mut on_screen_program = false;
        if rc.on_screen.is_some() {
            let vocab = vocabulary(g);
            for p in programs_in_text(g, &tokens, &vocab) {
                if !g.is_a(&p.id, "desktop.web-browser")
                    && !not_a_program_word(&tokens, &p)
                    && rc.on_screen(&p.id)
                {
                    on_screen_program = true;
                    break;
                }
            }
        }
        if !on_screen_program
            && let Some(mut res) = page_element_resolution(g, &text, &rc.site, &tokens)
        {
            // "click the first result", "open the second link" are the
            // page's links by reading order (nth), not a link whose label
            // reads "first result".
            if page_ordinal_action(g, &mut res, &text, rc) {
                return with_semantics(g, &text, Some(res));
            }
            return Some(res);
        }
    }
    // A request that describes what a thing looks like ("click the little
    // blue rectangle", "press the orange button", "open the green round
    // button", "show me where you see the yellow circle") is about the thing
    // described: a custom look prober built on the fly from the colour,
    // shape and size, scoped by the context (the web page, the window the
    // request names, else the whole screen).
    if let Some(res) = look_resolution(Some(g), &text, &tokens, rc) {
        return with_semantics(g, &text, Some(res));
    }

    // Goal first: the longest action alias phrase in the request. Knowing the
    // action span prevents single-word action verbs ("open", "find", "scroll")
    // from accidentally matching unrelated objects whose aliases collapse to
    // that verb.
    let (mut action_id, mut action_name) = (String::new(), String::new());
    let mut action_phrase: Vec<String> = Vec::new();
    let mut action_at: isize = -1;
    let table = alias_table(g);
    for &i in &table.actions {
        let e = &table.phrases[i];
        let phrase = &e.phrase;
        let Some(at) = contains_phrase(&tokens, phrase) else {
            continue;
        };
        // "click" inside "double click" is the same words: keep the longest
        // alias; of equally long ones the earlier word is the verb ("unpack
        // the downloaded archive" is unpacking, not archiving).
        if phrase.len() > action_phrase.len()
            || (phrase.len() == action_phrase.len()
                && (action_at < 0 || (at as isize) < action_at))
        {
            action_id = e.c.id.clone();
            action_name = e.c.name.clone();
            action_phrase = phrase.clone();
            action_at = at as isize;
        }
    }

    // "discard the changes and close the editor", "close it without saving",
    // "save and close the editor": the request is a close whose words carry
    // the answer to the editor's "Save changes?" dialog — never "set" because
    // of the word "changes".
    if action_id != "act.close"
        && contains_any_token(&tokens, &["close", "closing", "quit", "exit"])
        && (contains_any_token(&tokens, &["discard", "saving", "save"])
            || contains_any_token(&tokens, &["discard"]))
        && let Some(c) = g.get("act.close")
    {
        action_id = "act.close".to_string();
        action_name = c.name.clone();
    }
    // "close the other window" closes one window (the other one), not "close
    // all other windows": a singular noun after "the other" names an instance.
    if action_id == "act.close-others" {
        let low = text.to_lowercase();
        if RE_REF_OTHER_SINGULAR.is_match(&low)
            && !low.contains("all the other")
            && !low.contains("all other")
            && let Some(c) = g.get("act.close")
        {
            action_id = c.id.clone();
            action_name = c.name.clone();
            // The alias matched "close other window" as one phrase; with
            // "the other window" the verb is only "close", so the noun has
            // to be left free to match as the object.
            let mut trimmed: Vec<String> = action_phrase.clone();
            for (i, w) in action_phrase.iter().enumerate() {
                if w == "other" || w.starts_with("other") {
                    trimmed = action_phrase[..i].to_vec();
                    break;
                }
            }
            if !trimmed.is_empty() {
                action_phrase = trimmed;
            }
        }
    }
    // Directional scroll aliases ("scroll down", "scroll up") map to the
    // primitive act.scroll with a direction parameter so they execute directly.
    if matches!(
        action_id.as_str(),
        "act.scroll-up" | "act.scroll-down" | "act.scroll-left" | "act.scroll-right"
    ) && let Some(c) = g.get("act.scroll")
    {
        action_id = c.id.clone();
        action_name = c.name.clone();
    }

    // Object: the longest alias whose words appear as a phrase in the
    // request. Any named concept may match; one that cannot be acted on by
    // itself is resolved to what provides it.
    let mut matches: Vec<Match> = Vec::new();
    for &i in &table.objects {
        let e = &table.phrases[i];
        let c = &e.c;
        let phrase = &e.phrase;
        {
            let Some(at) = contains_phrase(&tokens, phrase) else {
                continue;
            };
            // A single-word object match that sits inside the action phrase
            // (e.g. "find" in "find config.json", "open" in "open blah") is
            // the verb, not the object — except the "tab" of "close tab":
            // the tab closed is the object, routed by context (the browser's
            // tab when a browser is on screen).
            if phrase.len() == 1
                && in_action(action_at, &action_phrase, at)
                && !(action_id == "act.close-tab" && phrase[0] == "tab")
            {
                continue;
            }
            // "create a new folder": the words of the creation verb ("new
            // folder", "new file") are the verb, not the button sharing the
            // same name.
            if action_id == "act.create"
                && action_at >= 0
                && at as isize >= action_at
                && (at + phrase.len()) as isize <= action_at + action_phrase.len() as isize
            {
                continue;
            }
            // A side word of a destination ("to the right") is where the
            // thing goes, not the thing: "rights" is not the object of "move it
            // to the right".
            if matches!(action_id.as_str(), "act.move" | "act.drag" | "act.resize")
                && phrase.len() == 1
                && side_word(&phrase[0])
            {
                continue;
            }
            // Words of the text itself ("type hello world": "word" is not the
            // object typed into, it is part of what is typed).
            if matches!(action_id.as_str(), "act.type" | "act.print")
                && (c.id == "text" || c.id == "desktop.label" || c.id.starts_with("text."))
            {
                continue;
            }
            matches.push(Match {
                c: c.clone(),
                phrase: phrase.clone(),
                at,
                route: 0.0,
                exact: alias_surface_match(&raw_tokens, at, &tokenize(e.text())),
            });
        }
    }
    // "hover over X", "point at X": the preposition right after the hover
    // verb is not the thing hovered — "over" is also a calculator's divide
    // button alias, and "hover over system" must hover the System entry, not
    // the divide key of a calculator somewhere else.
    if contains_any_token(&tokens, &["hover", "hovering", "point"]) {
        matches.retain(|m| {
            if m.phrase.len() == 1
                && m.at > 0
                && hover_preposition(&m.phrase[0])
                && matches!(
                    tokens[m.at - 1].as_str(),
                    "hover" | "hovering" | "point" | "rest" | "move"
                )
            {
                false
            } else {
                true
            }
        });
    }
    // "list files but arrange them in table", "list them in columns": the
    // table (or the columns) is how the listing is laid out, not what is
    // listed — the files are the object. "table" names a concrete desktop
    // thing, so without this the later word won over "files".
    if action_id == "act.list" && matches.len() > 1 && LIST_LAYOUT_RE.is_match(&text) {
        let kept: Vec<Match> = matches
            .iter()
            .filter(|m| {
                !(m.phrase.len() == 1
                    && matches!(
                        m.phrase[0].as_str(),
                        "table" | "grid" | "tabular" | "column" | "columns" | "rows"
                    ))
            })
            .cloned()
            .collect();
        if !kept.is_empty() {
            matches = kept;
        }
    }
    let mut target: Option<Arc<Concept>> = None;
    let (mut named_part, mut named_at) = (String::new(), -1isize); // a generic part named next to its program ("terminal window")
    let mut object_phrase: Vec<String> = Vec::new();
    let mut object_at: isize = -1;
    // A key combination names its keys, not objects: in "press Control plus c"
    // the "c" is a key (it is also the alias of a concept — source code).
    let with_modifier = contains_any_token(
        &tokens,
        &[
            "ctrl", "control", "alt", "shift", "super", "win", "cmd", "meta",
        ],
    );
    let press_verb =
        !action_phrase.is_empty() && matches!(action_phrase[0].as_str(), "press" | "hit" | "push");
    // "press enter", "press escape": a named key after a press verb is a key,
    // even where some button of the screen shares the word (a calculator's
    // key marked "enter", a dialog's "enter" button).
    if press_verb && !with_modifier && action_id != "act.key" {
        matches.retain(|m| !(m.phrase.len() == 1 && key_name(&m.phrase[0]).is_some()));
    }
    // A wait has a duration, not an object: "wait for 5 minutes" is five
    // minutes of waiting, not the calculator's 5 key. A number spoken with a
    // time unit is read as the wait time and not offered as an object.
    let (mut wait_ms, mut has_wait) = (0i64, false);
    if action_id == "act.wait"
        || action_id == "act.sleep"
        || (action_id.is_empty()
            && !tokens.is_empty()
            && matches!(tokens[0].as_str(), "wait" | "sleep" | "pause"))
    {
        if let Some(ms) = wait_duration_ms(&tokens) {
            wait_ms = ms;
            has_wait = true;
            matches.retain(|m| {
                !(m.phrase.len() == 1
                    && (is_number_token(&m.phrase[0]) || is_time_unit_token(&m.phrase[0])))
            });
            if action_id.is_empty()
                && let Some(c) = g.get("act.wait")
            {
                action_id = c.id.clone();
                action_name = c.name.clone();
            }
        }
    }
    if action_id == "act.key"
        || (press_verb && with_modifier)
        || (action_id.is_empty() && with_modifier)
    {
        let keyish = |m: &Match| -> bool {
            if m.phrase.len() != 1 {
                return false;
            }
            // A letter is a key when a combination is spoken ("control plus c");
            // a lone digit after "press" is a button (a calculator's 5) unless
            // a modifier is spoken too.
            let first = m.phrase[0].as_bytes()[0];
            if normalize_key(&m.phrase[0]).is_some()
                && (!(first >= b'0' && first <= b'9') || with_modifier)
            {
                return true;
            }
            // "plus" joins a spoken combination ("control plus c"): the plus
            // button is not what is meant.
            m.phrase[0] == "plus"
                && contains_any_token(
                    &tokens,
                    &[
                        "ctrl", "control", "alt", "shift", "super", "win", "cmd", "meta",
                    ],
                )
        };
        let kept: Vec<Match> = matches.iter().filter(|m| !keyish(m)).cloned().collect();
        matches = kept;
    }
    if !matches.is_empty() {
        let is_backdrop = |id: &str| id == "display" || id == "desktop" || id == "screen";
        // Aliases shared by several concepts ("calc" is the calculator and
        // LibreOffice Calc) are routed by context: what the whole task is about
        // (pressing digits and summing → the thing with a number pad), what is on
        // screen, the prior, and what the user approved before.
        let mut ctx_phrases: Vec<Vec<String>> = matches.iter().map(|m| m.phrase.clone()).collect();
        // The action verb is not context for choosing what is acted on: "open"
        // matches the neighborhood of almost anything ("a browser opens …"),
        // which would outweigh the prior of the real object (net.browser over
        // desktop.web-browser for "open browser").
        ctx_phrases.push(action_phrase.clone());
        let ctx_tokens = context_tokens(g, &rc.whole, &ctx_phrases);
        for m in matches.iter_mut() {
            m.route = route_score(g, &m.c, &ctx_tokens, rc);
        }
        let press_like = matches!(
            action_id.as_str(),
            "act.press" | "act.click" | "act.key" | "act.double-click"
        );
        let less = |mi: &Match, mj: &Match| -> std::cmp::Ordering {
            if mi.phrase.len() != mj.phrase.len() {
                return mi.phrase.len().cmp(&mj.phrase.len()).reverse();
            }
            // Of two names found at the same word, the one written as it is
            // beats one only folded onto the word by lemmatizing: "file" names
            // the file, not the file manager (whose alias is "files").
            if mi.at == mj.at && mi.c.id != mj.c.id && mi.exact != mj.exact {
                return if mi.exact {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Greater
                };
            }
            if mi.at == mj.at && mi.c.id != mj.c.id && mi.route != mj.route {
                return mi
                    .route
                    .partial_cmp(&mj.route)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .reverse();
            }
            // Of equally long names, the one that can be acted on wins
            // ("the window ... of the screen"); concrete UI objects always
            // outrank generic backdrop words ("screen", "display", "desktop");
            // then the later one is the thing itself, the earlier one its modifier.
            // "press percent", "click the sign": a key the pixels can find
            // beats a notion sharing its name ("proportion", "percentage").
            // A number written right after a thing the request names
            // ("workspace 1", "tab 2") is that thing's own number, not a key:
            // "click workspace 1 on the panel" clicks the workspace.
            if press_like && is_press_key(g, &mi.c) != is_press_key(g, &mj.c) {
                let (key_m, other_m) = if is_press_key(g, &mi.c) {
                    (mi, mj)
                } else {
                    (mj, mi)
                };
                let owns_number = key_m.phrase.len() == 1
                    && all_digits(&key_m.phrase[0])
                    && other_m.at + other_m.phrase.len() == key_m.at;
                if !owns_number {
                    // Go: return keyM == &matches[i] — i (the first argument)
                    // sorts first when it is the key.
                    return if std::ptr::eq(key_m, mi) {
                        std::cmp::Ordering::Less
                    } else {
                        std::cmp::Ordering::Greater
                    };
                }
            }
            if mi.c.taskable != mj.c.taskable {
                return if mi.c.taskable {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Greater
                };
            }
            if is_backdrop(&mi.c.id) != is_backdrop(&mj.c.id) {
                return if !is_backdrop(&mi.c.id) {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Greater
                };
            }
            mi.at.cmp(&mj.at).reverse()
        };
        matches.sort_by(|a, b| less(a, b));
        let mut target_c = matches[0].c.clone();
        object_phrase = matches[0].phrase.clone();
        object_at = matches[0].at as isize;
        for m in &matches {
            if m.phrase.len() == object_phrase.len()
                && m.c.id != target_c.id
                && g.is_a(&m.c.id, &target_c.id)
            {
                target_c = m.c.clone();
                object_phrase = m.phrase.clone();
                object_at = m.at as isize;
            }
        }
        // "select an icon of the folder": when an icon is explicitly named alongside
        // what it represents (folder/file/program), a click/select acts on the icon.
        if matches!(
            action_id.as_str(),
            "act.select" | "act.click" | "act.right-click" | "act.double-click"
        ) {
            for m in &matches {
                if m.c.id == C_ICON && target_c.id != C_ICON && (m.at as isize) < object_at {
                    target_c = m.c.clone();
                    object_phrase = m.phrase.clone();
                    object_at = m.at as isize;
                    break;
                }
            }
        }
        // "<program> window" ("close the terminal window", "maximize the
        // firefox window"): the program is what the request is about and the
        // window is its part through which it is done. The generic word next
        // to a named program does not replace the program (otherwise "close
        // the right terminal window" is read as "close the right window").
        if target_c.id == C_WINDOW || target_c.id == "desktop.dialog" {
            for m in &matches {
                if m.c.id == target_c.id || !g.is_a(&m.c.id, "program") {
                    continue;
                }
                if (m.at + m.phrase.len()) as isize == object_at
                    || (object_at + object_phrase.len() as isize) == m.at as isize
                {
                    named_part = target_c.id.clone();
                    named_at = object_at;
                    target_c = m.c.clone();
                    object_phrase = m.phrase.clone();
                    object_at = m.at as isize;
                    break;
                }
            }
        }
        // An action alias that stole the start of the object's own name is
        // not the action: "change the desktop background" is not "change
        // desktop" (switch workspace) followed by "background" — the object's
        // name ("desktop background") runs past the action phrase. The action
        // is read again from the aliases that do not overlap the object.
        if !object_phrase.is_empty()
            && !action_phrase.is_empty()
            && action_at < object_at + object_phrase.len() as isize
            && object_at < action_at + action_phrase.len() as isize
            && object_at + object_phrase.len() as isize > action_at + action_phrase.len() as isize
        {
            let (mut re_id, mut re_name, mut re_at) = (String::new(), String::new(), -1isize);
            let mut re_phrase: Vec<String> = Vec::new();
            for &i in &table.actions {
                let e = &table.phrases[i];
                let phrase = &e.phrase;
                let Some(at) = contains_phrase(&tokens, phrase) else {
                    continue;
                };
                if (at as isize) < object_at + object_phrase.len() as isize
                    && object_at < (at + phrase.len()) as isize
                {
                    continue; // it would take words of the object's name
                }
                if phrase.len() > re_phrase.len() {
                    re_id = e.c.id.clone();
                    re_name = e.c.name.clone();
                    re_phrase = phrase.clone();
                    re_at = at as isize;
                }
            }
            if !re_id.is_empty() {
                action_id = re_id;
                action_name = re_name;
                action_phrase = re_phrase;
                action_at = re_at;
            }
        }
        target = Some(target_c);
    }

    // "<name> submenu" ("settings submenu", "open the settings submenu"): the
    // word "submenu" names the kind of surface, the name next to it the entry
    // that opens it inside the open menu. The entry is the target (never the
    // generic "submenu"), and a submenu with no verb said is opened — the
    // affordance of a menu to close must not turn it into closing the menu.
    let mut submenu_entry = false;
    let mut reason_override = String::new();
    let si = index_token(&tokens, "submenu");
    if si >= 0 {
        let mut qual: Vec<String> = Vec::new();
        for (i, w) in tokens.iter().enumerate() {
            if i as isize == si || in_action(action_at, &action_phrase, i) {
                continue;
            }
            qual.push(w.clone());
        }
        if action_id.is_empty() || action_id == "act.open" || action_id == "act.click" {
            if action_id.is_empty()
                && let Some(c) = g.get("act.open")
            {
                action_id = c.id.clone();
                action_name = c.name.clone();
            }
            submenu_entry = true;
            if let Some(entry) = entry_named(g, &qual, rc, &vocab) {
                target = Some(entry.clone());
                reason_override = format!("the {} entry of the open menu", entry.name);
            }
        }
    }

    // A tab in a browser's context is the browser's tab ("close the tab"
    // with a browser open), and closing a browser tab is act.close-tab
    // (Ctrl+W / its close button) — never closing the browser window.
    let tab_ctx = browser_context_on_screen(g, rc);
    if let Some(t) = &target
        && matches!(t.id.as_str(), "desktop.tab" | "ui.tab" | "net.browser-tab")
        && tab_ctx
        && let Some(c) = g.get("browser.tab")
    {
        target = Some(c);
        reason_override = "the tab of the browser open now (browser tab)".to_string();
    }
    if action_id == "act.close"
        && let Some(t) = &target
        && (t.id == "browser.tab"
            || g.is_a(&t.id, "browser.tab")
            || (t.id == "desktop.tab" && tab_ctx))
        && let Some(c) = g.get("act.close-tab")
    {
        action_id = c.id.clone();
        action_name = c.name.clone();
    }
    // "close three tabs", "close the previous three tabs": several tabs of the
    // browser's strip — the count is read from the strip and that many tabs are
    // closed (the active one, or the ones before it for "previous"); the
    // browser's state is not a window count to close.
    let (mut tab_count, mut tab_previous) = (0i64, false);
    if action_id == "act.close"
        && let Some(t) = &target
        && (t.id == "browser.state" || g.is_a(&t.id, "browser.state"))
        && contains_any_token(&tokens, &["tab", "tabs"])
        && let Some(tc) = g.get("browser.tab")
    {
        target = Some(tc);
        reason_override = "the tabs on the browser's tab strip".to_string();
        if let Some(c) = g.get("act.close-tab") {
            action_id = c.id.clone();
            action_name = c.name.clone();
        }
        let n = extract_count(&tokens);
        if n > 0 {
            tab_count = n;
        }
        if contains_any_token(
            &tokens,
            &[
                "previous",
                "preceding",
                "earlier",
                "first",
                "left",
                "before",
            ],
        ) {
            tab_previous = true;
        }
    }
    // "switch to the terminal window", "focus the file manager": going to
    // another open window is the window switcher's act.switch-window on the
    // thing named (its window), not "enabling" it — "switch on" folds to the
    // same word "switch".
    if let Some(t) = &target
        && contains_any_token(&tokens, &["switch", "focus", "activate", "bring"])
        && matches!(
            action_id.as_str(),
            "act.enable" | "act.select" | "act.click" | ""
        )
        && (g.is_a(&t.id, "program")
            || t.id == C_WINDOW
            || t.id == "desktop.window"
            || named_part == C_WINDOW)
        && let Some(c) = g.get("act.switch-window")
    {
        action_id = c.id.clone();
        action_name = c.name.clone();
        reason_override = format!("switch to the {} window", t.name);
    }

    // Keys are named by the request only for key goals, for a bare key
    // ("press escape") or when "press" has no object to press.
    let (mut key, mut mods) = (String::new(), Vec::<String>::new());
    let mut key_at: isize = -1;
    let mut key_wanted = action_id == "act.key" || action_id.is_empty() || with_modifier;
    if !key_wanted
        && target.is_none()
        && !action_phrase.is_empty()
        && matches!(action_phrase[0].as_str(), "press" | "hit" | "push")
    {
        key_wanted = true;
    }
    if key_wanted {
        // Spoken combinations: "control plus c", "ctrl and shift and n", "alt + f4":
        // a modifier word is collected, "plus"/"and"/"+" only joins, the next
        // key token completes the combination.
        let mut spoken: Vec<String> = Vec::new();
        for (i, tok) in tokens.iter().enumerate() {
            if target.is_some()
                && object_at >= 0
                && (i as isize) >= object_at
                && (i as isize) < object_at + object_phrase.len() as isize
            {
                continue;
            }
            if action_id == "act.key" && in_action(action_at, &action_phrase, i) {
                continue;
            }
            if tok == "plus" || tok == "and" {
                continue;
            }
            if let Some(m) = key_name(tok)
                && is_modifier_key(m)
            {
                spoken.push(m.to_string());
                continue;
            }
            if let Some((k, m)) = normalize_key(tok) {
                let mut all = spoken.clone();
                all.extend(m);
                key = k;
                mods = all;
                key_at = i as isize;
                break;
            }
        }
        if key.is_empty() && !spoken.is_empty() {
            // "press the win key": the modifier itself is the key.
            key = spoken[spoken.len() - 1].clone();
            mods = spoken[..spoken.len() - 1].to_vec();
            key_at = -1;
        }
        mods = uniq(&mods);
    }
    if !key.is_empty()
        && (action_id.is_empty()
            || (action_id == "act.move"
                && !action_phrase.is_empty()
                && action_phrase[0] == "shift"))
    {
        // A combination is a key action even where a joiner word doubles as
        // an action word ("ctrl and shift and n": "shift" moves nothing here).
        if let Some(c) = g.get("act.key") {
            action_id = c.id.clone();
            action_name = c.name.clone();
        }
    } else if !key.is_empty()
        && action_id == "act.click"
        && target.is_none()
        && let Some(c) = g.get("act.key")
    {
        action_id = c.id.clone();
        action_name = c.name.clone();
    }

    let mut params: HashMap<String, Value> = HashMap::new();
    // "<action> the <key> button on the <program>" ("click the 4 button
    // on the calculator", "press the sqrt button on the calculator"): the
    // key is what is acted on and the program is where it is — the
    // program's name at the end of the request must not take it (nor the
    // generic "button"). Only a key named as a key ("the 4 button", "the
    // sqrt key") counts: a count ("open two instances of calc") is not
    // the 2 key, and nothing is opened by a key.
    if !action_id.is_empty()
        && action_id != "act.open"
        && let Some(t) = &target
        && (g.is_a(&t.id, "program") || t.id == "desktop.button" || t.id == "desktop.press-button")
    {
        let mut generic_at: isize = -1;
        if t.id == "desktop.button" || t.id == "desktop.press-button" {
            generic_at = object_at;
        }
        let is_key_word =
            |i: usize| i < tokens.len() && matches!(tokens[i].as_str(), "button" | "key" | "keys");
        let mut key_m: Option<&Match> = None;
        let mut prog_m: Option<&Match> = None;
        for m in matches.iter() {
            if m.c.id == "desktop.button"
                || m.c.id == "desktop.press-button"
                || m.at as isize == generic_at
            {
                continue;
            }
            if is_press_key(g, &m.c) {
                if is_key_word(m.at + m.phrase.len()) && key_m.is_none_or(|k| m.at > k.at) {
                    key_m = Some(m);
                }
            } else if prog_m.is_none() && g.is_a(&m.c.id, "program") {
                prog_m = Some(m);
            }
        }
        if let Some(km) = key_m {
            let prog: Option<Arc<Concept>> = match prog_m {
                Some(p) => Some(p.c.clone()),
                None => {
                    if g.is_a(&t.id, "program") {
                        Some(t.clone())
                    } else {
                        None
                    }
                }
            };
            if let Some(p) = &prog {
                params.insert("in".to_string(), Value::String(p.id.clone()));
            }
            reason_override = format!(
                "the {} of the {} (named on it)",
                km.c.name,
                prog_name(prog.as_deref())
            );
            target = Some(km.c.clone());
            object_phrase = km.phrase.clone();
            object_at = km.at as isize;
        }
    }
    if tab_count > 0 {
        params.insert("count".to_string(), Value::from(tab_count));
    }
    if tab_previous {
        params.insert("previous".to_string(), Value::Bool(true));
    }
    if has_wait && wait_ms > 0 {
        params.insert("ms".to_string(), Value::from(wait_ms));
    }
    if !named_part.is_empty() {
        params.insert("part".to_string(), Value::String(named_part.clone()));
    }
    if submenu_entry {
        params.insert("menuEntry".to_string(), Value::Bool(true));
        params.insert("submenu".to_string(), Value::Bool(true));
    }
    if action_id == "act.move" && contains_any_token(&tokens, &["hover", "hovering", "point"]) {
        params.insert("hover".to_string(), Value::Bool(true));
    }
    if action_id == "act.scroll" {
        for w in &tokens {
            if matches!(w.as_str(), "up" | "down" | "left" | "right") {
                params.insert("direction".to_string(), Value::String(w.clone()));
                break;
            }
        }
        // The speed words come from the request as written: the typo fixer
        // has no use for "very" and may fold it onto a word it knows.
        let sp = scroll_speed(&tokenize(&text.to_lowercase()));
        if !sp.is_empty() {
            params.insert("speed".to_string(), Value::String(sp));
        }
    }
    if !key.is_empty() {
        params.insert("key".to_string(), Value::String(key.clone()));
        if !mods.is_empty() {
            params.insert(
                "mods".to_string(),
                Value::Array(mods.iter().map(|m| Value::String(m.clone())).collect()),
            );
        }
    }
    // "make the background black" is setting, not creating: when the thing
    // cannot be made but can be set, the goal is set.
    if action_id == "act.create"
        && let Some(t) = &target
        && !affords(g, &t.id, "act.create")
        && affords(g, &t.id, "act.set")
        && let Some(c) = g.get("act.set")
    {
        action_id = c.id.clone();
        action_name = c.name.clone();
    }
    // "change the desktop background to red": the words name a property of
    // the background, not a switch to another workspace — the action alias
    // "change desktop" must not hijack a request whose object is the
    // background/wallpaper and whose value is a color or a state.
    if action_id == "act.switch-workspace"
        && let Some(t) = &target
        && (t.id == "background" || t.id == "desktop.wallpaper")
        && named_property(g, &tokens, &vocab, Some(t.as_ref())).is_some()
        && let Some(c) = g.get("act.set")
    {
        action_id = c.id.clone();
        action_name = c.name.clone();
    }
    // A property request ("change the background to orange", "change
    // background to random color"): the value is a property concept named
    // in the request (a color, a state), or "random" — a colour picked when
    // the command runs. The property is the value's kind in the graph
    // (color, state).
    if action_id == "act.set" {
        if let Some(value) = named_property(g, &tokens, &vocab, target.as_deref()) {
            let property = match value.id.find('.') {
                Some(i) => value.id[..i].to_string(),
                None => "state".to_string(),
            };
            params.insert("property".to_string(), Value::String(property));
            params.insert("value".to_string(), Value::String(value.id.clone()));
        } else if random_color_requested(&tokens, g, target.as_deref()) {
            params.insert("property".to_string(), Value::String("color".to_string()));
            params.insert("value".to_string(), Value::String("random".to_string()));
        }
    }

    // Where the thing to act on is ("the window at the top left corner",
    // "the menu on the left", "close all windows at the left side"): skip for
    // drag/move where "left side" names the destination, not which instance.
    if action_id != "act.drag" && action_id != "act.move" {
        let where_ = location_of(&tokens);
        if !where_.is_empty() {
            params.insert("where".to_string(), Value::String(where_));
        }
    } else {
        let side = qualifier_side(&tokens);
        if !side.is_empty() {
            // "move the left calculator window to the right side": "the left
            // calculator window" picks which window; "to the right side" is where
            // it goes.
            params.insert("where".to_string(), Value::String(side));
        }
    }

    // A destination for moving ("to the top-left corner", "to 500 300",
    // "right by 200", "up"): the window's corner goes there.
    if matches!(action_id.as_str(), "act.drag" | "act.move" | "act.resize") {
        for (k, v) in destination(&tokens) {
            if params.contains_key("width") && (k == "toX" || k == "toY") {
                continue; // "to 717 by 407" is a size, not a point
            }
            params.insert(k, v);
        }
        // A bare side ("to the right") is the middle of that side — unless the
        // destination names a corner ("to the bottom right") or an amount ("to
        // the left on 300 pixels", "to the right by 1/4 of the screen"),
        // which is a shift, not a place.
        let named = params.contains_key("corner");
        let mut amount = false;
        for w in &tokens {
            if pixel_count(w).is_some() || frac_token_value(w).is_some() {
                amount = true;
            }
        }
        if !named
            && !amount
            && let Some(side) = towards_side(&text)
        {
            params.insert(
                "corner".to_string(),
                Value::String(format!("{side}-center")),
            );
            params.remove("dx");
            params.remove("dy");
        }
        // "where there is space", "where it's empty", "where entropy is low":
        // the window is placed in the free, quiet part of the named side, not
        // on top of another window.
        if free_place || free_place_requested(&text) {
            params.insert("free".to_string(), Value::Bool(true));
        }
    }
    // "to 717 by 407", "to 717 407", "717x407": two numbers are a size for
    // resizing and a point for moving.
    if action_id == "act.resize" {
        let (x, y) = (param_i64(&params, "toX"), param_i64(&params, "toY"));
        if params.contains_key("toX") && params.contains_key("toY") && x > 0 && y > 0 {
            params.insert("width".to_string(), Value::from(x));
            params.insert("height".to_string(), Value::from(y));
            params.remove("toX");
            params.remove("toY");
        }
        if let Some(m) = SIZE_RE.captures(&text) {
            params.insert(
                "width".to_string(),
                Value::from(atoi(m.get(1).map_or("", |g| g.as_str()))),
            );
            params.insert(
                "height".to_string(),
                Value::from(atoi(m.get(2).map_or("", |g| g.as_str()))),
            );
            params.remove("toX");
            params.remove("toY");
        }
    }

    // Text to type: the quoted phrase, or the words that are neither object
    // nor action nor key.
    let mut leftovers: Vec<String> = Vec::new();
    for (i, tok) in tokens.iter().enumerate() {
        if let Some(t) = &target
            && !t.id.is_empty()
            && object_at >= 0
            && (i as isize) >= object_at
            && (i as isize) < object_at + object_phrase.len() as isize
        {
            continue;
        }
        if named_at >= 0 && i as isize >= named_at && (i as isize) < named_at + 1 {
            continue; // the part word ("window") belongs to the object
        }
        if in_action(action_at, &action_phrase, i) || i as isize == key_at {
            continue;
        }
        // What is typed is kept as written ("world" is not folded to "word").
        let tok = if raw_tokens.len() == tokens.len() {
            raw_tokens[i].clone()
        } else {
            tok.clone()
        };
        leftovers.push(tok);
    }
    if action_id == "act.type" {
        let q = quoted_text(&text);
        if !q.is_empty() {
            params.insert("text".to_string(), Value::String(q));
        } else if let Some(m) = RE_TYPE_COLON.captures(&text) {
            // "type: buy milk and eggs": what follows the colon is the text.
            params.insert(
                "text".to_string(),
                Value::String(m.get(1).map_or("", |g| g.as_str()).trim().to_string()),
            );
            params.insert("typed".to_string(), Value::Bool(true));
        } else if !leftovers.is_empty() {
            params.insert("text".to_string(), Value::String(leftovers.join(" ")));
        }
    }
    if action_id == "act.create" {
        // The name of the thing to make: preserve original case and filename
        // characters (hyphens, underscores, dots) from the raw request.
        let name = extract_create_name(&text);
        if !name.is_empty() {
            params.insert("name".to_string(), Value::String(name));
        }
        let path = extract_path(&text);
        if !path.is_empty() {
            params.insert("path".to_string(), Value::String(path));
        }
        // "create a new folder" should not treat "new" as an unknown leftover.
        if target.is_none() && contains_any_token(&tokens, &["folder", "dir", "directory", "mkdir"])
        {
            target = g.get("folder");
        }
        if target.is_none() && contains_any_token(&tokens, &["file", "mkfile", "touch"]) {
            target = g.get("file");
        }
    }
    // A path written out in the request ("delete the file /root/junk.txt",
    // "open /root/shopping.txt in a text editor", "copy /root/a.txt to
    // /root/backup/") names what the action is about, not a concept.
    if str_param(&params, "path").is_empty() && file_object_action(&action_id) {
        let lit = literal_path(&text);
        if !lit.is_empty() {
            params.insert("path".to_string(), Value::String(lit));
        } else {
            let ep = extract_path(&text);
            if !ep.is_empty() {
                params.insert("path".to_string(), Value::String(ep));
            }
        }
    }
    // A file named in the request ("delete the file junk.txt", "save the
    // file notes.txt"): its name is the thing the action is about when no
    // path was written.
    if !params.contains_key("name") && !action_id.is_empty() && action_id != "act.type" {
        let p = str_param(&params, "path");
        if (p.is_empty() || path_looks_like_dir(&p))
            && contains_any_token(&tokens, &["file", "files", "document", "documents"])
        {
            let name = file_name_in(&text);
            if !name.is_empty() {
                params.insert("name".to_string(), Value::String(name));
            }
        }
    }
    // Where a file is put ("rename /root/a.txt to /root/b.txt", "copy
    // /root/a.txt to /root/backup/"): the path after to/into/as.
    if matches!(
        action_id.as_str(),
        "act.rename" | "act.move" | "act.copy" | "act.save" | "act.save-as"
    ) && let Some(m) = RE_TO_PATH.captures(&text)
    {
        params.insert(
            "to".to_string(),
            Value::String(
                m.get(1)
                    .map_or("", |g| g.as_str())
                    .trim_end_matches(['.', ',', ';', ':'])
                    .to_string(),
            ),
        );
    }
    // A path literal with a file action names the thing when no other object
    // was named ("copy /root/keep.txt to /root/backup/", "go to /tmp/tht123"):
    // the file it names, or the folder it names when it has no extension.
    if target.is_none() && !action_id.is_empty() && action_id != "act.type" {
        let p = str_param(&params, "path");
        if !p.is_empty() {
            let target_id = if path_looks_like_dir(&p) {
                "folder"
            } else {
                "file"
            };
            target = g.get(target_id);
        }
    }
    // Count for actions that can apply to N instances ("close 3 windows",
    // "close two tabs", "minimize 2 windows", "open 3 calculators").
    if matches!(
        action_id.as_str(),
        "act.close" | "act.minimize" | "act.open"
    ) {
        let n = extract_count(&tokens);
        if n > 0 {
            params.insert("count".to_string(), Value::from(n));
        }
    }
    // "print hello world" is typing when there is text to print; "print" alone
    // is the program's print command (Ctrl+P).
    if action_id == "act.print" {
        let q = quoted_text(&text);
        if !q.is_empty() {
            leftovers = vec![q];
        }
        if !leftovers.is_empty()
            && let Some(c) = g.get("act.type")
        {
            action_id = c.id.clone();
            action_name = c.name.clone();
            params.insert("text".to_string(), Value::String(leftovers.join(" ")));
            params.insert("typed".to_string(), Value::Bool(true));
        }
    }
    // Search / find requests ("find config.json in file system", "locate *.go in /tmp").
    if action_id == "act.find" || action_id == "act.search" {
        let q = extract_search_query(&text);
        if !q.is_empty() {
            params.insert("query".to_string(), Value::String(q));
        }
        let path = extract_path(&text);
        if !path.is_empty() {
            params.insert("path".to_string(), Value::String(path));
        }
        // A question or a search "on the web" ("search what is vlc", "google
        // X", "search online for ...") is looked up in the browser on the web,
        // not on this computer's disk: only a file or folder name is a disk
        // search. The search engine's page is what the browser is shown.
        let mut q = str_param(&params, "query");
        if q.is_empty() || carries_web_words(&q) {
            // "google what is thunar", "search the web for vlc": the words
            // after the verb are the query — never the "web for" that the
            // generic query extraction keeps ("web for vlc").
            let mut rest = text.trim().to_string();
            for lead in [
                "google",
                "search the web for",
                "search the web",
                "search online for",
                "search online",
                "look up",
                "search for",
                "search",
                "look for",
            ] {
                if rest.len() >= lead.len() && rest[..lead.len()].eq_ignore_ascii_case(lead) {
                    rest = rest[lead.len()..]
                        .trim()
                        .trim_start_matches([' ', ':', ',', '.', '-'])
                        .trim()
                        .to_string();
                    break;
                }
            }
            if !rest.is_empty()
                && (q.is_empty() || web_search_wanted(&text, &rest, params.get("path")))
            {
                q = rest;
                params.insert("query".to_string(), Value::String(q.clone()));
            }
        }
        // A request whose other clause names a website ("search for linux
        // kernel and open the official website") is a web search: the
        // results are where that website is found.
        let web_whole = !rc.whole.is_empty()
            && rc.whole != text
            && mentions_website(&rc.whole)
            && params.get("path").is_none();
        if !q.is_empty() && (web_search_wanted(&text, &q, params.get("path")) || web_whole) {
            params.insert("web".to_string(), Value::Bool(true));
            if let Some(c) = g.get("desktop.web-browser") {
                target = Some(c);
                reason_override = format!(
                    "a web search for {q:?} in the browser (not a search of this computer's disk)"
                );
            }
        }
    }
    // Launching/opening a program that is not in the concept graph yet
    // ("launch spotify", "open nonexistentapp", "start app foobar"): keep the
    // raw program name so the thinking loop can check if it is installed.
    if matches!(action_id.as_str(), "act.open" | "act.run")
        && target.as_ref().is_none_or(|t| t.id == "program")
    {
        let prog = extract_unknown_program(&text, &action_phrase);
        if !prog.is_empty() {
            params.insert("name".to_string(), Value::String(prog));
            params.insert("unknownProgram".to_string(), Value::Bool(true));
        }
    }

    // A named thing on the web page a browser shows ("click on About" while
    // a site is open): the words pick something in the page's content — a
    // link, a button, a line of text — never a tab of the browser's own
    // strip (the tab bar is chrome, the page is what the person is looking
    // at). The page-text prober reads the page and finds the words' box.
    // A program the request names ("click on vlc media player") that is not
    // on screen while a browser shows a page is words on the page, not the
    // program: the page is what the person is looking at.
    let program_off_screen = target
        .as_ref()
        .is_some_and(|t| g.is_a(&t.id, "program") && !rc.on_screen(&t.id));
    // A request that says "tab" means the browser's tab strip, not the page:
    // "click on the tab with wikipedia" is the strip's tab (browserTabRequest
    // keeps the selector), never a "Wikipedia" link of the page.
    if matches!(action_id.as_str(), "act.click" | "act.double-click")
        && browser_context_on_screen(g, rc)
        && !contains_any_token(&tokens, &["tab", "tabs"])
        && target.as_ref().is_none_or(|t| {
            page_chrome_target(g, &t.id) || page_content_target(g, &t.id) || program_off_screen
        })
        && let Some(link_c) = g.get("web.page.link")
    {
        let mut sel: Vec<String> = Vec::new();
        for tok in &tokens {
            if action_words().contains(tok) || chrome_word(tok) || page_word(tok) {
                continue;
            }
            sel.push(tok.clone());
        }
        if !sel.is_empty() {
            let joined = sel.join(" ");
            params.insert("select".to_string(), Value::String(joined.clone()));
            params.insert("query".to_string(), Value::String(joined.clone()));
            if !rc.site.is_empty() {
                params.insert("site".to_string(), Value::String(rc.site.clone()));
            }
            target = Some(link_c);
            reason_override = format!(
                "the text {joined:?} on the page the browser shows (page content, not the browser's tabs)"
            );
        }
    }

    // No object: the whole display is what the action is about. Typing into
    // nothing in particular without a quoted text is not a task.
    if target.is_none() && action_id == "act.set" {
        target = g.get("desktop"); // "make it orange": the desktop is what is on screen
    }
    if target.is_none() {
        if action_id.is_empty() && key.is_empty() {
            return None;
        }
        if action_id == "act.type"
            && !params.contains_key("typed")
            && (!params.contains_key("text") || quoted_text(&text).is_empty())
        {
            return None;
        }
        target = g.get("display");
        if target.is_none() {
            return None;
        }
    }
    let target = target?; // set above

    let mut conf = 0.9f64;
    if action_id.is_empty() {
        match primary_affordance(g, &target.id) {
            Some((id, name)) => {
                action_id = id;
                action_name = name;
                conf = 0.7;
            }
            None => return None,
        }
    }
    if action_id == "act.type" && !params.contains_key("text") && !action_phrase.is_empty() {
        // Nothing to type: "enter" alone means pressing the Enter key.
        if action_phrase[0] == "enter"
            && let Some(k) = key_name("enter")
        {
            action_id = "act.key".to_string();
            action_name = "key".to_string();
            params.insert("key".to_string(), Value::String(k.to_string()));
        }
    }
    let mut reason = "whole display".to_string();
    if !reason_override.is_empty() {
        reason = reason_override.clone();
    }
    let mut act_on = target.id.clone();
    // Something that cannot be acted on by itself is reached through what
    // provides it ("open my files" → the file manager shows files) or, when
    // nothing provides it, through the nearest kind that can be acted on.
    // A named, actionable concept is kept as named even when no way for the
    // goal is known yet ("set the wallpaper to blue" stays the wallpaper).
    // A filesystem search ("find config.json in file system") or selecting an
    // icon/folder on screen stays on that target rather than opening a provider.
    let mut target = target;
    let is_find_query =
        (action_id == "act.find" || action_id == "act.search") && params.get("query").is_some();
    if !is_find_query
        && action_id != "act.select"
        && (!target.taskable
            || (!action_id.is_empty()
                && action_id != "act.set"
                && !affords(g, &target.id, &action_id)
                && provider_of(g, &target, &action_id).is_some()))
    {
        if let Some(provider) = provider_of(g, &target, &action_id) {
            reason = format!("{} is provided by {}", target.name, provider.name);
            target = provider;
            // Saving (or typing into) a file goes through the program that
            // shows it: "save the file" is Ctrl+S in the text editor's window,
            // not an action on the word "file" on screen.
            if matches!(action_id.as_str(), "act.save" | "act.save-as" | "act.type") {
                act_on = target.id.clone();
            }
        } else if !target.taskable {
            for cid in g.ancestors(&target.id) {
                if let Some(c) = g.get(&cid)
                    && c.taskable
                {
                    reason = format!("{} is a kind of {}", target.name, c.name);
                    target = c;
                    break;
                }
            }
            // The kind itself may be shown by a program (a folder by the file
            // manager): the request is about that program.
            if let Some(provider) = provider_of(g, &target, &action_id) {
                reason += &format!(", which is shown by {}", provider.name);
                target = provider;
            }
        }
    }
    // The named concept may be what the action should produce rather than
    // what it is done to ("right click context menu"): the concept it is
    // expected from becomes what is acted on.
    if !action_id.is_empty()
        && (!is_primitive(&action_id) || !g.in_(&target.id, REL_EXPECT).is_empty())
    {
        let mut sources: Vec<String> = Vec::new();
        for m in &matches {
            if m.c.id == target.id {
                continue;
            }
            if expects_after(g, &m.c.id, &target.id, &action_id) {
                sources.push(m.c.id.clone());
            }
        }
        // With no other distinct object named, the named concept is the
        // result the action should produce somewhere it is expected from.
        // Another object named elsewhere in the request makes the named
        // concept the object, not the result ("open the menu and click the
        // icon"); words inside its own name ("app" in "app menu") do not.
        let mut distinct = 0;
        for m in &matches {
            if m.c.id == target.id || g.is_a(&m.c.id, &target.id) || g.is_a(&target.id, &m.c.id) {
                continue;
            }
            if object_at >= 0
                && (m.at as isize) >= object_at
                && (m.at as isize) < object_at + object_phrase.len() as isize
            {
                continue;
            }
            // Only something a request can be about counts as another
            // object; notions met on the way ("context", "rights") do not.
            if !m.c.taskable {
                continue;
            }
            distinct += 1;
        }
        if sources.is_empty() && distinct == 0 {
            // Anything that expects a menu after an open produces "a menu":
            // the applications button expects the applications menu.
            for e in g.edges() {
                if e.relation != REL_EXPECT
                    || e.from == target.id
                    || (e.to != target.id && !g.is_a(&e.to, &target.id))
                {
                    continue;
                }
                for a in e.meta_strings("after") {
                    if a == action_id && !contains_string(&sources, &e.from) {
                        sources.push(e.from.clone());
                    }
                }
            }
        }
        if DEBUG_RESOLVE {
            let ids: Vec<String> = matches
                .iter()
                .map(|m| format!("{}@{}[{}]", m.c.id, m.at, m.c.kind))
                .collect();
            logf(&format!(
                "inversion: target={} action={} distinct={} sources={:?} matches={:?} objectAt={} objectPhrase={:?}",
                target.id, action_id, distinct, sources, ids, object_at, object_phrase
            ));
        }
        if !sources.is_empty() {
            act_on = sources[0].clone();
            if let Some(c) = g.get("desktop")
                && contains_string(&sources, &c.id)
            {
                act_on = c.id.clone(); // nothing else was named: the desktop itself is where it is done
            }
            if g.get(&act_on).is_some() {
                reason += &format!(
                    "; {} is what the {} should produce",
                    target.name, action_name
                );
            }
        }
    }
    if !object_phrase.is_empty()
        && reason_override.is_empty()
        && !reason.contains("provided by")
        && !reason.contains("kind of")
    {
        reason = format!(
            "object {:?} via alias {:?}",
            target.name,
            object_phrase.join(" ")
        );
    }
    let mut res = Resolution {
        concept_id: target.id.clone(),
        concept_name: target.name.clone(),
        action_id,
        action_name,
        by: String::new(),
        confidence: conf,
        tokens,
        reason,
        params,
        act_on,
        question: None,
        semantics: None,
    };
    res.question = parse_question(&text, &target.id, &target.name);
    // A request to read a file's contents ("show me the contents of
    // /root/greeting.txt", "cat notes.txt") is reading THAT file: the file is
    // the target and its path the parameter, whatever the words would
    // otherwise resolve to (the file manager's listing).
    if let Some(q) = &res.question
        && q.kind == "file"
    {
        if let Some(c) = g.get("file") {
            res.concept_id = c.id.clone();
            res.concept_name = c.name.clone();
        }
        res.action_id = "act.read".to_string();
        res.action_name = "read".to_string();
        res.act_on = res.concept_id.clone();
        res.reason = "read the file's contents".to_string();
        let p = q.query.trim();
        if !p.is_empty() {
            res.params
                .insert("path".to_string(), Value::String(p.to_string()));
        }
    }
    if active_window_action(g, &mut res, &text) {
        return with_semantics(g, &text, Some(res));
    }
    if resize_adjective(g, &mut res, &text) {
        return with_semantics(g, &text, Some(res));
    }
    if workspace_action(g, &mut res, &text) {
        return with_semantics(g, &text, Some(res));
    }
    filesystem_resolution(g, &text, &res.tokens.clone(), &mut res, rc);
    page_ordinal_action(g, &mut res, &text, rc);
    browser_tab_action(g, &mut res, &text, rc);
    if workspace_destination_action(g, &mut res, &text) {
        return with_semantics(g, &text, Some(res));
    }
    if browser_tab_request(g, &mut res, &text, rc) {
        return with_semantics(g, &text, Some(res));
    }
    if geometry_action(g, &mut res, &text) {
        return with_semantics(g, &text, Some(res));
    }
    with_semantics(g, &text, Some(res))
}

/// withSemantics attaches the semantic reading of the request to a resolution:
/// what kind of message it is, the roles its words play, what it refers to and
/// what is worth remembering. The frame never re-resolves the request, so the
/// resolver stays linear.
pub fn with_semantics(g: &Graph, text: &str, res: Option<Resolution>) -> Option<Resolution> {
    let mut res = res?;
    if res.semantics.is_none() {
        res.semantics = Some(Box::new(semantics_for_resolution(g, text, &res)));
    }
    Some(res)
}

/// progName is the program's name for a reason, or "the program" when none.
fn prog_name(c: Option<&Concept>) -> String {
    match c {
        Some(c) if !c.name.is_empty() => c.name.clone(),
        _ => "the program".to_string(),
    }
}

/// isPressKey reports whether a concept is a key or button the pixels find on
/// screen (a calculator's key, a dialog's button) — the thing "press" or
/// "click" acts on when a notion shares its name.
pub fn is_press_key(g: &Graph, c: &Concept) -> bool {
    c.id == "desktop.button"
        || c.id == "desktop.press-button"
        || g.is_a(&c.id, "desktop.press-button")
        || g.is_a(&c.id, "desktop.button")
}

/// pageOrdinalAction routes "open the first result", "click the second
/// result", "open the 3rd link" to the links of the page the browser shows:
/// the ordinal picks the row in reading order. "result" alone is the
/// terminal's output concept — with a page open, the results of a search are
/// the links on that page. It rewrites `res` in place and reports whether it
/// did.
pub fn page_ordinal_action(
    g: &Graph,
    res: &mut Resolution,
    text: &str,
    rc: &ResolveContext,
) -> bool {
    if res.question.is_some() || !browser_context_on_screen(g, rc) {
        return false;
    }
    if !matches!(
        res.action_id.as_str(),
        "act.open" | "act.click" | "act.follow" | ""
    ) {
        return false;
    }
    // The words as written: the tokenizer folds some ordinals into measure
    // words ("third" -> "f333"), so the ordinal is read from the plain words.
    let words: Vec<String> = text
        .to_lowercase()
        .split_whitespace()
        .map(|w| {
            w.trim_matches(['.', ',', ';', ':', '!', '?', '(', ')'])
                .to_string()
        })
        .collect();
    let has = |want: &[&str]| words.iter().any(|t| want.contains(&t.as_str()));
    // A tab, a window or a workspace has its own place: those ordinals are
    // not page rows.
    if has(&[
        "tab",
        "tabs",
        "window",
        "windows",
        "workspace",
        "desktop",
        "menu",
        "icon",
        "icons",
        "button",
        "field",
    ]) {
        return false;
    }
    let names = has(&[
        "result", "results", "hit", "hits", "entry", "entries", "link", "links", "match",
        "matches", "one",
    ]);
    if !names {
        return false;
    }
    let mut nth: i64 = 0;
    let ordinals: &[(&str, i64)] = &[
        ("first", 1),
        ("1st", 1),
        ("second", 2),
        ("2nd", 2),
        ("third", 3),
        ("3rd", 3),
        ("fourth", 4),
        ("4th", 4),
        ("fifth", 5),
        ("5th", 5),
        ("last", -1),
    ];
    for t in &words {
        if let Some((_, n)) = ordinals.iter().find(|(w, _)| w == t)
            && nth == 0
        {
            nth = *n;
        }
    }
    if nth == 0 {
        // "result 2", "link 3": a number right after the word.
        for (i, t) in words.iter().enumerate() {
            if matches!(
                t.as_str(),
                "result" | "results" | "link" | "links" | "hit" | "entry"
            ) && i + 1 < words.len()
            {
                if let Ok(n) = words[i + 1].parse::<i64>()
                    && (1..=12).contains(&n)
                {
                    nth = n;
                }
            }
        }
    }
    if nth == 0 {
        return false;
    }
    let (Some(a), Some(c)) = (g.get("act.click"), g.get("web.page.link")) else {
        return false;
    };
    res.action_id = a.id.clone();
    res.action_name = a.name.clone();
    res.concept_id = c.id.clone();
    res.concept_name = c.name.clone();
    res.act_on = c.id.clone();
    res.params.insert("nth".to_string(), Value::from(nth));
    res.params
        .insert("select".to_string(), Value::String(String::new()));
    res.params
        .insert("query".to_string(), Value::String(String::new()));
    res.reason = format!(
        "the {} result link of the page the browser shows (its links in reading order)",
        ordinal_name(nth)
    );
    true
}

/// ordinalName names a 1-based (or last, -1) row.
pub fn ordinal_name(n: i64) -> String {
    if n < 0 {
        return "last".to_string();
    }
    let names = [
        "", "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth",
    ];
    if (n as usize) < names.len() {
        return names[n as usize].to_string();
    }
    format!("{n}th")
}

/// browserTabAction routes the browser's own tab strip and navigation to the
/// browser open now: "open a new tab" (Ctrl+T), "go back" / "go back a page"
/// (Alt+Left), "go forward" (Alt+Right) and "reload the page" (F5). The bulk
/// vocabulary's "open in new tab" and the word "back" on a menu have no way of
/// their own; what a person means with a browser on screen is that browser's
/// tab and history. It rewrites `res` in place and reports whether it did.
pub fn browser_tab_action(
    g: &Graph,
    res: &mut Resolution,
    text: &str,
    rc: &ResolveContext,
) -> bool {
    if res.question.is_some() {
        return false;
    }
    let tokens = tokenize(&text.to_lowercase());
    let has = |want: &[&str]| tokens.iter().any(|t| want.contains(&t.as_str()));
    let browser = browser_context_on_screen(g, rc);
    // Go's asBrowser: the browser open now is what the request is about.
    let as_browser = |res: &mut Resolution, act_id: &str, reason: &str| -> bool {
        let (Some(a), Some(b)) = (g.get(act_id), g.get("desktop.web-browser")) else {
            return false;
        };
        res.action_id = a.id.clone();
        res.action_name = a.name.clone();
        res.concept_id = b.id.clone();
        res.concept_name = b.name.clone();
        res.act_on = b.id.clone();
        res.reason = reason.to_string();
        true
    };
    // A new tab ("open a new tab", "new tab", "open 2 new tabs", "open
    // another tab"): a tab of the browser open now — unless the request names
    // a site to open in it or closes the new-tab pages ("close new tabs").
    let wants_new_tab = has(&["new", "another", "fresh"])
        && has(&["tab", "tabs"])
        && res.params.get("domain").is_none()
        && res.params.get("url").is_none()
        && !has(&[
            "close", "closing", "closed", "shut", "kill", "delete", "move", "drag",
        ])
        && matches!(
            res.action_id.as_str(),
            "act.open-in-new-tab" | "act.new-tab" | "act.open" | ""
        );
    if wants_new_tab {
        if !browser {
            // No browser on screen: a new tab is a browser's, so the browser is
            // opened (it starts on a new tab).
            if let Some(a) = g.get("act.open") {
                res.action_id = a.id.clone();
                res.action_name = a.name.clone();
                res.concept_id = "desktop.web-browser".to_string();
                res.concept_name = "web browser".to_string();
                res.act_on = "desktop.web-browser".to_string();
                res.reason =
                    "a new tab is a browser's: the browser is opened on a new tab".to_string();
                return true;
            }
            return false;
        }
        if as_browser(
            res,
            "act.new-tab",
            "a new tab of the browser open now (Ctrl+T)",
        ) {
            // "open 2 new tabs", "open three new tabs": how many new tabs to
            // add to the strip (the count that opens several windows is not
            // read for a browser's tab, so it is read here).
            let n = extract_count(&tokens);
            if n > 0 {
                res.params.insert("count".to_string(), Value::from(n));
                res.reason = format!("{n} new tabs of the browser open now (Ctrl+T {n} times)");
            }
            return true;
        }
        return false;
    }
    // Navigation the browser's history knows: back, forward, reload.
    if browser {
        let nav_elsewhere = has(&[
            "folder",
            "directory",
            "directorys",
            "file",
            "window",
            "terminal",
            "desktop",
            "workspace",
            "home",
            "downloads",
        ]);
        if !nav_elsewhere
            && has(&["back"])
            && matches!(
                res.action_id.as_str(),
                "act.back" | "act.open" | "act.click" | ""
            )
        {
            return as_browser(
                res,
                "act.back",
                "back to the previous page in the browser open now (Alt+Left)",
            );
        }
        if !nav_elsewhere
            && has(&["forward"])
            && matches!(
                res.action_id.as_str(),
                "act.forward" | "act.open" | "act.click" | ""
            )
        {
            return as_browser(
                res,
                "act.forward",
                "forward to the next page in the browser open now (Alt+Right)",
            );
        }
        if has(&["reload", "refresh"])
            && (has(&["page", "site", "website", "tab", "browser", "web"])
                || res.action_id == "act.refresh"
                || res.action_id == "act.reload")
        {
            return as_browser(
                res,
                "act.refresh",
                "reload the page the browser shows now (F5)",
            );
        }
        // Bookmarking the page shown ("add to favorite", "bookmark this
        // page"): the browser's own star (Ctrl+D).
        if has(&[
            "bookmark",
            "bookmarks",
            "favorite",
            "favorites",
            "favourite",
            "favourites",
            "star",
        ]) && (has(&[
            "add",
            "save",
            "bookmark",
            "bookmarks",
            "favorite",
            "favorites",
            "favourite",
            "favourites",
            "star",
            "this",
            "page",
            "current",
        ]) || res.concept_id == "web.bookmark")
            && !has(&[
                "bar", "show", "list", "open", "manage", "delete", "remove", "folder",
            ])
        {
            return as_browser(
                res,
                "act.bookmark",
                "bookmark the page the browser shows now (Ctrl+D)",
            );
        }
        // The browser's developer tools ("open devtools", "open developer
        // tools", "inspect element"): Ctrl+Shift+I (F12 toggles the same).
        if has(&["devtools", "inspector"])
            || (has(&["developer"]) && has(&["tools"]))
            || (has(&["dev"]) && has(&["tools"]))
            || (has(&["inspect"]) && has(&["element", "page"]))
        {
            return as_browser(
                res,
                "act.devtools",
                "open the developer tools of the browser open now (Ctrl+Shift+I / F12)",
            );
        }
    }
    false
}

/// namedProperty returns the property concept (a color, a state) the request
/// names: the value of a "change X to Y" request. The words that name the
/// thing being changed ("background" in "change background to ...") are that
/// thing, not a value: a state whose alias is "in background" tokenizes to
/// just "background" and must not be taken as the value of the request.
pub fn named_property(
    g: &Graph,
    tokens: &[String],
    _vocab: &HashSet<String>,
    target: Option<&Concept>,
) -> Option<Arc<Concept>> {
    let mut obj_words: HashSet<String> = HashSet::new();
    if let Some(target) = target {
        for w in tokenize(&target.name) {
            obj_words.insert(w);
        }
        for a in &target.aliases {
            for w in tokenize(a) {
                obj_words.insert(w);
            }
        }
    }
    let mut best: Option<Arc<Concept>> = None;
    let mut best_len = 0usize;
    let table = alias_table(g);
    for &i in &table.properties {
        let e = &table.phrases[i];
        let phrase = &e.phrase;
        // A property is a color or a state; the menu entries and notions that
        // mention a color in passing ("change background to orange") are not.
        if phrase.len() <= best_len {
            continue;
        }
        if contains_phrase(tokens, phrase).is_none() {
            continue;
        }
        let only_the_thing = phrase.iter().all(|w| obj_words.contains(w));
        if only_the_thing {
            continue;
        }
        best = Some(e.c.clone());
        best_len = phrase.len();
    }
    best
}

/// randomColorRequested reports whether the request asks for a colour chosen
/// at random ("change background to random color", "set the wallpaper to a
/// random colour"): the value is a colour picked when the command runs.
pub fn random_color_requested(tokens: &[String], g: &Graph, target: Option<&Concept>) -> bool {
    let (mut random, mut color) = (false, false);
    for w in tokens {
        match w.as_str() {
            "random" | "rand" | "arbitrary" | "surprise" | "surprising" => random = true,
            "color" | "colors" | "colour" | "colours" => color = true,
            _ => {}
        }
    }
    if !random {
        return false;
    }
    if color {
        return true;
    }
    // "change the background to random": the thing being changed is a
    // surface whose colour is what can be chosen at random.
    let Some(target) = target else {
        return false;
    };
    let mut lineage = vec![target.id.clone()];
    lineage.extend(g.lineage(&target.id));
    lineage.iter().any(|cid| {
        matches!(
            cid.as_str(),
            "background" | "desktop.wallpaper" | "desktop" | "image"
        )
    })
}

/// reWorkspaceDest names a virtual desktop as a destination: "to workspace
/// 2", "to the next workspace", "to another desktop".
static RE_WORKSPACE_DEST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:to|onto|into|on|towards)\s+(?:the\s+|a\s+|an\s+|another\s+|next\s+|previous\s+|other\s+|second\s+|third\s+|fourth\s+)?(?:virtual\s+)?(?:workspace|desktop)\b")
        .expect("static regex")
});

/// workspaceDestinationAction routes "move the file manager to workspace 2",
/// "send the calculator to the next workspace" to switching workspaces with
/// the named window moving along: the destination is a virtual desktop, not
/// a spot on screen (nor a folder for the file manager's move). The window
/// manager moves the window and shows that workspace (switchWorkspace). It
/// rewrites `res` in place and reports whether it did.
pub fn workspace_destination_action(g: &Graph, res: &mut Resolution, text: &str) -> bool {
    if res.question.is_some() {
        return false;
    }
    let t = text.trim().to_lowercase();
    if !RE_WORKSPACE_DEST.is_match(&t) || (!t.contains("workspace") && !t.contains("desktop")) {
        return false;
    }
    let moving = ["move", "send", "put", "take", "bring", "shift"]
        .iter()
        .any(|w| format!(" {t} ").contains(&format!(" {w} ")));
    if !moving {
        return false;
    }
    if !matches!(
        res.action_id.as_str(),
        "" | "act.move"
            | "act.send"
            | "act.drag"
            | "act.move-to-workspace"
            | "act.switch-workspace"
    ) {
        return false;
    }
    let mut id = res.act_on.clone();
    if id.is_empty() {
        id = res.concept_id.clone();
    }
    if id.is_empty()
        || matches!(
            id.as_str(),
            "workspace" | "desktop" | "display" | "background"
        )
    {
        return false;
    }
    // Only a window moves to a workspace: a program (its window) or the
    // window itself, never a folder or a file.
    if !(id == C_WINDOW || id == "desktop.window" || g.is_a(&id, "program")) {
        return false;
    }
    if let Some(a) = g.get("act.switch-workspace") {
        res.action_id = a.id.clone();
        res.action_name = a.name.clone();
    }
    res.confidence = res.confidence.max(0.85);
    res.reason += "; the window is moved to that workspace by the window manager";
    true
}

/// workspaceAction reads "switch/go/change/select … workspace" as switching
/// workspaces whatever action word won the alias vote ("switch" alone is
/// also "switch on"): the object names the action here. It rewrites `res` in
/// place and reports whether it did.
pub fn workspace_action(g: &Graph, res: &mut Resolution, text: &str) -> bool {
    if res.concept_id != "workspace" && res.act_on != "workspace" {
        return false;
    }
    if res.action_id == "act.switch-workspace" {
        return false;
    }
    let t = text.to_lowercase();
    let verb = [
        "switch",
        "change",
        "go",
        "select",
        "next",
        "previous",
        "another",
        "first",
        "second",
        "third",
        "fourth",
        "workspace",
    ]
    .iter()
    .any(|w| t.contains(w));
    if !verb || (!t.contains("workspace") && !t.contains("desktop")) {
        return false;
    }
    if let Some(a) = g.get("act.switch-workspace") {
        res.action_id = a.id.clone();
        res.action_name = a.name.clone();
        res.reason += "; switching workspaces is what one does to a workspace";
    }
    true
}

/// providerOf returns the concept that shows the given one and affords the goal.
pub fn provider_of(g: &Graph, c: &Concept, action_id: &str) -> Option<Arc<Concept>> {
    let mut best: Option<Arc<Concept>> = None;
    let mut best_p = 0.0f64;
    let mut best_affords = false;
    for e in g.in_(&c.id, REL_SHOWS) {
        let Some(p) = g.get(&e.from) else {
            continue;
        };
        if !p.taskable {
            continue;
        }
        let click_family = matches!(
            action_id,
            "act.click" | "act.double-click" | "act.right-click"
        );
        let own = affords(g, &p.id, action_id);
        if !action_id.is_empty()
            && !g.is_a(&p.id, &c.id)
            && !own
            && !has_means(g, action_id, &p.id)
            && !(click_family && (affords(g, &p.id, "act.click") || affords(g, &p.id, "act.open")))
        {
            continue;
        }
        // A program that affords the action itself is the provider over one
        // that only reaches it through a generic means (a file manager shows
        // files best, but the text editor is what affords saving them).
        if best.is_none() || (own && !best_affords) || (own == best_affords && e.p > best_p) {
            best = Some(p);
            best_p = e.p;
            best_affords = own;
        }
    }
    best
}

pub fn affords(g: &Graph, concept_id: &str, action_id: &str) -> bool {
    for cid in g.lineage(concept_id) {
        for e in g.out(&cid, REL_AFFORDS) {
            if e.to == action_id {
                return true;
            }
        }
    }
    false
}

pub fn has_means(g: &Graph, goal: &str, target: &str) -> bool {
    for e in g.out(goal, REL_MEANS) {
        let scope = e.meta_string("scope");
        if !scope.is_empty() && !g.is_a(target, &scope) && !g.has_part_to(target, &scope) {
            continue;
        }
        return true;
    }
    false
}

pub fn expects_after(g: &Graph, from: &str, to: &str, action_id: &str) -> bool {
    for e in g.out(from, REL_EXPECT) {
        // What is expected may be a kind of the named thing: the button
        // expects the applications menu, which is a menu.
        if e.to != to && !g.is_a(&e.to, to) {
            continue;
        }
        for a in e.meta_strings("after") {
            if a == action_id {
                return true;
            }
        }
    }
    false
}

pub fn contains_string(list: &[String], v: &str) -> bool {
    list.iter().any(|x| x == v)
}

// ---- the LLM fallback ----------------------------------------------------------

/// LlmAccess is how the resolver reaches a model: a client for a provider
/// and model, with the model name it resolved to (Go's
/// `executionengine.LLM`).
pub trait LlmAccess: Send + Sync {
    /// Client returns the client for a provider and model, and the model
    /// name it resolved to.
    fn client(
        &self,
        provider: &str,
        model: &str,
    ) -> anyhow::Result<(Arc<dyn th_llm::Client>, String)>;
}

/// ResolveWithLLM asks a model to pick the concept and action when the local
/// tokenizer finds none. It is the engine's single, minimal LLM request.
pub fn resolve_with_llm(
    ctx: &Ctx,
    llm_access: Option<&dyn LlmAccess>,
    provider: &str,
    model: &str,
    thinking: &str,
    g: &Graph,
    text: &str,
) -> Option<Resolution> {
    resolve_with_llm_context(ctx, llm_access, provider, model, thinking, g, text, "")
}

/// What the model answers with: one concept, one action, an optional key
/// and text.
#[derive(Deserialize, Default)]
struct LlmPick {
    #[serde(default)]
    concept: String,
    #[serde(default)]
    action: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    text: String,
}

/// ResolveWithLLMContext is `resolve_with_llm` with what the user asked to
/// keep (goals, preferences, constraints) included in the prompt, so a
/// request that needs outside knowledge is read in the light of what the
/// user wants.
pub fn resolve_with_llm_context(
    ctx: &Ctx,
    llm_access: Option<&dyn LlmAccess>,
    provider: &str,
    model: &str,
    thinking: &str,
    g: &Graph,
    text: &str,
    memory_context: &str,
) -> Option<Resolution> {
    let llm_access = llm_access?;
    let (client, resolved_model) = match llm_access.client(provider, model) {
        Ok(x) => x,
        Err(err) => {
            logf(&format!("llm resolver unavailable: {err}"));
            return None;
        }
    };
    let mut options: Vec<String> = Vec::new();
    for c in g.concepts() {
        if c.taskable {
            options.push(format!(
                "{:?}: {} (aliases: {})",
                c.id,
                c.description,
                c.aliases.join(", ")
            ));
        }
    }
    let actions: Vec<String> = g
        .concepts()
        .into_iter()
        .filter(|a| a.kind == KIND_ACTION)
        .map(|a| a.id.clone())
        .collect();
    let mut prompt = format!(
        "You map a desktop task to one target concept and one action (goal).\nConcepts:\n{}\nActions: {}\nTask: {:?}\nReply with JSON only: {{\"concept\":\"<concept id>\",\"action\":\"<action id>\",\"key\":\"<optional key>\",\"text\":\"<optional text to type>\"}}. Use concept \"none\" when nothing fits.",
        options.join("\n"),
        actions.join(", "),
        text
    );
    if !memory_context.is_empty() {
        prompt = format!(
            "What the user wants remembered (goals, preferences, constraints):\n{memory_context}\n{prompt}"
        );
    }
    let mut req = th_llm::ChatCompletionRequest {
        model: resolved_model,
        messages: vec![
            th_llm::Message::system("You answer with JSON only."),
            th_llm::Message::new(th_llm::ROLE_USER, prompt),
        ],
        json_mode: true,
        max_tokens: 200,
        thinking_level: thinking.to_string(),
        ..Default::default()
    };
    let resp = match client.create_chat_completion(ctx, &mut req) {
        Ok(r) => r,
        Err(err) => {
            logf(&format!("llm resolver failed: {err}"));
            return None;
        }
    };
    let Some(choice) = resp.choices.first() else {
        logf("llm resolver failed: no choices");
        return None;
    };
    let mut content = choice.message.content.clone();
    if let (Some(i), Some(j)) = (content.find('{'), content.rfind('}'))
        && j > i
    {
        content = content[i..=j].to_string();
    }
    let out: LlmPick = serde_json::from_str(&content).ok()?;
    let c = g.get(&out.concept)?;
    if out.concept == "none" {
        return None;
    }
    let mut action_id = out.action.clone();
    match g.get(&action_id) {
        Some(a) if a.kind == KIND_ACTION => {}
        _ => {
            match primary_affordance(g, &c.id) {
                Some((id, _)) => action_id = id,
                None => return None,
            };
        }
    }
    let a = g.get(&action_id)?;
    let mut params: HashMap<String, Value> = HashMap::new();
    if !out.key.is_empty() {
        params.insert("key".to_string(), Value::String(out.key.clone()));
    }
    if !out.text.is_empty() {
        params.insert("text".to_string(), Value::String(out.text.clone()));
    }
    let res = Resolution {
        concept_id: c.id.clone(),
        concept_name: c.name.clone(),
        action_id,
        action_name: a.name.clone(),
        by: String::new(),
        confidence: 0.6,
        tokens: tokenize(text),
        reason: "chosen by llm".to_string(),
        params,
        act_on: String::new(),
        question: None,
        semantics: None,
    };
    with_semantics(g, text, Some(res))
}

// ---- names, paths, counts ------------------------------------------------------

static RE_NAMED_PHRASE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:with\s+(?:the\s+)?name|named|called|name)\s+(.+)").expect("static regex")
});
static RE_TRAILING_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s+\b(?:in|inside|into|under|at|on)\s+(?:(?:the|my|your|our|a|an)\s+)?(?:file\s*system|filesystem|root|home|desktop|downloads|documents|pictures|music|videos|[~/\.][^\s]*|(?:[a-z0-9_-]+\s+){0,2}(?:folder|directory|dir))\b.*$")
        .expect("static regex")
});
static RE_DIRECT_CREATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:folder|directory|dir|mkdir|file|mkfile|touch)\s+(?:(?:called|named)\s+)?([A-Za-z0-9_.\-\/]+)").expect("static regex")
});
pub static RE_EXPLICIT_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:in|inside|into|under|at|on|from|off)\s+(?:(?:the|my|your|our|a|an)\s+)?((?:~/|\/|\.\.?\/)[^\s,;]+|file\s*system|filesystem|root|home(?:\s+folder|\s+dir(?:ectory)?)?|desktop|downloads|documents|pictures|music|videos)\b")
        .expect("static regex")
});
static RE_FIND_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^.*?\b(?:find|search\s+for|search|locate|look\s+for|where\s+is)\s+")
        .expect("static regex")
});
static RE_TO_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:to|into|onto|as)\s+((?:~/|\.\.?\/|/)[^\s,;]+)").expect("static regex")
});
static RE_TYPE_COLON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*type\s*:\s*(.+)$").expect("static regex"));

/// numberWords are the cardinal numbers a request may spell out.
fn number_word(w: &str) -> Option<i64> {
    Some(match w {
        "one" => 1,
        "two" | "couple" | "both" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        _ => return None,
    })
}

/// containsAnyToken reports whether any of the words is among the tokens.
pub fn contains_any_token(tokens: &[String], words: &[&str]) -> bool {
    tokens.iter().any(|t| words.contains(&t.as_str()))
}

/// extractCount parses a cardinal count from tokens ("close 3 windows" → 3,
/// "close two windows" → 2). Returns 0 when no count is present.
pub fn extract_count(tokens: &[String]) -> i64 {
    for (i, w) in tokens.iter().enumerate() {
        if let Some(n) = number_word(w) {
            return n;
        }
        if let Some(n) = pixel_count(w)
            && (1..=50).contains(&n)
        {
            // Skip numbers that look like coordinates ("to 500 300") or pixel shifts ("by 200").
            if i > 0 && matches!(tokens[i - 1].as_str(), "by" | "x" | "y") {
                continue;
            }
            return n;
        }
    }
    0
}

/// "create a file todo.txt on the desktop saying buy milk": a file made with
/// its content. The text after saying/with the text/containing is written into
/// the file (act.save with writeText, the write the engine already knows).
static RE_CREATE_FILE_SAYING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:please\s+)?(?:create|make|add|touch)\s+(?:a\s+|an\s+|the\s+|new\s+)*file\s+(.+?)\s+(?:that\s+says|which\s+says|saying|containing|with\s+(?:the\s+)?(?:text|content|words|message|line)\s+|with\s+content\s+)(.+?)\s*[.!]?\s*$")
        .expect("static regex")
});

/// create_file_with_text_resolution reads "create a file <name> [in/on
/// <place>] saying <text>": the file is written with that text. `None` when
/// the request is not one (or names no content).
pub fn create_file_with_text_resolution(g: &Graph, text: &str) -> Option<Resolution> {
    let m = RE_CREATE_FILE_SAYING.captures(text)?;
    let where_part = m.get(1).map_or("", |x| x.as_str()).trim().to_string();
    let mut body = m.get(2).map_or("", |x| x.as_str()).trim().to_string();
    let q = quoted_text(&body);
    if !q.is_empty() {
        body = q;
    }
    let body = body.trim_end_matches(['.', '!']).trim().to_string();
    if body.is_empty() || where_part.is_empty() {
        return None;
    }
    // The place, and the name written before it ("todo.txt on the desktop",
    // "called report.txt in /root/docs").
    let place = extract_path(&where_part);
    let mut name_part = where_part.clone();
    if let Some(loc) = RE_EXPLICIT_PATH.find(&name_part) {
        name_part = name_part[..loc.start()].trim().to_string();
    }
    let mut name = file_name_in(&name_part);
    if name.is_empty() {
        let mut n = name_part.trim().trim_matches(['"', '\'', '`']).to_string();
        let low = n.to_lowercase();
        for lead in [
            "called ",
            "named ",
            "with the name ",
            "name ",
            "new ",
            "a ",
            "an ",
            "the ",
        ] {
            if low.starts_with(lead) {
                n = n[lead.len()..].trim().to_string();
                break;
            }
        }
        name = n.trim().trim_matches(['"', '\'', '`']).to_string();
    }
    if name.is_empty() {
        return None;
    }
    // A name written as a path ("/root/notes.txt"): the folder comes from it.
    let mut path = if name.starts_with('/') || name.starts_with('~') || name.contains('/') {
        name.clone()
    } else if !place.is_empty() {
        crate::terminalops::join_path(&place, &name)
    } else {
        let dir = home_dir();
        if dir.is_empty() {
            name.clone()
        } else {
            crate::terminalops::join_path(&dir, &name)
        }
    };
    if path.is_empty() {
        return None;
    }
    if path.starts_with("~/") || path == "~" {
        path = expand_path(&path);
    }
    let (id, cname) = match g.get("file") {
        Some(c) => (c.id.clone(), c.name.clone()),
        None => ("file".to_string(), "file".to_string()),
    };
    let mut params = HashMap::new();
    params.insert("text".to_string(), Value::String(body.clone()));
    params.insert("path".to_string(), Value::String(path.clone()));
    params.insert("writeText".to_string(), Value::Bool(true));
    Some(Resolution {
        concept_id: id.clone(),
        concept_name: cname,
        action_id: "act.save".to_string(),
        action_name: "write".to_string(),
        confidence: 0.9,
        act_on: id,
        params,
        reason: format!("write the text {body:?} into {path}"),
        tokens: tokenize(text),
        ..Resolution::default()
    })
}

/// extractCreateName extracts the raw, case-preserving name of a folder or file
/// to create from the original request text.
pub fn extract_create_name(text: &str) -> String {
    let q = quoted_text(text);
    if !q.is_empty() {
        return q.trim().to_string();
    }
    if let Some(m) = RE_NAMED_PHRASE.captures(text) {
        let raw = RE_TRAILING_PATH
            .replace_all(m.get(1).map_or("", |g| g.as_str()), "")
            .into_owned();
        let raw = raw
            .trim()
            .trim_matches(|c| "\"'.,;:".contains(c))
            .trim()
            .to_string();
        if !raw.is_empty() {
            return raw;
        }
    }
    if let Some(m) = RE_DIRECT_CREATE.captures(text) {
        let cand = m
            .get(1)
            .map_or("", |g| g.as_str())
            .trim()
            .trim_matches(|c| "\"'.,;:".contains(c))
            .trim()
            .to_string();
        let low = cand.to_lowercase();
        let skip = [
            "in", "inside", "on", "at", "under", "with", "named", "called", "name", "the", "a",
            "an", "new", "here", "please", "for", "to", "of", "and", "then",
        ];
        if !cand.is_empty() && !skip.contains(&low.as_str()) {
            return cand;
        }
    }
    String::new()
}

/// pathLooksLikeDir reports whether a written path names a folder: it ends in
/// a slash or its last part has no extension ("/tmp/tht123", "/root/backup/").
pub fn path_looks_like_dir(p: &str) -> bool {
    let p = p.trim();
    if p.ends_with('/') {
        return true;
    }
    let base = match p.rfind('/') {
        Some(i) => &p[i + 1..],
        None => p,
    };
    base.is_empty() || !base.contains('.')
}

/// fileObjectAction reports whether a verb acts on a file or a folder, so a
/// path written in the request is that thing's path: opening, creating,
/// deleting, renaming, copying, searching, saving, reading.
pub fn file_object_action(action_id: &str) -> bool {
    matches!(
        action_id,
        "act.open"
            | "act.create"
            | "act.delete"
            | "act.rename"
            | "act.copy"
            | "act.move"
            | "act.save"
            | "act.save-as"
            | "act.find"
            | "act.search"
            | "act.list"
            | "act.cd"
            | "act.extract"
            | "act.compress"
    )
}

/// reFileName matches a file name written out ("junk.txt", "notes_v2.md").
static RE_FILE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b([A-Za-z0-9_-]+\.[A-Za-z0-9]{1,6})\b").expect("static regex")
});

/// fileNameIn returns the file name written in the request ("junk.txt"),
/// ignoring website addresses ("example.com").
pub fn file_name_in(text: &str) -> String {
    if site_domain_in(text).is_some() {
        return String::new();
    }
    let Some(m) = RE_FILE_NAME.captures(text) else {
        return String::new();
    };
    let name = m.get(1).map_or("", |g| g.as_str());
    if matches!(
        filepath_ext(name).to_lowercase().as_str(),
        "com" | "org" | "net" | "io" | "dev" | "edu" | "gov" | "co"
    ) {
        return String::new();
    }
    name.to_string()
}

/// filepathExt is Go's `filepath.Ext`: the suffix from the final dot on
/// ("" when there is none).
pub fn filepath_ext(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) => &name[i..],
        None => "",
    }
}

/// extractPath extracts a filesystem path or standard directory mentioned after
/// in/inside/under/at/on.
pub fn extract_path(text: &str) -> String {
    let Some(m) = RE_EXPLICIT_PATH.captures(text) else {
        return String::new();
    };
    let raw = m
        .get(1)
        .map_or("", |g| g.as_str())
        .trim()
        .trim_end_matches(['.', ',', ';', ':'])
        .to_string();
    let low = raw.to_lowercase();
    match low.as_str() {
        "file system" | "filesystem" | "root" => "/".to_string(),
        _ if low.starts_with("home") => "~".to_string(),
        "desktop" => "~/Desktop".to_string(),
        "downloads" => "~/Downloads".to_string(),
        "documents" => "~/Documents".to_string(),
        "pictures" => "~/Pictures".to_string(),
        "music" => "~/Music".to_string(),
        "videos" => "~/Videos".to_string(),
        _ => raw,
    }
}

/// extractSearchQuery extracts the filename or pattern to search for in a
/// find/search request, preserving case and glob/filename characters.
pub fn extract_search_query(text: &str) -> String {
    let q = quoted_text(text);
    if !q.is_empty() {
        return q.trim().to_string();
    }
    let rest = RE_FIND_PREFIX.replace_all(text, "").into_owned();
    if rest == text {
        return String::new();
    }
    let rest = RE_TRAILING_PATH.replace_all(&rest, "").into_owned();
    let rest = rest.trim().to_string();
    // Strip leading filler words ("a file named", "the folder called", "something called").
    let fillers = [
        "a",
        "an",
        "the",
        "for",
        "file",
        "files",
        "folder",
        "folders",
        "dir",
        "directory",
        "directories",
        "something",
        "anything",
        "named",
        "called",
        "with",
        "name",
        "my",
        "all",
        "every",
        "any",
    ];
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let mut start = 0usize;
    while start < fields.len()
        && fillers.contains(
            &fields[start]
                .trim_matches(|c| "\"'.,;:".contains(c))
                .to_lowercase()
                .as_str(),
        )
    {
        start += 1;
    }
    if start >= fields.len() {
        return String::new();
    }
    let mut query = fields[start..]
        .join(" ")
        .trim()
        .trim_matches(|c| "\"'.,;:".contains(c))
        .trim()
        .to_string();
    // "all .txt files", "*.txt files", "plain text files": what is searched
    // for is the pattern, not the phrase around it.
    let mut low = query.to_lowercase();
    let named_files = low.ends_with(" files") || low.ends_with(" file");
    for suffix in [" files", " file"] {
        if let Some(stripped) = low.strip_suffix(suffix) {
            low = stripped.to_string();
        }
    }
    if low.starts_with('.') && !low[1..].contains(['/', '.', ' ']) {
        query = format!("*{low}");
    } else if low == "text" || low == "plain text" || low == "txt" {
        query = "*.txt".to_string();
    } else if named_files && !low.contains([' ', '*', '?']) {
        query = low;
    }
    query
}

/// extractUnknownProgram extracts the raw name of an app/program when the user
/// asks to launch/open something not yet in the concept graph.
pub fn extract_unknown_program(text: &str, action_phrase: &[String]) -> String {
    let q = quoted_text(text);
    if !q.is_empty() {
        return q.trim().to_string();
    }
    let skip: HashSet<&str> = [
        "the",
        "a",
        "an",
        "please",
        "can",
        "you",
        "app",
        "application",
        "program",
        "software",
        "tool",
        "named",
        "called",
        "me",
        "my",
        "up",
        "open",
        "launch",
        "start",
        "run",
        "show",
        "opening",
        "launching",
        "starting",
        "running",
    ]
    .into_iter()
    .collect();
    let owned: Vec<String> = action_phrase.to_vec();
    let mut out: Vec<String> = Vec::new();
    for raw in text.split_whitespace() {
        let clean = raw.trim_matches(|c| "\"'.,;:!?".contains(c));
        let low = clean.to_lowercase();
        if clean.is_empty() || skip.contains(low.as_str()) || owned.iter().any(|w| *w == low) {
            continue;
        }
        out.push(clean.to_string());
    }
    out.join(" ")
}

// ---- measures -----------------------------------------------------------------

static RE_MEASURE_PX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d+)\s*(?:px|pixels?|points?)\b").expect("static regex"));
static RE_MEASURE_FRAC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(\d+)\s*/\s*(\d+)\b").expect("static regex"));
static RE_MEASURE_PCT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d+(?:\.\d+)?)\s*(?:%|percent\b)").expect("static regex"));
static RE_MEASURE_WORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:(one|two|three|an?|1|2|3)\s+)?(halves|half|thirds?|quarters?|fourths?)\b")
        .expect("static regex")
});

/// hyphenCorners are the hyphenated corner and side names, folded to their two
/// words before hyphens become negation words.
static HYPHEN_CORNERS: &[(&str, &str)] = &[
    ("top-left", "top left"),
    ("top-right", "top right"),
    ("bottom-left", "bottom left"),
    ("bottom-right", "bottom right"),
    ("upper-left", "upper left"),
    ("upper-right", "upper right"),
    ("lower-left", "lower left"),
    ("lower-right", "lower right"),
    ("top-center", "top center"),
    ("bottom-center", "bottom center"),
    ("left-center", "left center"),
    ("right-center", "right center"),
];

/// fracToken is a fraction of a whole as a word (f500 = half), so it survives
/// tokenizing like any other word.
pub fn frac_token(f: f64) -> String {
    format!(" f{:03} ", (f * 1000.0).round() as i64)
}

/// fracTokenValue reads a fraction token (f333 → 1/3); None for any other word.
pub fn frac_token_value(w: &str) -> Option<f64> {
    if w.len() != 4 || !w.starts_with('f') {
        return None;
    }
    let n: i64 = w[1..].parse().ok()?;
    if n <= 0 || n >= 1000 {
        return None;
    }
    Some(n as f64 / 1000.0)
}

/// normalizeMeasures rewrites the quantities of a request into fractions every
/// command understands: "300px", "300 pixels" stay a count of pixels, and
/// "1/3", "a third", "half", "20 percent" become a fraction of the whole
/// (the screen for a move, the window for a resize).
pub fn normalize_measures(text: &str) -> String {
    let text = RE_MEASURE_PX.replace_all(text, " $1 ").into_owned();
    let text = RE_MEASURE_FRAC
        .replace_all(&text, |caps: &regex::Captures| {
            let m = caps.get(0).map_or("", |g| g.as_str());
            let parts: Vec<&str> = m.trim().split('/').collect();
            let a: i64 = parts[0].trim().parse().unwrap_or(0);
            let b: i64 = parts.get(1).map_or("", |p| p.trim()).parse().unwrap_or(0);
            if a == 0 || b == 0 {
                return m.to_string();
            }
            frac_token(a as f64 / b as f64)
        })
        .into_owned();
    let text = RE_MEASURE_PCT
        .replace_all(&text, |caps: &regex::Captures| {
            let v: f64 = caps
                .get(1)
                .map_or("", |g| g.as_str())
                .parse()
                .unwrap_or(0.0);
            frac_token(v / 100.0)
        })
        .into_owned();
    // A hyphenated corner ("top-left", "bottom-right") is one corner, not a
    // minus sign: fold it to its two words before hyphens become "neg". The
    // table is precomputed: Tokenize calls this on every word of every alias.
    let mut text = text;
    for (from, to) in HYPHEN_CORNERS {
        if text.contains(from) {
            text = text.replace(from, to);
        }
    }
    let text = text.replace('-', " neg "); // a minus before a value flips it: "-80%" shrinks
    RE_MEASURE_WORD
        .replace_all(&text, |caps: &regex::Captures| {
            let mult = match caps.get(1).map_or("", |g| g.as_str()) {
                "one" | "a" | "an" | "1" => 1.0,
                "two" | "2" => 2.0,
                "three" | "3" => 3.0,
                _ => 1.0,
            };
            let word = caps.get(2).map_or("", |g| g.as_str());
            let base = match word.strip_suffix('s').unwrap_or(word) {
                "half" | "halve" => 0.5,
                "third" => 1.0 / 3.0,
                "quarter" | "fourth" => 0.25,
                _ => 0.0,
            };
            if base == 0.0 {
                return caps
                    .get(0)
                    .map_or(String::new(), |g| g.as_str().to_string());
            }
            frac_token(mult * base)
        })
        .into_owned()
}

/// resizeAdjective turns a request that sizes something ("make the window
/// wider", "make it a third taller") into a resize: "make" must not read as
/// creating a window when a sizing word follows it. It rewrites `res` in
/// place and reports whether it did.
pub fn resize_adjective(g: &Graph, res: &mut Resolution, text: &str) -> bool {
    if res.action_id == "act.resize" {
        return false;
    }
    // "close the bigger terminal window", "minimize the larger one": the
    // size word picks WHICH window is meant, it does not ask to resize one —
    // the action is still closing (minimizing) the window of that size.
    if matches!(
        res.action_id.as_str(),
        "act.close" | "act.minimize" | "act.close-all"
    ) {
        let size = window_size_word(text);
        if !size.is_empty() {
            res.params.insert("size".to_string(), Value::String(size));
            return true;
        }
    }
    let spaced = format!(" {text} ");
    let sizing = [
        "wider", "broader", "narrower", "thinner", "taller", "shorter", "bigger", "larger",
        "smaller", "resize",
    ]
    .iter()
    .any(|w| spaced.contains(&format!(" {w} ")));
    if !sizing {
        return false;
    }
    let Some(a) = g.get("act.resize") else {
        return false;
    };
    res.action_id = "act.resize".to_string();
    res.action_name = a.name.clone();
    for (k, v) in destination(&tokenize(text)) {
        if !res.params.contains_key(&k) || k == "dx" || k == "dy" {
            res.params.insert(k, v);
        }
    }
    let (x, y) = (param_i64(&res.params, "toX"), param_i64(&res.params, "toY"));
    if res.params.contains_key("toX") && res.params.contains_key("toY") && x > 0 && y > 0 {
        res.params.insert("width".to_string(), Value::from(x));
        res.params.insert("height".to_string(), Value::from(y));
        res.params.remove("toX");
        res.params.remove("toY");
    }
    let lower = text.to_lowercase();
    let spaced_lower = format!(" {lower} ");
    if ["smaller", "shrink", "narrower", "shorter", "lower"]
        .iter()
        .any(|w| spaced_lower.contains(&format!(" {w} ")))
    {
        res.params.insert(
            "direction".to_string(),
            Value::String("smaller".to_string()),
        );
    }
    if ["bigger", "larger", "wider", "taller", "grow"]
        .iter()
        .any(|w| spaced_lower.contains(&format!(" {w} ")))
    {
        res.params
            .insert("direction".to_string(), Value::String("larger".to_string()));
    }
    res.reason = format!("sized by a resize: {}", res.reason);
    true
}

/// windowSizeWord reads the size word that picks which window is meant ("the
/// bigger one", "the smallest window", "the maximized one"): "bigger" by
/// area, "smaller" by area, "" when no size is named.
pub fn window_size_word(text: &str) -> String {
    for w in tokenize(&text.to_lowercase()) {
        match w.as_str() {
            "small" | "smaller" | "smallest" | "narrow" | "thinner" | "shorter" | "tiny"
            | "minimized" => return "smaller".to_string(),
            "big" | "bigger" | "biggest" | "large" | "larger" | "largest" | "maximized"
            | "wide" | "widest" | "tall" | "tallest" => return "bigger".to_string(),
            _ => {}
        }
    }
    String::new()
}

// ---- context routing -----------------------------------------------------------

/// contextTokens are the content words of the whole request that lie outside
/// the matched alias phrases: what the task is about beyond the name.
pub fn context_tokens(g: &Graph, whole: &str, phrases: &[Vec<String>]) -> HashSet<String> {
    let mut out = HashSet::new();
    if whole.trim().is_empty() {
        return out;
    }
    let vocab = vocabulary(g);
    let mut tokens = tokenize(whole);
    for t in tokens.iter_mut() {
        *t = lemmatize(t, &vocab);
    }
    let mut in_phrase: HashSet<&String> = HashSet::new();
    for ph in phrases {
        for w in ph {
            in_phrase.insert(w);
        }
    }
    for w in tokens {
        if is_stop_word(&w) || in_phrase.contains(&w) || w.len() < 2 {
            continue;
        }
        out.insert(w);
    }
    out
}

/// routeScore grades a candidate for a shared alias by context: the task's
/// words met in the concept's neighborhood (its parts, kinds, what it affords,
/// what it shows — two levels), the concept being on screen, its prior, and
/// the user's approvals of it before.
pub fn route_score(g: &Graph, c: &Concept, ctx: &HashSet<String>, rc: &ResolveContext) -> f64 {
    if ctx.is_empty() && rc.on_screen.is_none() && rc.history.is_none() && rc.site.is_empty() {
        return 0.0;
    }
    let mut neigh: HashSet<String> = HashSet::new();
    fn add_tokens(g: &Graph, neigh: &mut HashSet<String>, id: &str) {
        if let Some(n) = g.get(id) {
            for w in tokenize(&n.name) {
                neigh.insert(w);
            }
            for a in &n.aliases {
                for w in tokenize(a) {
                    neigh.insert(w);
                }
            }
        }
    }
    add_tokens(g, &mut neigh, &c.id);
    // What the concept is made of and what it can do (one level), then what
    // those are made of and can do (two levels). Subkinds count only under a
    // part (the digit buttons of a number pad), never under the concept's own
    // kind: every program is a subkind of "program", and that says nothing.
    fn neigh_tokens(g: &Graph, neigh: &mut HashSet<String>, id: &str, with_subkinds: bool) {
        add_tokens(g, neigh, id);
        if g.in_(id, REL_IS_A).len() > 8 {
            // A generic hub reached as a part ("program", "file", "window"):
            // its own relations belong to every program alike — not context.
            return;
        }
        for rel in [
            REL_HAS_PART,
            REL_AFFORDS,
            REL_SHOWS,
            REL_REQUIRES,
            REL_EXPECT,
            REL_LOCATED,
            REL_MEANS,
            REL_DONE_BY,
            REL_VALIDATED_BY,
            REL_PROBED_BY,
            REL_IS_A,
        ] {
            for e in g.out(id, rel) {
                add_tokens(g, neigh, &e.to);
            }
        }
        // Subkinds of a part only when the part is a thing with a few kinds (a
        // number pad's digit buttons), not a generic hub ("program", "file",
        // "process": their subkinds are every program, every file).
        if with_subkinds && g.in_(id, REL_IS_A).len() <= 8 {
            for e in g.in_(id, REL_IS_A) {
                add_tokens(g, neigh, &e.from);
            }
        }
    }
    for rel in [
        REL_HAS_PART,
        REL_AFFORDS,
        REL_SHOWS,
        REL_REQUIRES,
        REL_EXPECT,
        REL_LOCATED,
        REL_MEANS,
        REL_DONE_BY,
        REL_VALIDATED_BY,
        REL_PROBED_BY,
    ] {
        for e in g.out(&c.id, rel) {
            neigh_tokens(g, &mut neigh, &e.to, rel == REL_HAS_PART);
            if g.in_(&e.to, REL_IS_A).len() <= 8 {
                for rel2 in [REL_HAS_PART, REL_AFFORDS, REL_SHOWS, REL_MEANS, REL_IS_A] {
                    for e2 in g.out(&e.to, rel2) {
                        add_tokens(g, &mut neigh, &e2.to);
                    }
                }
            }
        }
    }
    if g.in_(&c.id, REL_IS_A).len() <= 8 {
        for e in g.in_(&c.id, REL_IS_A) {
            add_tokens(g, &mut neigh, &e.from); // the concept's own subkinds (a calculator's kinds)
        }
    }
    let hits = ctx.iter().filter(|w| neigh.contains(*w)).count();
    let mut score = 2.0 * hits as f64 / ctx.len().max(1) as f64;
    // Being on screen and having been chosen before count for a thing, never
    // for a kind that everything is ("program" is on screen whenever any
    // window is; a request that once resolved to it must not make every
    // later request resolve to it too).
    let generic = g.in_(&c.id, REL_IS_A).len() > 8
        || matches!(
            c.id.as_str(),
            "program" | "window" | "desktop.window" | "icon"
        );
    if !generic && rc.on_screen(&c.id) {
        score += 3.0;
    }
    // A browser open now is the context of a request about a tab: its tab
    // strip (or the site in its address bar) makes the tab the browser's tab
    // even when this particular tab's label did not read.
    if !generic && (c.id == "browser.tab" || g.is_a(&c.id, "browser.tab")) {
        let own_on_screen = rc.on_screen(&c.id);
        if !own_on_screen
            && (!rc.site.is_empty()
                || rc.on_screen("browser.tab-bar")
                || rc.on_screen("desktop.web-browser")
                || rc.on_screen("browser.window")
                || rc.on_screen("web.page")
                || rc.on_screen("web.site"))
        {
            score += 2.5;
        }
    }
    score += c.prior * 0.5;
    if !generic {
        score += rc.history_of(&c.id).min(2.0);
    }
    round(score, 3.0)
}

/// mentionsWebsite reports whether a request names a website ("open the
/// official website", "the web site of ..."): a search in the same request is
/// then looked up on the web, not on this computer's disk.
pub fn mentions_website(text: &str) -> bool {
    let low = text.to_lowercase();
    [
        "official website",
        "official site",
        "official web site",
        "website",
        "web site",
        "homepage",
        "home page",
        "online",
        "the web",
        "on the internet",
        "google ",
    ]
    .iter()
    .any(|w| low.contains(w))
}

/// carriesWebWords reports whether a search query still carries the words
/// that said WHERE to search ("web for vlc" from "search the web for vlc"):
/// they are not what is searched for.
pub fn carries_web_words(query: &str) -> bool {
    query
        .to_lowercase()
        .split_whitespace()
        .any(|w| matches!(w, "web" | "online" | "internet"))
}

/// webSearchWanted reports whether a search is looked up on the web: the
/// request says so ("search the web", "online", "google"), or its query is a
/// question about something ("what is vlc", "how to ...") rather than a file
/// or folder name on this computer.
pub fn web_search_wanted(text: &str, query: &str, path: Option<&Value>) -> bool {
    if let Some(p) = path.and_then(|v| v.as_str())
        && !p.is_empty()
    {
        return false;
    }
    let low = text.to_lowercase();
    if [
        "web",
        "online",
        "internet",
        "google",
        "duckduckgo",
        "wikipedia",
    ]
    .iter()
    .any(|w| low.contains(w))
    {
        return true;
    }
    let q = query.trim().to_lowercase();
    [
        "what is",
        "what are",
        "what's",
        "who is",
        "who was",
        "how to",
        "how do",
        "how does",
        "why ",
        "where can",
        "when was",
        "when is",
        "meaning of",
        "definition of",
        "which ",
    ]
    .iter()
    .any(|pre| q.starts_with(pre))
}

/// indexToken returns the first position of a token in a token list (-1 when
/// absent).
pub fn index_token(tokens: &[String], want: &str) -> isize {
    tokens
        .iter()
        .position(|w| w == want)
        .map_or(-1, |i| i as isize)
}

/// pageChromeTarget reports whether a concept is part of the browser's own
/// interface (its tabs, toolbar, menus) rather than the page it shows: a
/// named text ("About") is looked for in the page content before it is taken
/// for a tab.
pub fn page_chrome_target(g: &Graph, id: &str) -> bool {
    if id == "browser.chrome" || g.has_part_to(id, "browser.chrome") {
        return true;
    }
    ["browser.tab", "browser.entry", "browser.menu", "net.scheme"]
        .iter()
        .any(|p| id == *p || id.starts_with(&format!("{p}.")) || g.is_a(id, p))
}

/// pageContentTarget reports whether a concept is the page content itself (the
/// web page or the site shown) rather than a piece of the browser's own
/// interface: a click the request says is on page words ("click on About
/// website", after the previous request "go to freebsd.org") picks the words
/// in the page, never a tab.
pub fn page_content_target(_g: &Graph, id: &str) -> bool {
    matches!(
        id,
        "web.page"
            | "web-page"
            | "web.site"
            | "web.page.content"
            | "web.page.text"
            | "web.page.nav"
            | "web.page.header"
    )
}

/// pageWord reports whether a word names a page or a site in general ("about
/// website" — the website is where the words are, not the words themselves).
pub fn page_word(w: &str) -> bool {
    matches!(
        w,
        "website" | "webpage" | "site" | "page" | "web" | "internet" | "html" | "content"
    )
}

/// chromeWord reports whether a word names part of the browser's own
/// interface (a tab, the address bar, a navigation button), not the page.
pub fn chrome_word(w: &str) -> bool {
    matches!(
        w,
        "tab"
            | "tabs"
            | "address"
            | "url"
            | "reload"
            | "refresh"
            | "back"
            | "forward"
            | "stop"
            | "home"
            | "bookmark"
            | "bookmarks"
            | "star"
            | "menu"
            | "downloads"
            | "history"
            | "extension"
            | "profile"
            | "close"
            | "minimize"
            | "maximize"
            | "window"
            | "title"
            | "bar"
            | "toolbar"
            | "button"
            | "browser"
    )
}

/// browserContextOnScreen reports whether a browser is part of the current
/// context: a site is shown in its address bar, or its window, tab strip or
/// page is on screen.
pub fn browser_context_on_screen(_g: &Graph, rc: &ResolveContext) -> bool {
    if !rc.site.is_empty() {
        return true;
    }
    if rc.on_screen.is_none() {
        return false;
    }
    [
        "browser.tab",
        "browser.tab-bar",
        "desktop.web-browser",
        "browser.window",
        "web.site",
        "web.page",
        "browser.viewport",
    ]
    .iter()
    .any(|id| rc.on_screen(id))
}

/// entryNamed finds the concept a menu entry name refers to ("settings" in
/// "settings submenu"): the best alias phrase met in the qualifier words,
/// routed by the context of the whole request.
pub fn entry_named(
    g: &Graph,
    qual: &[String],
    rc: &ResolveContext,
    _vocab: &HashSet<String>,
) -> Option<Arc<Concept>> {
    if qual.is_empty() {
        return None;
    }
    let ctx = if rc.whole.is_empty() {
        HashSet::new()
    } else {
        context_tokens(g, &rc.whole, &[qual.to_vec()])
    };
    struct Cand {
        c: Arc<Concept>,
        phrase: Vec<String>,
        route: f64,
    }
    let mut cands: Vec<Cand> = Vec::new();
    let table = alias_table(g);
    let mut seen: HashSet<usize> = HashSet::new();
    for &i in &table.objects {
        let e = &table.phrases[i];
        let c = &e.c;
        if c.passive || c.hidden {
            continue;
        }
        if contains_phrase(qual, &e.phrase).is_none() {
            continue;
        }
        // One candidate per concept, its first matching alias.
        if !seen.insert(Arc::as_ptr(c) as usize) {
            continue;
        }
        cands.push(Cand {
            route: route_score(g, c, &ctx, rc),
            c: c.clone(),
            phrase: e.phrase.clone(),
        });
    }
    if cands.is_empty() {
        return None;
    }
    cands.sort_by(|i, j| {
        i.phrase
            .len()
            .cmp(&j.phrase.len())
            .reverse()
            .then_with(|| {
                i.route
                    .partial_cmp(&j.route)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .reverse()
            })
            .then_with(|| {
                if i.c.taskable != j.c.taskable {
                    if i.c.taskable {
                        std::cmp::Ordering::Less
                    } else {
                        std::cmp::Ordering::Greater
                    }
                } else {
                    i.c.prior
                        .partial_cmp(&j.c.prior)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .reverse()
                        .then_with(|| i.c.id.cmp(&j.c.id))
                }
            })
    });
    Some(cands.remove(0).c)
}

/// uniq returns the list without duplicates, in order.
pub fn uniq(input: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for v in input {
        if seen.insert(v.clone()) {
            out.push(v.clone());
        }
    }
    out
}

/// isNumberToken reports whether a token is a plain or word number.
pub fn is_number_token(w: &str) -> bool {
    pixel_count(w).is_some() || word_number(w).is_some()
}

pub fn is_time_unit_token(w: &str) -> bool {
    matches!(
        w,
        "second"
            | "seconds"
            | "sec"
            | "minute"
            | "minutes"
            | "min"
            | "hour"
            | "hours"
            | "hr"
            | "millisecond"
            | "milliseconds"
            | "ms"
    )
}

/// wordNumbers are the numbers a request may spell out (for durations).
fn word_number(w: &str) -> Option<i64> {
    Some(match w {
        "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        "fifteen" => 15,
        "twenty" => 20,
        "thirty" => 30,
        "forty" => 40,
        "fifty" => 50,
        "sixty" => 60,
        "a" => 1,
        "an" => 1,
        _ => return None,
    })
}

/// waitDurationMs reads a wait duration from the tokens ("wait for 5 minutes",
/// "wait 30 seconds", "wait a minute"): a time unit, with the number before
/// it when one was spoken (the article of "a minute" is dropped by the
/// tokenizer, so a unit with no number before it counts as one).
pub fn wait_duration_ms(tokens: &[String]) -> Option<i64> {
    for (i, t) in tokens.iter().enumerate() {
        let mult: i64 = match t.as_str() {
            "millisecond" | "milliseconds" | "ms" => 1,
            "second" | "seconds" | "sec" => 1000,
            "minute" | "minutes" | "min" => 60 * 1000,
            "hour" | "hours" | "hr" => 60 * 60 * 1000,
            _ => continue,
        };
        let mut n = 1i64;
        if i > 0 {
            if let Some(v) = pixel_count(&tokens[i - 1]) {
                n = v;
            } else if let Some(v) = word_number(&tokens[i - 1]) {
                n = v;
            }
        }
        if n <= 0 {
            continue;
        }
        let mut ms = n * mult;
        if ms > 24 * 60 * 60 * 1000 {
            ms = 24 * 60 * 60 * 1000;
        }
        return Some(ms);
    }
    None
}

/// sameTokens reports whether two token lists are identical.
pub fn same_tokens(a: &[String], b: &[String]) -> bool {
    a == b
}

/// correctTypos reads a misspelled word as the nearest word the concept space
/// knows, when it is one small slip away (a transposition, a missing or extra
/// letter: "mneu" → menu, "temirnal" → terminal, "chnage" → change) and the
/// nearest word is unambiguous. Words that are already known, numbers, paths,
/// URLs and names carrying symbols are never touched, and a word with two
/// equally near candidates is left as typed.
pub fn correct_typos(tokens: &[String], vocab: &HashSet<String>) -> Vec<String> {
    let mut out = tokens.to_vec();
    // The candidate words are bucketed by length once, and only when the
    // request has a word the vocabulary does not know: an unknown word can
    // only come from a word of a nearby length. The reading does not depend
    // on the order candidates are tried in: two distinct words at the same
    // best distance leave the word as typed.
    let mut by_len: Option<Vec<Vec<&String>>> = None;
    for (i, w) in tokens.iter().enumerate() {
        if vocab.contains(w) || w.len() < 4 || !is_alpha_word(w) {
            continue;
        }
        let by_len = by_len.get_or_insert_with(|| {
            let mut buckets: Vec<Vec<&String>> = Vec::new();
            for v in vocab.iter().filter(|v| v.len() >= 4) {
                let n = v.len();
                if buckets.len() <= n {
                    buckets.resize_with(n + 1, Vec::new);
                }
                buckets[n].push(v);
            }
            buckets
        });
        // Short words get one edit only (a four-letter word must be a
        // transposition of another four-letter word: "mneu" → menu); long
        // words may be two slips away.
        let max_d: usize = if w.len() <= 6 { 1 } else { 2 };
        let (mut best, mut best_d, mut tie) = (String::new(), max_d + 1, false);
        let lw = w.len();
        for v in by_len.iter().skip(lw.saturating_sub(max_d)).take(2 * max_d + 1).flatten() {
            if lw == 4 && v.len() != 4 {
                continue;
            }
            let d = osa_distance(w, v);
            if d < best_d {
                best = v.to_string();
                best_d = d;
                tie = false;
            } else if d == best_d && **v != best {
                tie = true;
            }
        }
        if !best.is_empty() && best_d <= max_d && !tie {
            out[i] = best;
        }
    }
    out
}

/// osaDistance is the optimal string alignment distance (Levenshtein with an
/// adjacent transposition counted as one edit) — the slips a typed word makes.
pub fn osa_distance(a: &str, b: &str) -> usize {
    let (la, lb) = (a.len(), b.len());
    if la == 0 {
        return lb;
    }
    if lb == 0 {
        return la;
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    // The three rows fit on the stack for any word under 64 bytes (every word
    // of a request and of the vocabulary is far shorter); longer ones take the
    // heap.
    const STACK: usize = 64;
    if lb + 1 <= STACK {
        let mut rows = [0usize; 3 * STACK];
        osa_rows(a, b, &mut rows[..3 * (lb + 1)])
    } else {
        let mut rows = vec![0usize; 3 * (lb + 1)];
        osa_rows(a, b, &mut rows)
    }
}

/// One OSA distance over three rotating rows (`prev`, `cur`, `prev2`), each
/// `b.len() + 1` long, in one buffer.
fn osa_rows(a: &[u8], b: &[u8], rows: &mut [usize]) -> usize {
    let (la, lb) = (a.len(), b.len());
    let w = lb + 1;
    let (mut i_prev, mut i_cur, mut i_prev2) = (0usize, w, 2 * w);
    for j in 0..w {
        rows[i_prev + j] = j;
    }
    for i in 1..=la {
        rows[i_cur] = i;
        for j in 1..=lb {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            let mut d = (rows[i_prev + j] + 1).min(rows[i_cur + j - 1] + 1);
            let v = rows[i_prev + j - 1] + cost;
            if v < d {
                d = v;
            }
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                let v = rows[i_prev2 + j - 2] + 1;
                if v < d {
                    d = v;
                }
            }
            rows[i_cur + j] = d;
        }
        // Rotate: prev2 <- prev <- cur <- old prev2.
        let t = i_prev2;
        i_prev2 = i_prev;
        i_prev = i_cur;
        i_cur = t;
    }
    rows[i_prev + lb]
}

/// isAlphaWord reports whether a token is a plain word of letters: only those
/// are typo-corrected (a key combination "ctrl+c", a path, a number or a name
/// with symbols is something the request means literally).
pub fn is_alpha_word(w: &str) -> bool {
    !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase())
}

// ---- Websites: domains as values --------------------------------------------

/// reSiteDomain matches a website address written in a request: a host name
/// with a top-level domain ("kernel.org", "www.example.com/path",
/// "https://example.com").
pub static RE_SITE_DOMAIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:https?://)?(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,24}(?:/[^\s,;]*)?",
    )
    .expect("static regex")
});
/// reSiteIP matches a website address whose host is an IP address: a local
/// test page or a device on the network ("http://127.0.0.1:8001/",
/// "192.168.1.10:8080/x", "10.0.0.5"). Four dotted numbers are no domain name
/// (the domain pattern needs a letter top-level domain), so an address of an
/// IP host is read on its own.
pub static RE_SITE_IP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:https?://)?\d{1,3}(?:\.\d{1,3}){3}(?::\d{1,5})?(?:/[^\s,;]*)?")
        .expect("static regex")
});
/// reSiteHostPort matches a website address with an explicit port: a host
/// name or "localhost" followed by ":port" ("localhost:8000",
/// "r4a.test:8001/", "http://example.com:8080/x"). The bare host and port are
/// the site ("localhost:8001"); a time ("10:30") has no dotted host and is no
/// address.
pub static RE_SITE_HOST_PORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:https?://)?(?:localhost|(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?):\d{1,5}(?:/[^\s,;]*)?").expect("static regex")
});

/// siteAddressHost is the host of a written address: no scheme, no path, no
/// trailing dot. "127.0.0.1:8001" stays "127.0.0.1:8001" (the port names the
/// site as much as the host does).
pub fn site_address_host(raw: &str) -> String {
    let mut host = raw;
    if let Some(i) = host.find("://") {
        host = &host[i + 3..];
    }
    if let Some(i) = host.find(['/', '?', '#']) {
        host = &host[..i];
    }
    host.trim_end_matches('.').to_lowercase()
}

/// isIPv4Host reports whether s is four decimal numbers separated by dots
/// ("127.0.0.1", "192.168.1.10"): an IP host, not a domain name.
pub fn is_ipv4_host(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    for p in parts {
        if p.is_empty() || p.len() > 3 {
            return false;
        }
        let mut n = 0i64;
        for r in p.chars() {
            if !r.is_ascii_digit() {
                return false;
            }
            n = n * 10 + r.to_digit(10).unwrap_or(0) as i64;
        }
        if n > 255 {
            return false;
        }
    }
    true
}

/// domainFileExt are endings that look like a top-level domain but name a
/// file ("notes.md", "config.json", "image.png"): the word before them is a
/// file name, not a website address.
fn is_domain_file_ext(tld: &str) -> bool {
    matches!(
        tld,
        "txt"
            | "md"
            | "json"
            | "xml"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "log"
            | "html"
            | "htm"
            | "css"
            | "js"
            | "ts"
            | "jsx"
            | "tsx"
            | "go"
            | "py"
            | "rb"
            | "rs"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "java"
            | "php"
            | "sh"
            | "bash"
            | "zsh"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "svg"
            | "webp"
            | "bmp"
            | "ico"
            | "pdf"
            | "doc"
            | "docx"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "csv"
            | "zip"
            | "tar"
            | "gz"
            | "bz2"
            | "xz"
            | "7z"
            | "rar"
            | "iso"
            | "deb"
            | "rpm"
            | "apk"
            | "dmg"
            | "exe"
            | "msi"
            | "mp3"
            | "wav"
            | "ogg"
            | "flac"
            | "mp4"
            | "mkv"
            | "avi"
            | "mov"
            | "webm"
    )
}

/// siteDomainIn returns the first website address in the text: its host (the
/// domain "kernel.org", or an IP or host with a port "127.0.0.1:8001") and
/// the address as written ("https://kernel.org/x"). A word before a file
/// ending ("notes.md") is a file name, not a site.
pub fn site_domain_in(text: &str) -> Option<(String, String)> {
    // An address whose host is an IP address or that carries a port comes
    // first: the domain pattern would read "example.com:8080/x" as the bare
    // "example.com" and loses the port, and reads no IP host at all.
    for (is_ip, re) in [(true, &*RE_SITE_IP), (false, &*RE_SITE_HOST_PORT)] {
        for loc in re.find_iter(text) {
            let raw = &text[loc.start()..loc.end()];
            let host = site_address_host(raw);
            if host.is_empty() {
                continue;
            }
            if is_ip {
                let h = match host.find(':') {
                    Some(i) => &host[..i],
                    None => &host,
                };
                if !is_ipv4_host(h) {
                    continue; // not an IP address (a version number: 1.2.3.4.5 read as 1.2.3.4)
                }
            }
            return Some((host, raw.to_string()));
        }
    }
    for loc in RE_SITE_DOMAIN.find_iter(text) {
        let raw = &text[loc.start()..loc.end()];
        let host = site_address_host(raw);
        let labels: Vec<&str> = host.split('.').collect();
        if labels.len() < 2 {
            continue;
        }
        let tld = labels[labels.len() - 1];
        if tld.len() < 2 || is_domain_file_ext(tld) {
            continue;
        }
        return Some((host, raw.to_string()));
    }
    None
}

/// pageElementResolution reads a request in the context of the page the open
/// browser shows: the elements a page can have are known (a link, a button, a
/// text block, a field, an image). A request that names one of them ("click on
/// the button amd64", "press the orange button amd64", "type in the field")
/// targets that element of the page — the page's own element, found where it
/// is on the page and clicked there. A request that names the site's own
/// content ("download latest stable kernel" while kernel.org is open) is
/// about a link on that page, not about the word elsewhere in the world.
///
/// A page has its own "Download" button and its own "Downloads" link, beside
/// the browser's own downloads button: what the request says is clicked on the
/// page is the page's element ("click on the downloads button", "open the
/// download page") — the word "download" names the element, not the browser's
/// download panel.
pub fn page_element_resolution(
    g: &Graph,
    text: &str,
    site: &str,
    tokens: &[String],
) -> Option<Resolution> {
    if tokens.is_empty() {
        return None;
    }
    // A request about a tab of the browser's strip ("right click on the tab
    // with wikipedia", "close the tab with kernel") names the strip, not an
    // element inside the page, even when the page has a link with that word.
    if contains_any_token(tokens, &["tab", "tabs"]) {
        return None;
    }
    // A question about the page ("what links are on the page", "show me
    // where you see freeBSD text on the screen") is answered by the QA path,
    // not turned into a click or scroll on a page element: the page element
    // only supplied the words "links"/"text" of the question. (Go had no
    // guard here; the show question was the first one fixed, and every
    // question naming a page element kind fell into the click/scroll path.)
    if parse_question(text, "", "").is_some() {
        return None;
    }
    let has_click = contains_any_token(
        tokens,
        &[
            "click", "press", "select", "follow", "tap", "hit", "push", "choose",
        ],
    );
    let has_download = contains_any_token(tokens, &["download", "downloading", "fetch"]);
    let has_open = contains_any_token(tokens, &["open", "visit", "browse"]);
    let page_kind = contains_any_token(tokens, &["page", "pages", "webpage", "webpages"]);
    // The kind of element the request names.
    let mut elem_id = String::new();
    let mut kind_words: HashSet<String> = HashSet::new();
    let mut pick = |id: &str, words: &[&str]| {
        if !elem_id.is_empty() {
            return;
        }
        for w in words {
            if contains_any_token(tokens, &[*w]) {
                elem_id = id.to_string();
                kind_words.extend(words.iter().map(|s| s.to_string()));
                return;
            }
        }
    };
    pick(
        "web.page.button",
        &["button", "buttons", "btn", "tab-button"],
    );
    pick(
        "web.page.input",
        &[
            "field",
            "input",
            "textbox",
            "text-field",
            "entry",
            "search-box",
        ],
    );
    pick("web.page.link", &["link", "links", "hyperlink"]);
    pick(
        "web.page.text-block",
        &["text", "paragraph", "heading", "block"],
    );
    pick("web.page.image", &["image", "picture", "logo", "thumbnail"]);
    let kind_named = !elem_id.is_empty();
    // "open the download page", "the docs page": a page named by its own
    // words is one of the page's links.
    if elem_id.is_empty() && page_kind && (has_open || has_click) {
        elem_id = "web.page.link".to_string();
    }
    let action_id = if has_click {
        // "click on the downloads button": the click is what is asked, and
        // "downloads" labels the page's element.
        "act.click"
    } else if has_download && elem_id == "web.page.button" {
        "act.click"
    } else if has_download && has_open && (page_kind || elem_id == "web.page.link") {
        // "open the download page" opens the page's link; it does not
        // download from the site.
        "act.click"
    } else if has_open
        && elem_id.is_empty()
        && contains_any_token(tokens, &["download", "downloads"])
    {
        // "open downloads": the page's own downloads link, not the file
        // manager's Downloads folder — a browser page is shown.
        "act.click"
    } else if has_download {
        "act.download"
    } else if has_open && (page_kind || contains_any_token(tokens, &["downloads"])) {
        "act.click"
    } else if !elem_id.is_empty() {
        // "the sha512 link" with the page shown: the link is clicked.
        "act.click"
    } else {
        ""
    };
    if action_id.is_empty() {
        return None;
    }
    let a = g.get(action_id)?;
    let mut host = site.to_string();
    // Without a known site the page itself is the context (a browser page is
    // on screen): the request must name a kind of page element by its own
    // words, and must not be about another program's interface ("click the
    // button in the terminal" is the terminal's button).
    // A literal the request writes out — a file / archive name
    // ("download-me.txt", "hello-2.12.tar.gz"), a name after "named"/
    // "called", quoted text — is hidden from the concept matching (its
    // words name nothing of the space: "tar" there is not the tar program),
    // but it is the text of the page's element: the selector reads it from
    // the request as written.
    let lit_words = page_literal_words(text);
    let lit_set: HashSet<&String> = lit_words.iter().collect();
    if site.is_empty() {
        let vocab = vocabulary(g);
        let prog_toks: Vec<String> = tokens
            .iter()
            .filter(|t| !lit_set.contains(t))
            .cloned()
            .collect();
        for p in programs_in_text(g, &prog_toks, &vocab) {
            if !g.is_a(&p.id, "desktop.web-browser") && !not_a_program_word(&prog_toks, &p) {
                return None;
            }
        }
        if elem_id.is_empty() && !has_click && !has_download {
            return None;
        }
    }
    if let Some(i) = host.find(['/', '?', '#']) {
        host = host[..i].to_string();
    }
    let mut name = String::new();
    if !host.is_empty() {
        let low_host = host.trim().to_lowercase();
        let labels: Vec<&str> = low_host.trim_matches('.').split('.').collect();
        if labels.len() < 2 {
            return None;
        }
        name = labels[0].to_string();
    }
    let named = !name.is_empty() && tokens.iter().any(|tok| same_site_name(tok, &name));
    // The words that pick what on the page: all of them but the action's,
    // the element kind's, the site's own name, the filler words and the look
    // the request described (a colour, a size, a shape is not the label).
    let mut look_words: HashSet<String> = HashSet::new();
    if let Some(vh) = parse_visual_hints(text) {
        for c in &vh.colors {
            if !c.word.is_empty() {
                look_words.insert(c.word.to_lowercase());
            }
            look_words.insert(c.family.clone());
        }
        for sz in &vh.sizes {
            look_words.insert(sz.size.clone());
            if !sz.word.is_empty() {
                look_words.insert(sz.word.to_lowercase());
            }
        }
        for sh in &vh.shapes {
            look_words.insert(sh.shape.clone());
            if !sh.word.is_empty() {
                look_words.insert(sh.word.to_lowercase());
            }
            // A round or X thing on the page is no rectangle-shaped button
            // (the button concept requires a rectangular shape): the
            // described look finds it as a page element.
            if sh.shape == "circle" || sh.shape == "x" {
                return None;
            }
        }
        if !vh.kind.is_empty() {
            look_words.insert(vh.kind.clone());
        }
    }
    // "download"/"downloads" is the label of the element the request
    // clicks on the page ("the download button", "open the download page");
    // it is the action only when the request asks to download something.
    let download_label = has_click || kind_named || page_kind || has_open;
    let mut selectors: Vec<String> = Vec::new();
    let mut verb_seen = false;
    for tok in tokens {
        if kind_words.contains(tok) || is_page_filler(tok) || look_words.contains(tok) {
            continue;
        }
        if tok == "neg" || tok == "minus" {
            // A hyphen in a name ("hello-2.12.tar.gz") tokenizes to "neg":
            // it is no word of the page's text.
            continue;
        }
        if matches!(
            tok.as_str(),
            "download" | "downloads" | "downloading" | "fetch"
        ) {
            if !download_label {
                verb_seen = true;
                continue;
            }
            // "downloads" is the page's own label here, not the browser's.
            selectors.push(tok.clone());
            continue;
        }
        if chrome_word(tok) {
            // A word of the browser's own interface is not the label of a
            // page element ("click the browser's menu button" is chrome).
            continue;
        }
        if page_word(tok) {
            // "page" names the kind of thing the element is ("the download
            // page"), not its label.
            continue;
        }
        if action_words().contains(tok) {
            // The first action word is the verb ("click ..."); an action
            // word after it names the element ("click Dismiss for 7 days":
            // "dismiss" is the word on the page's button, not the goal).
            if !verb_seen {
                verb_seen = true;
                continue;
            }
            if has_click || kind_named || page_kind {
                selectors.push(tok.clone());
            }
            continue;
        }
        if same_site_name(tok, &name) && !download_label {
            continue;
        }
        if elem_id.contains("text-block") && tok == "text" {
            continue;
        }
        if tok.chars().count() < 2 && !has_digit(tok) {
            // The possessive's "s" is no label; a digit ("7") is.
            continue;
        }
        selectors.push(tok.clone());
    }
    // A quoted phrase is the name of the thing on the page ("click 'Dismiss
    // for 7 days'"), stripped from the action's tokens before matching: its
    // words are the selector, quoted or not ("click Dismiss for 7 days").
    let q = quoted_text(text);
    if !q.is_empty() {
        let mut qs: Vec<String> = Vec::new();
        for w in tokenize(&q.to_lowercase()) {
            if is_page_filler(&w)
                || w == "neg"
                || w == "minus"
                || (w.chars().count() < 2 && !has_digit(&w))
            {
                continue;
            }
            qs.push(w);
        }
        if !qs.is_empty() {
            selectors = qs;
        }
    }
    // A literal the concept matching hid (a file name masked out of the
    // request, a name after "named", quoted text read another way) is still
    // the text of the element on the page: when its words are not all in the
    // selector yet, they lead it, in the order written ("hello-2.12.tar.gz"
    // is "hello 2 12 tar gz").
    if !lit_words.is_empty() && !all_words_in(&lit_words, &selectors) {
        let mut lits: Vec<String> = Vec::new();
        for w in &lit_words {
            // An action word inside the literal is part of the text written
            // out ("click 'Dismiss for 7 days'", "download-me.txt"), not the
            // request's verb.
            if kind_words.contains(w)
                || is_page_filler(w)
                || chrome_word(w)
                || page_word(w)
                || look_words.contains(w)
                || same_site_name(w, &name)
                || w == "neg"
                || w == "minus"
            {
                continue;
            }
            if !contains_string(&lits, w) {
                lits.push(w.clone());
            }
        }
        if !lits.is_empty() {
            let mut rest: Vec<String> = Vec::new();
            for w in &selectors {
                if lit_words.contains(w) || lits.contains(w) || action_words().contains(w) {
                    continue;
                }
                rest.push(w.clone());
            }
            selectors = lits.into_iter().chain(rest).collect();
        }
    }
    if elem_id.is_empty() {
        if named {
            // The page's own content is named by the site's name ("download
            // latest stable kernel" on kernel.org): a link of that page.
            elem_id = "web.page.link".to_string();
        } else if has_download && contains_page_anchor(&selectors) {
            // "download version 6.1.197": the version written in the link's
            // text names the link on the page.
            elem_id = "web.page.link".to_string();
        } else if has_open && contains_any_token(tokens, &["download", "downloads"]) {
            elem_id = "web.page.link".to_string();
        } else if has_click && !selectors.is_empty() && !all_chrome_words(&selectors) {
            if !quoted_text(text).is_empty() || contains_page_anchor(&selectors) {
                // "click 'Dismiss for 7 days'", "click Dismiss for 7 days":
                // an element of the page whose text names it — a button, a
                // link, a row of text (the banner). The digit is the reliable
                // anchor its words are matched around.
                elem_id = "web.page.element".to_string();
            } else {
                // "click About": the page's link that names the words.
                elem_id = "web.page.link".to_string();
            }
        } else {
            return None;
        }
    }
    if selectors.is_empty() && (site.is_empty() || !kind_named) {
        return None;
    }
    let c = g.get(&elem_id)?;
    let where_ = if site.is_empty() {
        "the page shown in the browser".to_string()
    } else {
        format!("the {site} page shown in the browser")
    };
    let joined = selectors.join(" ");
    let mut res = new_resolution(
        &c.id,
        &c.name,
        &a.id,
        &a.name,
        0.85,
        tokens.to_vec(),
        &format!("on {where_}: the {} is an element of that page", c.name),
        &c.id,
    );
    res.params
        .insert("site".to_string(), Value::String(site.to_string()));
    res.params
        .insert("select".to_string(), Value::String(joined.clone()));
    res.params
        .insert("query".to_string(), Value::String(joined));
    if elem_id == "web.page.link" {
        res.reason = format!(
            "on {where_}: the request names the site's own content, so it is a link on that page"
        );
    }
    Some(res)
}

/// containsPageAnchor reports whether selector words name a specific item of
/// the page by a reliable anchor: a version number, a digit ("6.1.197",
/// "sha512"), which the letter reader reads where it may misread letters.
pub fn contains_page_anchor(sel: &[String]) -> bool {
    sel.iter().any(|w| has_digit(w))
}

pub fn has_digit(s: &str) -> bool {
    s.chars().any(|r| r.is_ascii_digit())
}

/// allChromeWords reports whether every word names the browser's own interface
/// ("address", "toolbar", "menu"): such words are never a page element's label.
pub fn all_chrome_words(words: &[String]) -> bool {
    words
        .iter()
        .all(|w| chrome_word(w) || page_word(w) || action_words().contains(w))
}

// A literal name written out in a request about a page element: quoted or
// backticked text, a name after "named"/"called", and a file-like name
// ("download-me.txt", "hello-2.12.tar.gz").
static RE_LIT_QUOTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("[\"`]([^\"`]{1,80})[\"`]").expect("static regex"));
static RE_LIT_SQUOTED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("(?:^|\\s)'([^']{1,80})'(?:\\s|$|[.,;:])").expect("static regex"));
static RE_LIT_NAMED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("(?i)\\b(?:named|called)\\s+[\"'`]?([^\\s,;]+)[\"'`]?").expect("static regex")
});
static RE_LIT_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("[A-Za-z0-9][A-Za-z0-9_-]*(?:\\.[A-Za-z0-9]{1,8})+").expect("static regex")
});

/// pageLiteralWords returns the words of the literal names a request about a
/// page's element writes out, as the page would read them (lower case, split
/// on punctuation: "hello-2.12.tar.gz" is "hello 2 12 tar gz").
pub fn page_literal_words(text: &str) -> Vec<String> {
    let mut lits: Vec<String> = Vec::new();
    for m in RE_LIT_QUOTED.captures_iter(text) {
        lits.push(m.get(1).map_or(String::new(), |g| g.as_str().to_string()));
    }
    for m in RE_LIT_SQUOTED.captures_iter(text) {
        lits.push(m.get(1).map_or(String::new(), |g| g.as_str().to_string()));
    }
    for m in RE_LIT_NAMED.captures_iter(text) {
        lits.push(m.get(1).map_or(String::new(), |g| g.as_str().to_string()));
    }
    for m in RE_LIT_FILE.find_iter(text) {
        if site_domain_in(m.as_str()).is_some() {
            continue; // a website address is the site, not the text of an element
        }
        // A dotted number ("6.1.197") is a version in the page's words, not a
        // literal name: the request's own words order it (the selector keeps
        // "version 6 1 197").
        if !m
            .as_str()
            .to_lowercase()
            .contains(|c: char| c.is_ascii_lowercase())
        {
            continue;
        }
        lits.push(m.as_str().to_string());
    }
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for l in lits {
        let low = l.to_lowercase();
        for w in low.split(|r: char| !(r.is_ascii_lowercase() || r.is_ascii_digit())) {
            if w.is_empty() || seen.contains(w) {
                continue;
            }
            seen.insert(w.to_string());
            out.push(w.to_string());
        }
    }
    out
}

/// allWordsIn reports whether every word of words is in list.
pub fn all_words_in(words: &[String], list: &[String]) -> bool {
    words.iter().all(|w| contains_string(list, w))
}

/// pageFiller are the words of a request about a page's element that do not
/// name it ("on", "the", "please").
pub fn is_page_filler(w: &str) -> bool {
    matches!(
        w,
        "on" | "in"
            | "at"
            | "the"
            | "a"
            | "an"
            | "this"
            | "that"
            | "of"
            | "to"
            | "please"
            | "named"
            | "called"
            | "with"
            | "its"
            | "it"
            | "one"
            | "ones"
            | "no"
            | "nope"
            | "not"
            | "mean"
            | "meant"
            | "said"
    )
}

/// scrollSpeed reads how fast the request asks to scroll: "very slowly" and
/// "slowly" are small steps (a smooth, slow scroll), "fast"/"quickly" big
/// ones. "" when the request names no speed.
pub fn scroll_speed(tokens: &[String]) -> String {
    let (mut very_slow, mut slow, mut fast) = (false, false, false);
    for (i, w) in tokens.iter().enumerate() {
        match w.as_str() {
            "slowly" | "slow" | "gently" | "slowly-way" => slow = true,
            "very" | "really" | "extremely" | "super" => {
                if i + 1 < tokens.len()
                    && matches!(
                        tokens[i + 1].as_str(),
                        "slowly" | "slow" | "gentle" | "gently"
                    )
                {
                    very_slow = true;
                }
            }
            "fast" | "quickly" | "quick" | "rapidly" | "fastly" => fast = true,
            _ => {}
        }
    }
    if very_slow {
        "very slowly".to_string()
    } else if slow {
        "slowly".to_string()
    } else if fast {
        "fast".to_string()
    } else {
        String::new()
    }
}

/// sameSiteName reports whether a word is the host's name allowing for the
/// letter reader's classic misreads: "rn" read as "m" and a bare bar (l/I)
/// read as the other ("kernel" ~ "kemeI").
pub fn same_site_name(word: &str, name: &str) -> bool {
    if word.is_empty() || name.is_empty() {
        return false;
    }
    let norm = |s: &str| -> String {
        let s = s.to_lowercase().replace("rn", "m");
        // Go's Replacer: "l"→"i" and "1"→"i" in one pass.
        s.chars()
            .map(|c| if c == 'l' || c == '1' { 'i' } else { c })
            .collect()
    };
    let (w, n) = (norm(word), norm(name));
    if w.len() < 3 || n.len() < 3 {
        return false;
    }
    w == n || w.starts_with(&n) || n.starts_with(&w)
}

/// siteResolution maps a request that names a website address to the site:
/// the domain is the object (web.site) and the action is what the request asks
/// of it — open it in the browser ("go to", "visit", "open", "browse to"), or
/// download from it. When a browser is open now the request is bound to that
/// browser (the current context): the site is opened in the browser that is
/// already there instead of starting another one.
pub fn site_resolution(
    g: &Graph,
    text: &str,
    domain: &str,
    url: &str,
    tokens: &[String],
    rc: &ResolveContext,
) -> Option<Resolution> {
    let c = g.get("web.site")?;
    // The clause that names the address decides what is asked of the site:
    // "go to kernel.org and download ..." opens the site; "download from
    // kernel.org" downloads from it. The address itself is no request: the
    // word "download" inside it (download.freebsd.org) does not ask for a
    // download — only the words around the address do.
    let mut word_part = text.to_string();
    for cl in clauses(text) {
        if let Some((d, raw)) = site_domain_in(&cl)
            && d == domain
        {
            word_part = cl.replacen(&raw, " ", 1);
            break;
        }
    }
    let (mut action_id, mut action_name, mut conf) =
        ("act.open".to_string(), "open".to_string(), 0.9f64);
    let mut reason = format!("website address {domain:?}");
    if let Some(a) = g.get("act.download")
        && contains_any_token(&tokenize(&word_part), &["download", "downloading", "fetch"])
    {
        action_id = a.id.clone();
        action_name = a.name.clone();
        conf = 0.85;
        reason += "; the site is where the download comes from";
    }
    let mut res = new_resolution(
        &c.id,
        &c.name,
        &action_id,
        &action_name,
        conf,
        tokens.to_vec(),
        &reason,
        &c.id,
    );
    res.params
        .insert("domain".to_string(), Value::String(domain.to_string()));
    res.params
        .insert("url".to_string(), Value::String(url.to_string()));
    if rc.on_screen("desktop.web-browser") {
        res.params.insert(
            "context".to_string(),
            Value::String("desktop.web-browser".to_string()),
        );
        res.reason += "; in the browser open now (current context)";
    }
    Some(res)
}

// ---- Window placement requests ------------------------------------------------
//
// The word-level alias match reads a single verb and a single object; where
// two windows are placed relative to each other ("tile windows side by
// side", "move terminal to the left half and calculator to the right half",
// "put the calculator next to the terminal", "cover half of the calculator",
// "put its window over the calculator") or one axis of a window is maximized
// ("maximize vertically"), the request is read here into the action and the
// roles the engine needs.

static RE_COVER_VERB: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bcover\b").expect("static regex"));
static RE_PUT_OVER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:put|place|move|set)\b.*\b(?:over|above|on top of)\b")
        .expect("static regex")
});
static RE_TILE_VERB: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:tile|tiling|snap|split screen|split the screen|side[- ]by[- ]side)\b")
        .expect("static regex")
});
/// "takes exactly half of the screen", "half the screen", "fills half of it"
static RE_HALF_SCREEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bhalf\b(?:\s+of)?(?:\s+(?:the|this|my))?\s+(?:screen|display|desktop)\b")
        .expect("static regex")
});
static RE_NEXT_TO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:next to|beside|alongside)\b").expect("static regex"));

/// TextProgram is a program named in a request and where its name sits in
/// the request's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextProgram {
    pub id: String,
    pub at: usize,
    pub end: usize,
}

/// notAProgramWord reports whether a program "named" in a request is really a
/// common word whose alias is a single short token ("so" is also the shared
/// object of code.library, "box" a container).
pub fn not_a_program_word(tokens: &[String], p: &TextProgram) -> bool {
    if p.end - p.at != 1 || p.at >= tokens.len() {
        return false;
    }
    matches!(
        tokens[p.at].as_str(),
        "so" | "it"
            | "in"
            | "on"
            | "to"
            | "a"
            | "an"
            | "the"
            | "is"
            | "be"
            | "as"
            | "or"
            | "and"
            | "do"
            | "go"
            | "no"
            | "up"
            | "my"
            | "we"
            | "he"
            | "she"
            | "they"
            | "you"
            | "i"
            | "one"
            | "new"
            | "all"
            | "any"
            | "box"
            | "app"
            | "run"
            | "set"
            | "use"
            | "get"
            | "add"
            | "top"
            | "bar"
            | "map"
            | "key"
            | "pad"
            | "tab"
            | "log"
            | "cpu"
            | "ram"
            | "gpu"
            | "io"
            | "os"
            | "vm"
            | "db"
            | "ui"
            | "id"
            | "ip"
            | "us"
            | "ok"
            | "if"
            | "of"
            | "for"
            | "with"
            | "not"
            | "there"
            | "here"
            | "that"
            | "this"
            | "these"
            | "those"
    )
}

/// programsInText returns the programs the request names (its words matched
/// against each program's names and aliases), in the order written.
pub fn programs_in_text(g: &Graph, tokens: &[String], _vocab: &HashSet<String>) -> Vec<TextProgram> {
    #[derive(Clone)]
    struct Hit {
        id: String,
        at: usize,
        end: usize,
    }
    let mut hits: Vec<Hit> = Vec::new();
    let table = alias_table(g);
    let mut i = 0usize;
    while i < table.programs.len() {
        let c = table.phrases[table.programs[i]].c.clone();
        let (mut best_at, mut best_end) = (usize::MAX, 0usize);
        while i < table.programs.len() {
            let e = &table.phrases[table.programs[i]];
            if !Arc::ptr_eq(&e.c, &c) {
                break;
            }
            i += 1;
            let phrase = &e.phrase;
            if phrase.len() == 1 && !contains_phrase_words(tokens, phrase) {
                continue;
            }
            if let Some(at) = contains_phrase(tokens, phrase)
                && (best_at == usize::MAX
                    || at < best_at
                    || (at == best_at && phrase.len() > best_end - best_at))
            {
                best_at = at;
                best_end = at + phrase.len();
            }
        }
        if best_at != usize::MAX {
            hits.push(Hit {
                id: c.id.clone(),
                at: best_at,
                end: best_end,
            });
        }
    }
    // The same words may name programs under several ids: the longer phrase
    // wins ("file manager" is the generic file manager, never GNOME Files via
    // its one-word alias "files"→"file"), and of two names of the same length
    // at the same place the more specific one (the one that is a kind of the
    // other: app.calculator over desktop.calculator) is the program the
    // request names.
    let mut dedup: Vec<Hit> = Vec::new();
    for h in &hits {
        let mut drop = false;
        for o in &hits {
            if o.id == h.id {
                continue;
            }
            if o.at <= h.at && o.end >= h.end && (o.end - o.at) > (h.end - h.at) {
                drop = true; // h is only part of the longer name of o
                break;
            }
            if o.at == h.at && o.end == h.end && g.is_a(&o.id, &h.id) {
                drop = true; // o is a kind of h: the more specific one is named
                break;
            }
        }
        if !drop {
            dedup.push(h.clone());
        }
    }
    dedup.sort_by(|i, j| i.at.cmp(&j.at));
    dedup
        .into_iter()
        .map(|h| TextProgram {
            id: h.id,
            at: h.at,
            end: h.end,
        })
        .collect()
}

pub fn contains_phrase_words(tokens: &[String], phrase: &[String]) -> bool {
    contains_phrase(tokens, phrase).is_some()
}

/// tokenIndex returns the first index of a word in the tokens, -1 when absent.
pub fn token_index(tokens: &[String], w: &str) -> isize {
    tokens
        .iter()
        .position(|t| t == w)
        .map_or(-1, |i| i as isize)
}

/// geometryAction reads the window-placement parts of a request that the
/// plain word match cannot express. It rewrites `res` in place and reports
/// whether the request is one of them.
pub fn geometry_action(g: &Graph, res: &mut Resolution, text: &str) -> bool {
    let low = text.to_lowercase();
    let vocab = vocabulary(g);
    let mut tokens = tokenize(text);
    for t in tokens.iter_mut() {
        *t = lemmatize(t, &vocab);
    }
    let mut progs = programs_in_text(g, &tokens, &vocab);
    let mentions_window = contains_any_token(&tokens, &["window", "windows"]);
    // "snap it to the left": "snap" is the verb (an alias of act.tile), not
    // the snap package tool the word also names — a program whose word is
    // the placement verb itself is not what the request names as a window.
    if RE_TILE_VERB.is_match(&low) {
        progs.retain(|p| {
            !(p.end - p.at == 1
                && matches!(
                    tokens[p.at].as_str(),
                    "snap" | "snapping" | "tile" | "tiling"
                ))
        });
    }

    // ---- Maximizing one axis ---------------------------------------------
    if res.action_id == "act.maximize" {
        let mut axis = "";
        for w in &tokens {
            match w.as_str() {
                "vertical" | "vertically" => axis = "vertical",
                "horizontal" | "horizontally" => axis = "horizontal",
                _ => {}
            }
        }
        // "the vertical size of the screen" / "full height"
        if axis.is_empty() {
            if low.contains("vertical")
                || low.contains("full height")
                || low.contains("full-height")
                || low.contains("screen height")
            {
                axis = "vertical";
            } else if low.contains("horizontal")
                || low.contains("full width")
                || low.contains("full-width")
                || low.contains("screen width")
            {
                axis = "horizontal";
            }
        }
        if !axis.is_empty() {
            res.params
                .insert("axis".to_string(), Value::String(axis.to_string()));
            res.reason +=
                &format!("; maximized along the {axis} axis only (the other axis stays as it is)");
            // No window named ("maximize horizontally"): the window in front
            // of the person, not the display.
            if matches!(res.concept_id.as_str(), "display" | "desktop")
                || matches!(res.act_on.as_str(), "display" | "desktop")
            {
                if let Some(c) = g.get(C_WINDOW) {
                    res.concept_id = c.id.clone();
                    res.concept_name = c.name.clone();
                    res.act_on = c.id.clone();
                }
            }
            return true;
        }
    }

    // ---- Covering another window -----------------------------------------
    // "cover half of the calculator", "using its window cover half of the
    // calculator", "put the terminal window over the calculator".
    if (RE_COVER_VERB.is_match(&low) || RE_PUT_OVER.is_match(&low))
        && (mentions_window
            || !progs.is_empty()
            || contains_any_token(&tokens, &["its", "it"])
            || low.contains("its window"))
    {
        // The window covered is the thing the resolver already picked as the
        // object (the last named thing); another program named is the window
        // that covers it.
        let mut target_id = res.concept_id.clone();
        if !res.act_on.is_empty()
            && res.act_on != C_WINDOW
            && res.act_on != "display"
            && res.act_on != "desktop"
        {
            target_id = res.act_on.clone();
        }
        if target_id == C_WINDOW || target_id == "display" || target_id == "desktop" {
            // a window named generically: the target is the window named
            // after "over"/"of"; the resolver's object is what it picked.
            target_id = res.concept_id.clone();
        }
        // The covering window: another program named in the request, or the
        // one the step before just opened ("its window").
        for p in &progs {
            if p.id == target_id || g.is_a(&p.id, &target_id) || g.is_a(&target_id, &p.id) {
                continue;
            }
            res.params
                .insert("with".to_string(), Value::String(p.id.clone()));
            break;
        }
        if contains_any_token(&tokens, &["its", "it"]) || format!(" {low} ").contains(" its ") {
            res.params
                .insert("source".to_string(), Value::String("previous".to_string()));
        }
        if !res.params.contains_key("fraction") {
            let fraction = if low.contains("quarter") {
                0.25
            } else if low.contains("third") {
                0.333
            } else if low.contains("half") {
                0.5
            } else {
                // "cover the calculator": most of it, or half if a side is named
                0.5
            };
            res.params
                .insert("fraction".to_string(), Value::from(fraction));
        }
        for side in ["left", "right", "top", "bottom"] {
            if token_index(&tokens, side) >= 0 {
                res.params
                    .insert("side".to_string(), Value::String(side.to_string()));
                break;
            }
        }
        if let Some(a) = g.get("act.cover") {
            res.action_id = a.id.clone();
            res.action_name = a.name.clone();
            res.confidence = res.confidence.max(0.85);
            res.reason += "; one window is put over another and covers half of it";
            return true;
        }
    }

    // ---- One window taking half of the screen -----------------------------
    // "make so the window takes exactly half of the screen", "the terminal
    // fills half the screen": the window fills the half of the screen it is
    // mostly on (left when it sits on the left, right when it sits on the
    // right) — the side is chosen from where the window is, never guessed
    // from the screen's background or snapping settings (no side word names
    // the destination: "half of the screen" is not a wallpaper setting).
    let half_screen = RE_HALF_SCREEN.is_match(&low);
    if half_screen {
        // A program named here is a desktop program, not a common English
        // word that happens to be an alias ("so" is code.library's shared
        // object).
        progs.retain(|p| !not_a_program_word(&tokens, p));
    }
    if half_screen && (mentions_window || !progs.is_empty()) && !RE_TILE_VERB.is_match(&low) {
        let side = if low.contains("left half")
            || contains_any_token(&tokens, &["left", "leftmost"])
        {
            "left"
        } else if low.contains("right half") || contains_any_token(&tokens, &["right", "rightmost"])
        {
            "right"
        } else if contains_any_token(&tokens, &["top"]) {
            "top"
        } else if contains_any_token(&tokens, &["bottom"]) {
            "bottom"
        } else {
            "auto"
        };
        res.params
            .insert("side".to_string(), Value::String(side.to_string()));
        if progs.len() == 1 {
            if let Some(c) = g.get(&progs[0].id) {
                res.concept_id = c.id.clone();
                res.concept_name = c.name.clone();
            }
            res.act_on = progs[0].id.clone();
        } else if let Some(c) = g.get(C_WINDOW) {
            res.concept_id = c.id.clone();
            res.concept_name = c.name.clone();
            res.act_on = c.id.clone();
        }
        res.action_id = "act.tile".to_string();
        res.action_name = "tile".to_string();
        res.confidence = res.confidence.max(0.85);
        res.reason = if side == "auto" {
            "the window takes half of the screen, on the side it is mostly on".to_string()
        } else {
            format!("the window takes the {side} half of the screen")
        };
        return true;
    }

    // ---- Tiling windows side by side ---------------------------------------
    // "tile windows side by side", "place the two windows side by side",
    // "move terminal to the left half and calculator to the right half",
    // "put the calculator next to the terminal".
    let left_half = low.contains("left half");
    let right_half = low.contains("right half");
    // "snap it to the left": "it" is the window in front (the window manager
    // knows it), so a placement verb with "it" is a window placement too.
    // "it"/"its" are dropped as stop words from the tokens: the request's
    // own words are what says the window is the one in front.
    let words = format!(" {} ", low.split_whitespace().collect::<Vec<_>>().join(" "));
    let mentions_it = words.contains(" it ") || words.contains(" its ");
    let side_by_side = (RE_TILE_VERB.is_match(&low)
        && (mentions_window
            || !progs.is_empty()
            || mentions_it
            || contains_any_token(&tokens, &["side", "split", "screen", "tile", "tiling"])))
        || (RE_NEXT_TO.is_match(&low) && (!progs.is_empty() || mentions_window))
        || ((left_half || right_half) && (!progs.is_empty() || mentions_window || mentions_it));
    if side_by_side {
        for k in [
            "corner",
            "toX",
            "toY",
            "dx",
            "dy",
            "fx",
            "fy",
            "toFx",
            "toFy",
            "width",
            "height",
            "direction",
            "part",
        ] {
            res.params.remove(k);
        }
        // Two named programs: one takes the left half, the other the right.
        if progs.len() >= 2 {
            let (mut left_id, mut right_id) = (progs[0].id.clone(), progs[1].id.clone());
            let (mut left_at, mut right_at): (isize, isize) = (-1, -1);
            for (i, t) in tokens.iter().enumerate() {
                if matches!(t.as_str(), "left" | "leftmost") && left_at < 0 {
                    left_at = i as isize;
                }
                if matches!(t.as_str(), "right" | "rightmost") && right_at < 0 {
                    right_at = i as isize;
                }
            }
            if left_at >= 0 && right_at >= 0 {
                // The program nearest the side word takes that side.
                let (a, b) = (&progs[0], &progs[1]);
                let da = abs64(a.at as i32 - left_at as i32) as usize
                    + abs64(a.end as i32 - left_at as i32) as usize;
                let db = abs64(b.at as i32 - left_at as i32) as usize
                    + abs64(b.end as i32 - left_at as i32) as usize;
                if db < da {
                    left_id = b.id.clone();
                    right_id = a.id.clone();
                }
            } else if RE_NEXT_TO.is_match(&low) {
                // "put the calculator next to the terminal": the first-named
                // window is put beside the second (the anchor stays on the left).
                res.params
                    .insert("next-to".to_string(), Value::String(progs[1].id.clone()));
                if let Some(c) = g.get(&progs[0].id) {
                    res.concept_id = c.id.clone();
                    res.concept_name = c.name.clone();
                }
                res.act_on = progs[0].id.clone();
                res.action_id = "act.tile".to_string();
                res.action_name = "tile".to_string();
                res.confidence = res.confidence.max(0.85);
                res.reason +=
                    "; the window is placed beside the other, each taking half the screen";
                return true;
            }
            res.params
                .insert("left".to_string(), Value::String(left_id));
            res.params
                .insert("right".to_string(), Value::String(right_id));
            if let Some(c) = g.get(C_WINDOW) {
                res.concept_id = c.id.clone();
                res.concept_name = c.name.clone();
                res.act_on = c.id.clone();
            }
            res.action_id = "act.tile".to_string();
            res.action_name = "tile".to_string();
            res.confidence = res.confidence.max(0.85);
            res.reason += "; the two windows take the left and right halves of the screen";
            return true;
        }
        // One named program: it takes the half named (left by default). With
        // no program named but a side named ("snap it to the left", "snap
        // the window to the right half"), the window in front takes that
        // half; with no side named either, the windows on screen are tiled
        // side by side.
        let side = if token_index(&tokens, "right") >= 0
            || token_index(&tokens, "rightmost") >= 0
            || (right_half && !left_half)
        {
            "right"
        } else if token_index(&tokens, "top") >= 0 {
            "top"
        } else if token_index(&tokens, "bottom") >= 0 {
            "bottom"
        } else if left_half
            || token_index(&tokens, "left") >= 0
            || token_index(&tokens, "leftmost") >= 0
        {
            "left"
        } else {
            ""
        };
        if progs.len() == 1 {
            let side = if side.is_empty() { "left" } else { side };
            res.params
                .insert("side".to_string(), Value::String(side.to_string()));
            if let Some(c) = g.get(&progs[0].id) {
                res.concept_id = c.id.clone();
                res.concept_name = c.name.clone();
            }
            res.act_on = progs[0].id.clone();
        } else if let Some(c) = g.get(C_WINDOW) {
            res.concept_id = c.id.clone();
            res.concept_name = c.name.clone();
            res.act_on = c.id.clone();
            if !side.is_empty() {
                res.params
                    .insert("side".to_string(), Value::String(side.to_string()));
                res.params
                    .insert("window".to_string(), Value::String("active".to_string()));
            } else {
                res.params.remove("side");
            }
        }
        res.action_id = "act.tile".to_string();
        res.action_name = "tile".to_string();
        res.confidence = res.confidence.max(0.85);
        res.reason += "; windows are placed side by side, each taking half the screen";
        return true;
    }
    false
}

/// activeWindowAction routes "maximize the active window", "close the current
/// window", "minimize the focused window" to the window on screen
/// (desktop.window): the qualifier names the window in use, which the window
/// manager knows — not the input-focus state (ui.focus, whose alias is also
/// "active window") and not the desktop's background settings, which share the
/// word "background" with "in the background". It rewrites `res` in place and
/// reports whether it did.
pub fn active_window_action(g: &Graph, res: &mut Resolution, text: &str) -> bool {
    if res.question.is_some() || res.action_id.is_empty() {
        return false;
    }
    let low = format!(
        " {} ",
        text.to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    );
    let qualified = [
        "active window",
        "current window",
        "focused window",
        "foreground window",
        "front window",
        "window in focus",
        "window in use",
        "the window in front",
    ]
    .iter()
    .any(|p| low.contains(p));
    if !qualified {
        return false;
    }
    if !matches!(
        res.action_id.as_str(),
        "act.maximize"
            | "act.restore"
            | "act.minimize"
            | "act.close"
            | "act.move"
            | "act.resize"
            | "act.tile"
            | "act.cover"
            | "act.drag"
            | "act.shade"
            | "act.switch-window"
            | "act.focus"
    ) {
        return false;
    }
    let Some(w) = g.get(C_WINDOW) else {
        return false;
    };
    res.concept_id = w.id.clone();
    res.concept_name = w.name.clone();
    res.act_on = C_WINDOW.to_string();
    res.params
        .insert("window".to_string(), Value::String("active".to_string()));
    res.reason = format!(
        "the window on screen (active window) is what the {} acts on",
        res.action_name
    );
    true
}

// ---- Fuzzy concept words -----------------------------------------------------

static FUZZY_WORD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("[A-Za-z]{4,}").expect("static regex"));

/// fuzzyStopWords are common English words that are never corrected to a
/// concept ("with" is not "width", "that" is not "chat").
pub fn is_fuzzy_stop_word(w: &str) -> bool {
    matches!(
        w,
        "please" | "could" | "would" | "should" | "about" | "there" | "where" | "which" | "what" | "when" | "with" | "into" | "onto" | "over" | "under" | "inside"
            | "within" | "after" | "before" | "again" | "still" | "using" | "named" | "called" | "have" | "does" | "then" | "just" | "only" | "some" | "more"
            | "most" | "very" | "this" | "that" | "these" | "those" | "from" | "your" | "mine" | "want" | "need" | "like" | "here" | "everything"
            | "something" | "anything" | "nothing" | "everyone" | "somewhere" | "anywhere"
            // Prepositions, conjunctions and quantifiers: never fuzzy-expanded to a
            // concept alias ("except" must not become "exception" — "close all tabs
            // except the active one" — and "between" must not become "betweenness").
            | "except" | "excepting" | "excluding" | "including" | "besides" | "instead" | "apart" | "between" | "against" | "across" | "along" | "around"
            | "behind" | "below" | "beneath" | "beside" | "beyond" | "toward" | "towards" | "during" | "until" | "unless" | "while" | "whether" | "though" | "although"
            | "because" | "since" | "through" | "among" | "despite" | "every" | "each" | "other" | "another" | "either" | "neither" | "both" | "same" | "such" | "also"
            | "already" | "even" | "too" | "enough" | "almost" | "nearly" | "once" | "twice" | "never" | "always" | "often" | "sometimes" | "usually" | "really"
            | "quite"
            // Pronouns: never fuzzy-expanded ("them" must not become "theme").
            | "them" | "they" | "their" | "theirs" | "itself" | "him" | "her" | "his" | "hers" | "its" | "us" | "we" | "you" | "me" | "my" | "our" | "ours" | "yours"
            | "myself" | "yourself" | "themselves" | "ourselves" | "himself" | "herself"
    )
}

/// wordEditDistance is the Levenshtein distance between two short words.
pub fn word_edit_distance(a: &str, b: &str) -> usize {
    let (la, lb) = (a.len(), b.len());
    if la == 0 {
        return lb;
    }
    if lb == 0 {
        return la;
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut prev = vec![0usize; lb + 1];
    let mut cur = vec![0usize; lb + 1];
    for (j, p) in prev.iter_mut().enumerate() {
        *p = j;
    }
    for i in 1..=la {
        cur[0] = i;
        for j in 1..=lb {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            let mut m = prev[j] + 1;
            m = m.min(cur[j - 1] + 1);
            m = m.min(prev[j - 1] + cost);
            cur[j] = m;
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[lb]
}

/// fuzzyWordScore grades how close a word is to a known concept word: a prefix
/// of it ("worksp" → workspace, "term" → terminal) or a small edit distance
/// ("backgrnd" → background). 0 when it is not close enough.
pub fn fuzzy_word_score(t: &str, a: &str) -> f64 {
    if t == a {
        return 1.0;
    }
    if t.len() >= 4 && a.len() > t.len() && a.starts_with(t) && a.len() - t.len() <= 4 {
        return 0.85 + 0.14 * t.len() as f64 / a.len() as f64;
    }
    if a.len() >= 4 && t.len() > a.len() && t.starts_with(a) && t.len() - a.len() <= 2 {
        return 0.70 + 0.20 * a.len() as f64 / t.len() as f64;
    }
    let maxl = t.len().max(a.len());
    // Two edits on a long word ("backgrnd" → background): a single edit is
    // too often a different word of its own ("finals" is not "final").
    let d = word_edit_distance(t, a);
    if maxl >= 8 && d == 2 {
        let s = 1.0 - d as f64 / maxl as f64;
        if s >= 0.72 {
            return s;
        }
    }
    0.0
}

/// fuzzyExpandRequest replaces a word that names no concept of the space by
/// the concept word it is a near miss of: prefix or small edit distance,
/// unique enough that the reading is not a guess between two concepts.
/// Paths, file names, numbers and words that are already known are untouched.
pub fn fuzzy_expand_request(g: &Graph, text: &str) -> String {
    if text.is_empty() {
        return text.to_string();
    }
    // What counts as a known word: the single-word aliases and names of the
    // concepts (a word that is only part of a longer phrase — "term" in
    // "search term" — does not make "term" untouchable: it is abbreviated
    // "terminal").
    let table = alias_table(g);
    let mut extra: HashSet<String> = HashSet::new();
    for m in RE_NAMED_PHRASE.find_iter(text) {
        for w in tokenize(&text[m.start()..m.end()]) {
            extra.insert(w);
        }
    }
    for p in paths_in(text) {
        for w in tokenize(&p) {
            extra.insert(w);
        }
    }
    let known = &table.fuzzy_known;
    let alias_words = &table.fuzzy_words;
    let mut changed = false;
    let out = FUZZY_WORD_RE
        .replace_all(text, |caps: &regex::Captures| {
            let word = caps.get(0).map_or("", |g| g.as_str());
            let low = word.to_lowercase();
            if known.contains(&low)
                || extra.contains(&low)
                || is_fuzzy_stop_word(&low)
                || is_shell_verb_program(&low)
                || is_clause_filler(&low)
            {
                return word.to_string();
            }
            // "term" means the terminal when it is the thing opened ("open term").
            if low == "term" && RE_OPEN_TERM.is_match(text) {
                changed = true;
                if word.as_bytes()[0].is_ascii_uppercase() {
                    return "Terminal".to_string();
                }
                return "terminal".to_string();
            }
            let (mut best, mut best_score, mut second) = (String::new(), 0.0f64, 0.0f64);
            for a in alias_words {
                let sc = fuzzy_word_score(&low, a);
                if sc == 0.0 {
                    continue;
                }
                if !best.is_empty() && same_fuzzy_family(&low, &best, a) {
                    if sc > best_score {
                        best = a.clone();
                        best_score = sc;
                    }
                    continue;
                }
                if sc > best_score {
                    second = best_score;
                    best = a.clone();
                    best_score = sc;
                } else if sc > second {
                    second = sc;
                }
            }
            if best.is_empty() || best_score < 0.72 || second >= best_score - 0.04 {
                return word.to_string();
            }
            changed = true;
            if word.as_bytes()[0].is_ascii_uppercase() {
                return format!("{}{}", best[..1].to_uppercase(), &best[1..]);
            }
            best.clone()
        })
        .into_owned();
    if !changed {
        return text.to_string();
    }
    out
}

/// reOpenTerm matches a request that opens/acts on a program called "term"
/// (the abbreviation of terminal).
static RE_OPEN_TERM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:please\s+)?(?:open|launch|start|close|minimize|restore|focus|maximize|switch\s+to)\s+(?:the\s+)?term\b").expect("static regex")
});

/// sameFuzzyFamily reports whether two alias words are the same word family
/// for a token ("workspace" and "workspaces" for "worksp"): only the closest
/// of them competes.
pub fn same_fuzzy_family(tok: &str, a: &str, b: &str) -> bool {
    (a.starts_with(tok) && b.starts_with(tok)) || (tok.starts_with(a) && tok.starts_with(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn p_str(res: &Resolution, key: &str) -> String {
        str_param(&res.params, key)
    }

    // A way written with no modifiers may spell its key "+delete" (older data):
    // the key is still delete, a key the host knows.
    #[test]
    fn normalize_key_bare_leading_plus() {
        for input in ["+delete", "delete", " delete"] {
            let (k, mods) = normalize_key(input).expect("a key");
            assert!(
                k == "delete" && mods.is_empty(),
                "normalizeKey({input:?}) = {k:?}, {mods:?}; want delete, []"
            );
        }
        let (k, mods) = normalize_key("ctrl+shift+n").expect("a key");
        assert!(
            k == "n" && mods.join("+") == "ctrl+shift",
            "normalizeKey(ctrl+shift+n) = {k:?}, {mods:?}"
        );
    }

    #[test]
    fn tokenize_and_measures() {
        assert_eq!(
            tokenize("Open the Applications Menu, please"),
            ["open", "applications", "menu"]
        );
        assert_eq!(tokenize("press ctrl+c"), ["press", "ctrl+c"]);
        assert_eq!(tokenize("page up"), ["pageup"]);
        // "up" alone is kept (it is not a stop word), "out" is dropped.
        assert_eq!(tokenize("move up and out"), ["move", "up"]);
        // Measures fold into fraction words; a hyphenated corner folds to two words.
        assert_eq!(
            tokenize("move it to the top-left by 1/3 of the screen"),
            ["move", "top", "left", "f333", "screen"]
        );
        assert_eq!(
            tokenize("make it 20 percent wider"),
            ["make", "f200", "wider"]
        );
        assert_eq!(
            tokenize("a half and two thirds and -80%"),
            ["f500", "f667", "neg", "f800"]
        );
        assert_eq!(tokenize("300px to the right"), ["300", "right"]);
        assert_eq!(frac_token(1.0 / 3.0), " f333 ");
        assert_eq!(frac_token_value("f500"), Some(0.5));
        assert_eq!(frac_token_value("f000"), None);
        assert_eq!(frac_token_value("f100"), Some(0.1));
        assert_eq!(quoted_text("type 'hello world' in the box"), "hello world");
        assert_eq!(quoted_text(r#"type "buy milk""#), "buy milk");
        assert_eq!(quoted_text("nothing quoted"), "");
    }

    #[test]
    fn lemmatize_guided_by_vocabulary() {
        let g = seed_graph();
        let vocab = vocabulary(&g);
        assert_eq!(lemmatize("files", &vocab), "file");
        assert_eq!(lemmatize("opening", &vocab), "open");
        assert_eq!(lemmatize("clicked", &vocab), "click");
        assert_eq!(lemmatize("typing", &vocab), "type");
        // "directories" is a seed alias word (seed_terminal_fs: aliases
        // ["directories", "folders", "dirs"]), so it is in the vocabulary and
        // Go's lemmatize keeps a vocabulary word as it is (only a plural -s or
        // an -ing verb is folded in that branch).
        assert!(vocab.contains("directories"));
        assert_eq!(lemmatize("directories", &vocab), "directories");
        // Unknown words are never mangled into known ones.
        assert_eq!(lemmatize("blahs", &vocab), "blahs");
        assert_eq!(lemmatize("xyzzy", &vocab), "xyzzy");
    }

    #[test]
    fn clauses_split_into_tasks() {
        let cases = [
            (
                "open the applications menu and close it",
                vec!["open the applications menu", "close it"],
            ),
            (
                "open a terminal, type ls then press enter",
                vec!["open a terminal", "type ls", "press enter"],
            ),
            ("drag and drop the file", vec!["drag and drop the file"]),
            (
                "open terminal and firefox",
                vec!["open terminal", "open firefox"],
            ),
            (
                "open a terminal and a text editor",
                vec!["open a terminal", "open a text editor"],
            ),
            (
                "close the terminal and the file manager",
                vec!["close the terminal", "close the file manager"],
            ),
            (
                "maximize the window; move it to the top-left corner",
                vec!["maximize the window", "move it to the top-left corner"],
            ),
        ];
        for (text, want) in cases {
            assert_eq!(clauses(text), want, "{text:?}");
        }
        // Two windows placed together are one task.
        assert_eq!(
            clauses("tile the terminal and the file manager side by side").len(),
            1,
            "one tiling of two windows"
        );
        assert_eq!(
            clauses("put the calculator and the terminal side by side").len(),
            1
        );
        assert_eq!(
            clauses("open a terminal and create a folder called work").len(),
            2
        );
        assert_eq!(
            clauses("close the terminal and move the file manager to the left half").len(),
            2
        );
        // A save/discard joined to a close is one close.
        for req in [
            "discard the changes and close the editor",
            "save and close the editor",
            "save the file then quit",
            "close the editor without saving",
        ] {
            assert_eq!(
                clauses(req).len(),
                1,
                "Clauses({req:?}) = {:?}, want one step",
                clauses(req)
            );
        }
        assert_eq!(clauses("open the editor and close the terminal").len(), 2);
        // Clauses preserve case for filenames.
        assert_eq!(
            clauses("open file manager and create dir MyFolder_2"),
            ["open file manager", "create dir MyFolder_2"]
        );
        // A key sequence is one step per key.
        assert_eq!(clauses("press 4 + 4"), ["press 4", "press plus", "press 4"]);
        // The first joiner becomes "+"; the resolver reads the rest as a spoken combination.
        assert_eq!(
            protect_key_joins("press ctrl and shift and n"),
            "press ctrl+shift and n"
        );
        assert_eq!(protect_key_joins("press control plus c"), "press control+c");
    }

    #[test]
    fn extract_search_query_pattern() {
        let cases = [
            ("find all .txt files in /root/docs", "*.txt"),
            ("find .txt files in /root/docs", "*.txt"),
            ("find text files in /root/docs", "*.txt"),
            ("find *.txt in /root/docs", "*.txt"),
            ("find notes.txt in /root/docs", "notes.txt"),
            ("search for config.json in /etc", "config.json"),
            ("search for notes.txt in Documents", "notes.txt"),
        ];
        for (text, want) in cases {
            assert_eq!(
                extract_search_query(text),
                want,
                "extractSearchQuery({text:?})"
            );
        }
        assert_eq!(
            extract_path("find all .txt files in /root/docs"),
            "/root/docs"
        );
        assert_eq!(
            extract_path("search for notes.txt in Documents"),
            "~/Documents"
        );
        assert_eq!(extract_path("in file system"), "/");
        assert_eq!(extract_path("on the Desktop"), "~/Desktop");
        assert_eq!(extract_path("in my home folder"), "~");
    }

    #[test]
    fn destinations_and_counts() {
        let dst = |t: &str| destination(&tokenize(t));
        assert_eq!(
            dst("to the top left")
                .get("corner")
                .and_then(|v| v.as_str()),
            Some("top-left")
        );
        assert_eq!(
            dst("to the bottom-right")
                .get("corner")
                .and_then(|v| v.as_str()),
            Some("bottom-right")
        );
        // A bare "to the right" tokenizes to "right" alone: a shift of the default
        // 150 px (the resolver turns it into the side's middle from the raw text).
        assert_eq!(
            dst("to the right").get("dx").and_then(|v| v.as_i64()),
            Some(150)
        );
        assert_eq!(
            dst("to the right side")
                .get("corner")
                .and_then(|v| v.as_str()),
            Some("right-center")
        );
        assert_eq!(
            dst("to the center").get("corner").and_then(|v| v.as_str()),
            Some("center")
        );
        let point = dst("to 500 300");
        assert_eq!(
            (
                point.get("toX").and_then(|v| v.as_i64()),
                point.get("toY").and_then(|v| v.as_i64())
            ),
            (Some(500), Some(300))
        );
        let shift = dst("right by 200");
        assert_eq!(shift.get("dx").and_then(|v| v.as_i64()), Some(200));
        assert_eq!(dst("up").get("dy").and_then(|v| v.as_i64()), Some(-150));
        // "by" is a stop word: the fraction places the window ("to the left third").
        assert_eq!(
            dst("by a third to the left")
                .get("toFx")
                .and_then(|v| v.as_f64()),
            Some(-0.333)
        );
        assert_eq!(
            towards_side("move it to the left"),
            Some("left".to_string())
        );
        assert_eq!(towards_side("move it to the left by 200"), None);
        assert_eq!(location_of(&tokenize("the menu on the left")), "left");
        assert_eq!(location_of(&tokenize("move to the left")), "");
        assert_eq!(
            qualifier_side(&tokenize(
                "move the left calculator window to the right side"
            )),
            "left"
        );
        assert_eq!(
            qualifier_side(&tokenize("move the calculator to the right side")),
            ""
        );
        assert_eq!(extract_count(&tokenize("close 3 windows")), 3);
        assert_eq!(extract_count(&tokenize("close two windows")), 2);
        assert_eq!(extract_count(&tokenize("move to 500 300")), 0);
        assert_eq!(
            wait_duration_ms(&tokenize("wait for 5 minutes")),
            Some(5 * 60 * 1000)
        );
        assert_eq!(
            wait_duration_ms(&tokenize("wait a minute")),
            Some(60 * 1000)
        );
        assert_eq!(
            wait_duration_ms(&tokenize("wait 30 seconds")),
            Some(30 * 1000)
        );
        assert_eq!(wait_duration_ms(&tokenize("open the terminal")), None);
    }

    #[test]
    fn sites_and_names() {
        let cases = [
            (
                "go to kernel.org",
                Some(("kernel.org".to_string(), "kernel.org".to_string())),
            ),
            (
                "open https://kernel.org/releases",
                Some((
                    "kernel.org".to_string(),
                    "https://kernel.org/releases".to_string(),
                )),
            ),
            (
                "check www.example.com/path now",
                Some((
                    "www.example.com".to_string(),
                    "www.example.com/path".to_string(),
                )),
            ),
            (
                "look at the sub.domain.co.uk site",
                Some((
                    "sub.domain.co.uk".to_string(),
                    "sub.domain.co.uk".to_string(),
                )),
            ),
            ("save notes.md", None),
            ("open config.json", None),
            ("download image.png from the folder", None),
            ("version 1.2", None),
            ("e.g. something", None),
        ];
        for (text, want) in cases {
            assert_eq!(site_domain_in(text), want, "siteDomainIn({text:?})");
        }
        assert_eq!(
            site_address_host("https://Example.COM/x?y#z"),
            "example.com"
        );
        assert!(
            is_ipv4_host("192.168.1.10") && !is_ipv4_host("1.2.3.4.5") && !is_ipv4_host("a.b.c.d")
        );
        assert_eq!(
            site_domain_in("open http://127.0.0.1:8001/").map(|(d, _)| d),
            Some("127.0.0.1:8001".to_string())
        );
        assert_eq!(
            site_domain_in("go to localhost:8000").map(|(d, _)| d),
            Some("localhost:8000".to_string())
        );
        assert_eq!(file_name_in("delete the file junk.txt"), "junk.txt");
        assert_eq!(file_name_in("open example.com"), "");
        assert_eq!(path_looks_like_dir("/root/backup/"), true);
        assert_eq!(path_looks_like_dir("/root/a.txt"), false);
        assert_eq!(
            extract_unknown_program("launch nonexistentapp123", &tokenize("launch")),
            "nonexistentapp123"
        );
        assert_eq!(
            extract_create_name("create dir with name My_Project-1 in /tmp"),
            "My_Project-1"
        );
        assert_eq!(
            extract_create_name(r#"make a folder named "my photos""#),
            "my photos"
        );
        assert!(same_site_name("kemeI", "kernel") && !same_site_name("linux", "kernel"));
        assert_eq!(
            page_literal_words("download-me.txt"),
            ["download", "me", "txt"]
        );
    }

    #[test]
    fn typos_and_distances() {
        let g = seed_graph();
        let vocab = vocabulary(&g);
        assert_eq!(
            correct_typos(&tokenize("open the mneu"), &vocab),
            ["open", "menu"]
        );
        assert_eq!(
            correct_typos(&tokenize("open the chnage menu"), &vocab),
            ["open", "change", "menu"]
        );
        // Known words are untouched.
        assert_eq!(
            correct_typos(&tokenize("open the menu"), &vocab),
            ["open", "menu"]
        );
        assert_eq!(osa_distance("mneu", "menu"), 1);
        assert_eq!(osa_distance("abc", ""), 3);
        assert_eq!(word_edit_distance("kitten", "sitting"), 3);
        assert!(is_alpha_word("menu") && !is_alpha_word("ctrl+c") && !is_alpha_word("Menu"));
        assert!(fuzzy_word_score("worksp", "workspace") > 0.85);
        assert_eq!(fuzzy_word_score("with", "width"), 0.0);
        // Short words and file names are not touched.
        let got = fuzzy_expand_request(&g, "create dir foo on the desktop");
        assert!(
            !got.contains("foot") && got.contains("foo"),
            "fuzzyExpandRequest changed a short name: {got:?}"
        );
        assert_eq!(fuzzy_expand_request(&g, "open worksp"), "open workspace");
        assert_eq!(fuzzy_expand_request(&g, "open term"), "open terminal");
    }

    #[test]
    fn resolve_local_cases() {
        let g = seed_graph();
        let cases = [
            (
                "open applications menu",
                "desktop.applications-menu",
                "act.open",
            ),
            ("close app menu", "desktop.applications-menu", "act.close"),
            ("open settings", "desktop.settings", "act.open"),
            (
                "click the applications button",
                C_APPLICATIONS_BUTTON,
                C_ABSTRACT_ACT_CLICK,
            ),
            (
                "press the start menu please",
                C_APPLICATIONS_BUTTON,
                C_ABSTRACT_ACT_CLICK,
            ),
            ("Click on Linux", "linux", C_ABSTRACT_ACT_CLICK),
            ("close a menu", C_MENU, "act.close"),
            ("close the window", C_WINDOW, "act.close"),
            ("minimize the window", C_WINDOW, "act.minimize"),
            ("maximize the window", C_WINDOW, "act.maximize"),
            ("right click the icon", C_ICON, "act.right-click"),
            ("double click the home icon", C_ICON, "act.double-click"),
            ("show the file manager", "desktop.file-manager", "act.open"),
            ("launch the terminal", "desktop.terminal", "act.open"),
            ("type hello in the terminal", "desktop.terminal", "act.type"),
            (
                "type 'hello world' in the search box",
                "desktop.text-field",
                "act.type",
            ),
            ("press escape", "display", "act.key"),
            ("press ctrl+c", "display", "act.key"),
            ("hit alt+f4", "display", "act.key"),
            ("press enter", "display", "act.key"),
            ("scroll down", "display", "act.scroll"),
            ("move the mouse to the menu", C_MENU, "act.move"),
            (
                "dismiss the context menu",
                "desktop.context-menu",
                "act.close",
            ),
        ];
        let (want_key, want_text) = [
            ("", ""),
            ("", ""),
            ("", ""),
            ("", ""),
            ("", ""),
            ("", ""),
            ("", ""),
            ("", ""),
            ("", ""),
            ("", ""),
            ("", ""),
            ("", ""),
            ("", ""),
            ("", ""),
            ("", "hello"),
            ("", "hello world"),
            ("esc", ""),
            ("c", ""),
            ("f4", ""),
            ("enter", ""),
            ("", ""),
            ("", ""),
            ("", ""),
        ]
        .into_iter()
        .unzip::<&str, &str, Vec<&str>, Vec<&str>>();
        for (i, (text, concept, action)) in cases.iter().enumerate() {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("{text:?} → nil"));
            assert!(
                (res.concept_id.as_str(), res.action_id.as_str()) == (*concept, *action),
                "{text:?} → {res:?}, want {concept}/{action}"
            );
            assert_eq!(p_str(&res, "key"), want_key[i], "{text:?} key");
            assert_eq!(p_str(&res, "text"), want_text[i], "{text:?} text");
        }
        let res = resolve_local(&g, "press ctrl+c").expect("resolves");
        let mods = res
            .params
            .get("mods")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>())
            .unwrap_or_default();
        assert_eq!(mods, ["ctrl"], "mods");
        assert!(
            resolve_local(&g, "write a poem about the sea").is_none(),
            "unrelated request resolved"
        );
        // Typing into nothing in particular is only accepted with a quoted text.
        assert!(
            resolve_local(&g, "type hello").is_none(),
            "unfocused typing without quotes resolved"
        );
        let res = resolve_local(&g, r#"type "hello""#).expect("quoted typing must resolve");
        assert!(
            res.action_id == "act.type" && p_str(&res, "text") == "hello",
            "{res:?}"
        );
        assert!(resolve_local(&g, "").is_none(), "empty request resolved");
    }

    #[test]
    fn resolve_local_lemmatized_and_associated() {
        let g = seed_graph();
        let cases = [
            ("open the files", "desktop.file-manager", "act.open"),
            ("open my home folder", "desktop.file-manager", "act.open"),
            (
                "opening the file manager",
                "desktop.file-manager",
                "act.open",
            ),
            ("show me a website", "desktop.web-browser", "act.open"),
            ("minimizing the windows", C_WINDOW, "act.minimize"),
            ("close all the menus", C_MENU, "act.close"),
            (
                "double-clicking the directory",
                "desktop.file-manager",
                "act.double-click",
            ),
            ("scrolling", "display", "act.scroll"),
        ];
        for (text, concept, action) in cases {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("{text:?} → nil"));
            assert!(
                (res.concept_id.as_str(), res.action_id.as_str()) == (concept, action),
                "{text:?} → {res:?}"
            );
        }
        // Unknown words are never mangled into known ones.
        let res = resolve_local(&g, "open the blah").expect("resolves");
        assert!(
            res.action_id == "act.open" && res.concept_id == "display",
            "unknown object: {res:?}"
        );
    }

    #[test]
    fn resolve_local_inversion_properties_and_sites() {
        let g = seed_graph();
        let res = resolve_local(&g, "right click context menu").expect("resolves");
        assert!(
            res.concept_id == "desktop.context-menu" && res.action_id == "act.right-click",
            "resolution = {res:?}"
        );
        assert_eq!(
            res.act_on, "desktop",
            "the context menu is what a right click on the desktop produces ({})",
            res.reason
        );
        // When the object is named too, that object is acted on.
        let res = resolve_local(&g, "right click the icon for a context menu").expect("resolves");
        assert_eq!(res.act_on, C_ICON, "named object must be acted on: {res:?}");

        let props = [
            (
                "change background to orange",
                "background",
                "act.set",
                "color",
                "color.orange",
            ),
            (
                "set the wallpaper to blue",
                "desktop.wallpaper",
                "act.set",
                "color",
                "color.blue",
            ),
            (
                "make the background black",
                "background",
                "act.set",
                "color",
                "color.black",
            ),
            (
                "change the desktop background to red",
                "desktop.wallpaper",
                "act.set",
                "color",
                "color.red",
            ),
        ];
        for (text, concept, action, property, value) in props {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("{text:?} → nil"));
            assert!(
                (res.concept_id.as_str(), res.action_id.as_str()) == (concept, action),
                "{text:?} → {res:?}"
            );
            assert!(
                (
                    p_str(&res, "property").as_str(),
                    p_str(&res, "value").as_str()
                ) == (property, value),
                "{text:?} → {res:?}"
            );
        }

        let res = resolve_local(&g, "go to kernel.org").expect("resolves");
        assert!(
            res.concept_id == "web.site" && res.action_id == "act.open" && res.act_on == "web.site",
            r#""go to kernel.org" -> {res:?}"#
        );
        assert!(
            (p_str(&res, "domain").as_str(), p_str(&res, "url").as_str())
                == ("kernel.org", "kernel.org"),
            "params = {:?}",
            res.params
        );
        let res =
            resolve_local(&g, "go to kernel.org and download latest LTS kernel").expect("resolves");
        assert!(
            res.action_id == "act.open" && res.concept_id == "web.site",
            "the whole request should open the site first: {res:?}"
        );
        let res = resolve_local(&g, "download from kernel.org").expect("resolves");
        assert!(
            res.action_id == "act.download"
                && res.concept_id == "web.site"
                && p_str(&res, "domain") == "kernel.org",
            "{res:?}"
        );
        let res = resolve_local(&g, "go to kernel.org").expect("resolves");
        assert!(
            !matches!(
                res.concept_id.as_str(),
                "os.kernel" | "linux" | "term.kernel"
            ),
            "the domain was read as the Linux kernel: {res:?}"
        );

        // A described look carries the visual hints into the semantics.
        let res = resolve_local(&g, "select worksp 1").expect("resolves");
        assert_eq!(
            res.action_id, "act.switch-workspace",
            "select worksp 1 → {res:?}"
        );
        let res = resolve_local(&g, "open term").expect("resolves");
        assert!(
            res.concept_id == "desktop.terminal" && res.action_id == "act.open",
            "open term → {res:?}"
        );
        let res = resolve_local(&g, "change backgrnd to blue").expect("resolves");
        assert!(
            p_str(&res, "value") == "color.blue" && res.action_id == "act.set",
            "change backgrnd to blue → {res:?}"
        );
    }

    #[test]
    fn resolve_local_files_and_counts() {
        let g = seed_graph();
        let files = [
            (
                "delete the file junk.txt",
                "file",
                "act.delete",
                "",
                "junk.txt",
                "",
            ),
            (
                "delete the file /root/junk.txt",
                "file",
                "act.delete",
                "/root/junk.txt",
                "",
                "",
            ),
            (
                "rename the file /root/oldname.txt to /root/newname.txt",
                "file",
                "act.rename",
                "/root/oldname.txt",
                "",
                "/root/newname.txt",
            ),
            (
                "copy /root/keep.txt to /root/backup/",
                "file",
                "act.copy",
                "/root/keep.txt",
                "",
                "/root/backup/",
            ),
        ];
        for (text, concept, action, path, name, to) in files {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("{text:?} → nil"));
            assert!(
                (res.concept_id.as_str(), res.action_id.as_str()) == (concept, action),
                "{text:?} → {res:?}"
            );
            assert_eq!(p_str(&res, "path"), path, "{text:?} path");
            assert_eq!(p_str(&res, "name"), name, "{text:?} name");
            assert_eq!(p_str(&res, "to"), to, "{text:?} to");
        }
        let creates = [
            (
                "create a new folder called work in your home folder",
                "folder",
                "work",
                "~",
            ),
            (
                "create a folder called work in my home folder",
                "folder",
                "work",
                "~",
            ),
            (
                "create a new folder called reports",
                "folder",
                "reports",
                "",
            ),
            (
                "create a folder called photos on the Desktop",
                "folder",
                "photos",
                "~/Desktop",
            ),
            (
                "create a folder called data in Documents",
                "folder",
                "data",
                "~/Documents",
            ),
            ("create a new file called todo.txt", "file", "todo.txt", ""),
        ];
        for (text, concept, name, path) in creates {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("{text:?} → nil"));
            assert_eq!(
                res.action_id, "act.create",
                "{text:?} → action {}",
                res.action_id
            );
            assert_eq!(
                res.concept_id, concept,
                "{text:?} → concept {}",
                res.concept_id
            );
            assert_eq!(p_str(&res, "name"), name, "{text:?} name");
            assert_eq!(p_str(&res, "path"), path, "{text:?} path");
        }
        let res = resolve_local(&g, "create dir with name My_Project-1 in /tmp").expect("resolves");
        assert!(
            res.action_id == "act.create"
                && res.concept_id == "folder"
                && p_str(&res, "name") == "My_Project-1"
                && p_str(&res, "path") == "/tmp",
            "{res:?}"
        );
        let res = resolve_local(&g, "create dir foo_bar").expect("resolves");
        assert!(
            res.action_id == "act.create"
                && res.concept_id == "folder"
                && p_str(&res, "name") == "foo_bar",
            "{res:?}"
        );
        let res = resolve_local(&g, "close 3 windows").expect("resolves");
        assert!(
            res.action_id == "act.close"
                && res.concept_id == C_WINDOW
                && res.params.get("count").and_then(|v| v.as_i64()) == Some(3),
            "{res:?}"
        );
        let res = resolve_local(&g, "close two windows").expect("resolves");
        assert!(
            res.action_id == "act.close"
                && res.concept_id == C_WINDOW
                && res.params.get("count").and_then(|v| v.as_i64()) == Some(2),
            "{res:?}"
        );
        let res = resolve_local(&g, "close").expect("resolves");
        assert!(
            res.action_id == "act.close" && res.act_on == "display",
            "close → {res:?}"
        );
        for (text, path, query) in [
            ("find config.json in file system", "/", "config.json"),
            (
                "search for notes.txt in Documents",
                "~/Documents",
                "notes.txt",
            ),
        ] {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("{text:?} → nil"));
            assert!(
                matches!(res.action_id.as_str(), "act.find" | "act.search")
                    && p_str(&res, "query") == query
                    && p_str(&res, "path") == path,
                "{text:?} → {res:?}"
            );
        }
        let res = resolve_local(&g, "launch nonexistentapp123").expect("resolves");
        assert!(
            res.action_id == "act.open"
                && p_str(&res, "name") == "nonexistentapp123"
                && res.params.get("unknownProgram") == Some(&Value::Bool(true)),
            "{res:?}"
        );
        for text in [
            "switch to the terminal window",
            "switch to the file manager window",
            "focus the terminal window",
        ] {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("{text:?} → nil"));
            assert_eq!(
                res.action_id, "act.switch-window",
                "{text:?} → action {}, want act.switch-window (not act.enable)",
                res.action_id
            );
            assert!(
                g.is_a(&res.concept_id, "program") || res.concept_id == C_WINDOW,
                "{text:?} → concept {}, want the program whose window is switched to",
                res.concept_id
            );
        }
        let res = resolve_local(&g, "type: buy milk and eggs").expect("resolves");
        assert!(
            res.action_id == "act.type" && p_str(&res, "text") == "buy milk and eggs",
            "{res:?}"
        );
    }

    #[test]
    fn half_screen_resolves_to_auto_tile() {
        let g = seed_graph();
        for text in [
            "make so the window takes exactly half of the screen",
            "the window takes exactly half of the screen",
            "make the terminal take half of the screen",
            "make the window take half of the screen",
        ] {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("{text:?} did not resolve"));
            assert_eq!(
                res.action_id, "act.tile",
                "{text:?} resolved to {} ({}), want act.tile",
                res.action_id, res.concept_id
            );
            assert_eq!(
                p_str(&res, "side"),
                "auto",
                "{text:?} side, want auto (chosen from where the window is)"
            );
            assert!(
                res.concept_id == C_WINDOW || res.concept_id == "desktop.terminal",
                "{text:?} target = {}",
                res.concept_id
            );
        }
    }

    #[test]
    fn neovim_is_its_own_program() {
        let g = seed_graph();
        let res = resolve_local(&g, "open neovim").expect("resolves");
        assert_eq!(
            res.concept_id, "app.neovim",
            "open neovim resolved to {res:?}"
        );
        let res = resolve_local(&g, "open vim").expect("resolves");
        assert_eq!(res.concept_id, "app.vim", "open vim resolved to {res:?}");
    }

    #[test]
    fn window_sizing_and_placement_params() {
        let g = seed_graph();
        let res = resolve_local(&g, "move the window to the top-left corner").expect("resolves");
        assert!(
            res.action_id == "act.move" && p_str(&res, "corner") == "top-left",
            "{res:?}"
        );
        let res = resolve_local(&g, "move the window to 500 300").expect("resolves");
        assert!(
            res.params.get("toX").and_then(|v| v.as_i64()) == Some(500)
                && res.params.get("toY").and_then(|v| v.as_i64()) == Some(300),
            "{res:?}"
        );
        let res = resolve_local(&g, "resize the window to 717x407").expect("resolves");
        assert!(
            res.params.get("width").and_then(|v| v.as_i64()) == Some(717)
                && res.params.get("height").and_then(|v| v.as_i64()) == Some(407),
            "{res:?}"
        );
        let res = resolve_local(&g, "make the window wider").expect("resolves");
        assert!(
            res.action_id == "act.resize" && p_str(&res, "direction") == "larger",
            "{res:?}"
        );
        let res = resolve_local(&g, "maximize the window vertically").expect("resolves");
        assert!(
            res.action_id == "act.maximize"
                && p_str(&res, "axis") == "vertical"
                && res.concept_id == C_WINDOW,
            "{res:?}"
        );
        let res = resolve_local(&g, "maximize the active window").expect("resolves");
        assert!(
            res.concept_id == C_WINDOW && p_str(&res, "window") == "active",
            "{res:?}"
        );
        let res = resolve_local(&g, "move the file manager to workspace 2").expect("resolves");
        assert_eq!(res.action_id, "act.switch-workspace", "{res:?}");
        let res = resolve_local(&g, "switch to workspace 2").expect("resolves");
        assert_eq!(res.action_id, "act.switch-workspace", "{res:?}");
        let res = resolve_local(&g, "wait for 5 minutes").expect("resolves");
        assert!(
            res.action_id == "act.wait"
                && res.params.get("ms").and_then(|v| v.as_i64()) == Some(300_000),
            "{res:?}"
        );
    }

    /// Window-placement requests resolve to their action, target and params, and
    /// a way exists for each of them in the concept space.
    ///
    /// Go: `TestResolveWindowPlacementRequests` (windowgeom_test.go).
    #[test]
    fn resolve_window_placement_requests() {
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        let g = s.graph();
        let cases: Vec<(&str, &str, &str, Vec<(&str, serde_json::Value)>, bool)> = vec![
            (
                "center window",
                "act.center",
                C_WINDOW,
                vec![("where", json!("center"))],
                true,
            ),
            (
                "move to the bottom left",
                "act.move",
                "display",
                vec![("corner", json!("bottom-left"))],
                false,
            ),
            (
                "tile windows side by side",
                "act.tile",
                C_WINDOW,
                vec![],
                true,
            ),
            (
                "place the two windows side by side",
                "act.tile",
                C_WINDOW,
                vec![],
                true,
            ),
            (
                "move terminal to the left half and calculator to the right half",
                "act.tile",
                C_WINDOW,
                vec![
                    ("left", json!("desktop.terminal")),
                    ("right", json!("app.calculator")),
                ],
                true,
            ),
            (
                "put the calculator next to the terminal",
                "act.tile",
                "app.calculator",
                vec![("next-to", json!("desktop.terminal"))],
                true,
            ),
            (
                "cover half of the calculator",
                "act.cover",
                "app.calculator",
                vec![("fraction", json!(0.5))],
                true,
            ),
            (
                "using its window cover half of the calculator",
                "act.cover",
                "app.calculator",
                vec![("fraction", json!(0.5))],
                true,
            ),
            (
                "put its window over the calculator",
                "act.cover",
                "app.calculator",
                vec![],
                true,
            ),
            (
                "put the terminal window over the calculator",
                "act.cover",
                "app.calculator",
                vec![("with", json!("desktop.terminal"))],
                true,
            ),
            (
                "resize window to 100 by 100 pixels",
                "act.resize",
                C_WINDOW,
                vec![("width", json!(100)), ("height", json!(100))],
                true,
            ),
            (
                "maximize terminal window vertically",
                "act.maximize",
                "desktop.terminal",
                vec![("axis", json!("vertical"))],
                true,
            ),
            (
                "maximize terminal window horizontally",
                "act.maximize",
                "desktop.terminal",
                vec![("axis", json!("horizontal"))],
                true,
            ),
            (
                "maximize horizontally",
                "act.maximize",
                C_WINDOW,
                vec![("axis", json!("horizontal"))],
                true,
            ),
        ];
        for (request, action, concept, params, check_plan) in &cases {
            let Some(res) = resolve_local(g, request) else {
                panic!("{request:?} -> nil");
            };
            assert_eq!(res.action_id, *action, "{request:?} action");
            if !concept.is_empty() {
                assert_eq!(res.concept_id, *concept, "{request:?} concept");
            }
            for (k, want) in params {
                let got = res
                    .params
                    .get(*k)
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                assert_eq!(got.to_string(), want.to_string(), "{request:?}: param {k}");
            }
            if *check_plan {
                assert!(
                    !s.plans(&res.action_id, &res.act_on).is_empty(),
                    "{request:?}: no way ({} on {}) in the concept space",
                    res.action_id,
                    res.act_on
                );
            }
        }
    }

    /// "using its window" in a second clause is the thing the first clause
    /// named, and the clause then resolves to covering the calculator with it.
    ///
    /// Go: `TestCompleteItsWindowClause` (windowgeom_test.go).
    #[test]
    fn complete_its_window_clause() {
        let got = replace_its_window("using its window cover half of the calculator", "terminal");
        assert_eq!(got, "using terminal window cover half of the calculator");
        let g = seed_graph();
        let res = resolve_local(&g, &got).expect("resolves");
        assert!(
            res.action_id == "act.cover" && res.concept_id == "app.calculator",
            "resolved {res:?}, want cover of the calculator"
        );
        assert_eq!(p_str(&res, "with"), "desktop.terminal", "cover source");
    }

    /// A count is not a key ("open two instances of calc" is two calculators,
    /// not the 2 button), and a key is opened by nothing: the key is the target
    /// only when it is named as a key ("the 4 button") and the request acts on
    /// it.
    ///
    /// Go: `TestCountWordsAreNotKeys` (r3ah_fixes_test.go).
    #[test]
    fn count_words_are_not_keys() {
        let g = seed_graph();
        for text in [
            "open two instances of calc",
            "open three calculators and tile them",
            "open two instances of the calculator and place them side by side",
            "close two calculator windows",
        ] {
            let Some(res) = resolve_local(&g, text) else {
                panic!("{text:?} did not resolve");
            };
            assert!(
                g.is_a(&res.concept_id, "program"),
                "{text:?} resolved to {} (actOn {}); want the calculator program",
                res.concept_id,
                res.act_on
            );
        }
        for (text, want) in [
            (
                "click the 4 button on the calculator",
                "desktop.button-digit-4",
            ),
            (
                "press the sqrt key on the calculator",
                "desktop.button-op-sqrt",
            ),
            (
                "click the AC button of the calculator",
                "desktop.button-op-",
            ),
            ("click the 4 button", "desktop.button-digit-4"),
            (
                "press the 7 button on the calculator",
                "desktop.button-digit-7",
            ),
            (
                "click the 4 key on the calculator",
                "desktop.button-digit-4",
            ),
        ] {
            let Some(res) = resolve_local(&g, text) else {
                panic!("{text:?} did not resolve");
            };
            let ok = res.act_on == want
                || res.concept_id == want
                || (want.ends_with('-') && res.act_on.starts_with(want));
            assert!(
                ok,
                "{text:?} resolved to {} (actOn {}); want the key {want}",
                res.concept_id, res.act_on
            );
        }
        let res = resolve_local(&g, "click the 4 button").expect("resolves");
        assert_eq!(res.act_on, "desktop.button-digit-4", "click the 4 button");
    }
}

/// The r4d / browserchrome / search_results fix tests of the resolver.
#[cfg(test)]
mod fix_tests {
    use super::*;

    fn on_screen_of(
        ids: &'static [&'static str],
    ) -> Option<Arc<dyn Fn(&str) -> bool + Send + Sync>> {
        Some(Arc::new(move |id: &str| ids.contains(&id)))
    }

    /// A browser showing a page on screen: the context of a request about the
    /// page's own content.
    ///
    /// Go: `browserPageCtx` (search_results_test.go).
    fn browser_page_ctx() -> ResolveContext {
        ResolveContext {
            site: "duckduckgo.com".into(),
            on_screen: on_screen_of(&[
                "desktop.web-browser",
                "browser.tab",
                "browser.tab-bar",
                "browser.chrome",
                "web.page",
                "web.site",
                "browser.viewport",
            ]),
            ..Default::default()
        }
    }

    /// "install docker" is the Docker program, not the container kind; "list
    /// docker containers" is still the container.
    ///
    /// Go: `TestR4dInstallDockerResolvesToProgram` (r4d_fixes_test.go).
    #[test]
    fn r4d_install_docker_resolves_to_program() {
        let g = seed_graph();
        let res = resolve_local(&g, "install docker").expect("install docker resolves");
        assert_eq!(res.action_id, "act.install");
        assert_eq!(
            res.act_on, "app.docker",
            "install docker -> actOn {} (not the container kind)",
            res.act_on
        );
        let c = g.get("app.docker").expect("app.docker concept");
        assert_eq!(c.name, "Docker");
        let r2 =
            resolve_local(&g, "list docker containers").expect("list docker containers resolves");
        assert_eq!(r2.act_on, "docker.container");
    }

    /// Misspelled concept words are read through the fuzzy expansion; short
    /// words and file names are not touched.
    ///
    /// Go: `TestR4dFuzzyConceptWords` (r4d_fixes_test.go).
    #[test]
    fn r4d_fuzzy_concept_words() {
        let g = seed_graph();
        let res = resolve_local(&g, "select worksp 1").expect("select worksp 1 resolves");
        assert_eq!(res.action_id, "act.switch-workspace");
        let res = resolve_local(&g, "open term").expect("open term resolves");
        assert!(
            res.concept_id == "desktop.terminal" && res.action_id == "act.open",
            "open term -> {res:?}, want desktop.terminal act.open"
        );
        let res =
            resolve_local(&g, "change backgrnd to blue").expect("change backgrnd to blue resolves");
        assert!(
            res.params.get("value").and_then(|v| v.as_str()) == Some("color.blue")
                && res.action_id == "act.set",
            "change backgrnd to blue -> {res:?}"
        );
        let got = fuzzy_expand_request(&g, "create dir foo on the desktop");
        assert!(
            !got.contains("foot") && got.contains("foo"),
            "fuzzyExpandRequest changed a short name: {got:?}"
        );
    }

    /// Browser tab and history actions resolve against the browser's own
    /// concepts when a browser is on screen; with none, "open a new tab" opens
    /// the browser and a request naming a site is still opening the site.
    ///
    /// Go: `TestBrowserTabAndHistoryActionsResolve` (browserchrome_test.go).
    #[test]
    fn browser_tab_and_history_actions_resolve() {
        let g = seed_graph();
        let browser = ResolveContext {
            on_screen: on_screen_of(&["browser.tab-bar", "browser.viewport"]),
            ..Default::default()
        };
        for (text, action, act_on) in [
            ("open a new tab", "act.new-tab", "desktop.web-browser"),
            ("new tab", "act.new-tab", "desktop.web-browser"),
            ("go back", "act.back", "desktop.web-browser"),
            ("go back a page", "act.back", "desktop.web-browser"),
            ("go forward", "act.forward", "desktop.web-browser"),
            ("reload the page", "act.refresh", "desktop.web-browser"),
        ] {
            let res = resolve_local_ctx(&g, text, &browser)
                .unwrap_or_else(|| panic!("{text:?} resolved to nothing"));
            assert!(
                res.action_id == action && res.act_on == act_on,
                "{text:?} -> action {} actOn {}, want {action} on {act_on}",
                res.action_id,
                res.act_on
            );
        }
        // With no browser on screen "open a new tab" opens the browser.
        let none = ResolveContext::default();
        let res = resolve_local_ctx(&g, "open a new tab", &none).expect("open a new tab resolves");
        assert!(
            res.action_id == "act.open" && res.act_on == "desktop.web-browser",
            "open a new tab with no browser {res:?}, want opening the browser"
        );
        let res =
            resolve_local_ctx(&g, "open example.com in a new tab", &browser).expect("resolves");
        assert!(
            res.concept_id == "web.site" && res.action_id == "act.open",
            "open example.com in a new tab -> {res:?}, want opening the site"
        );
        assert_eq!(str_param(&res.params, "domain"), "example.com");
    }

    /// "open the first result" / "click the second result" on a search results
    /// page: the links of the page, picked by reading order — never the
    /// terminal's output (whose alias is "result").
    ///
    /// Go: `TestResultOrdinalResolvesToThePagesLinks` (search_results_test.go).
    #[test]
    fn result_ordinal_resolves_to_the_pages_links() {
        let g = seed_graph();
        let rc = browser_page_ctx();
        for (text, nth) in [
            ("open the first result", 1),
            ("click the first result", 1),
            ("open the second result", 2),
            ("click the second result", 2),
            ("open the third result", 3),
            ("open result 2", 2),
            ("open the first link", 1),
            ("open the last result", -1),
        ] {
            let res = resolve_local_ctx(&g, text, &rc)
                .unwrap_or_else(|| panic!("{text:?} resolved to nothing"));
            assert!(
                res.action_id == "act.click" && res.act_on == "web.page.link",
                "{text:?} -> {} on {}, want act.click on web.page.link",
                res.action_id,
                res.act_on
            );
            assert_eq!(int_param(&res.params, "nth"), nth, "{text:?} -> nth");
        }
        // A tab is the browser's own strip, not a page row.
        let res =
            resolve_local_ctx(&g, "open the first tab", &rc).expect("open the first tab resolves");
        assert_ne!(
            res.act_on, "web.page.link",
            "open the first tab -> {res:?}, want the browser's tab"
        );
        // Without a browser on screen nothing is a page link.
        if let Some(res) =
            resolve_local_ctx(&g, "open the first result", &ResolveContext::default())
        {
            assert_ne!(
                res.act_on, "web.page.link",
                "open the first result outside a browser -> {res:?}"
            );
        }
    }

    /// "click on vlc media player" while a browser shows a page: the program is
    /// not on screen, so the words are page content (a result title), not the
    /// program. With the program's window on screen the program itself is
    /// meant.
    ///
    /// Go: `TestClickOnProgramNameOffScreenTargetsPageText` (search_results_test.go).
    #[test]
    fn click_on_program_name_off_screen_targets_page_text() {
        let g = seed_graph();
        let rc = browser_page_ctx();
        let res = resolve_local_ctx(&g, "click on vlc media player", &rc).expect("resolves");
        assert!(
            res.action_id == "act.click" && res.act_on == "web.page.link",
            "click on vlc media player -> {res:?}, want act.click on web.page.link"
        );
        let sel = str_param(&res.params, "select");
        assert!(
            sel.contains("vlc") && sel.contains("player"),
            "select = {sel:?}, want the result title's words"
        );
        // VLC itself on screen: its own window is what is clicked.
        let rc2 = ResolveContext {
            on_screen: on_screen_of(&[
                "app.vlc",
                "desktop.web-browser",
                "web.page",
                "browser.viewport",
            ]),
            ..rc.clone()
        };
        let res2 = resolve_local_ctx(&g, "click on vlc media player", &rc2).expect("resolves");
        assert_eq!(
            res2.act_on, "app.vlc",
            "click on vlc media player with VLC open -> {res2:?}"
        );
    }

    /// "search for linux kernel and open the official website": the search is a
    /// web search (the other clause names a website), and the bare "the official
    /// website" is the website of the search's subject.
    ///
    /// Go: `TestSearchForTopicAndOpenOfficialWebsite` (search_results_test.go).
    #[test]
    fn search_for_topic_and_open_official_website() {
        let g = seed_graph();
        let whole = "search for linux kernel and open the official website";
        let rc = browser_page_ctx();
        let search = resolve_local_ctx(
            &g,
            "search for linux kernel",
            &ResolveContext {
                whole: whole.into(),
                on_screen: rc.on_screen.clone(),
                ..Default::default()
            },
        )
        .expect("resolves");
        assert_eq!(
            search.params.get("web"),
            Some(&Value::Bool(true)),
            "want a web search"
        );
        assert_eq!(str_param(&search.params, "query"), "linux kernel");
        let subj = resolution_subject(Some(&g), Some(&search));
        assert_eq!(subj, "linux kernel");
        let clause = with_official_site_of("open the official website", &subj);
        assert_eq!(clause, "open linux kernel's official website");
        let site = resolve_local_ctx(&g, &clause, &rc).expect("resolves");
        assert!(
            site.act_on == "web.site" && site.action_id == "act.open",
            "{clause:?} -> {site:?}, want opening the official website"
        );
        assert_eq!(str_param(&site.params, "name"), "linux kernel");
        assert!(
            site.params.get("officialOf").is_some(),
            "the official website request carries no subject"
        );
        // "search what is gimp, open the official website" (no "its"): the same.
        let search2 = resolve_local_ctx(
            &g,
            "search what is gimp",
            &ResolveContext {
                whole: "search what is gimp, open the official website".into(),
                on_screen: rc.on_screen.clone(),
                ..Default::default()
            },
        )
        .expect("resolves");
        let clause2 = with_official_site_of(
            "open the official website",
            &resolution_subject(Some(&g), Some(&search2)),
        );
        let site2 = resolve_local_ctx(&g, &clause2, &rc).expect("resolves");
        assert_eq!(
            site2.params.get("officialOf").and_then(|v| v.as_str()),
            Some("app.gimp"),
            "{clause2:?} -> {site2:?}, want the official website of GIMP"
        );
        // A disk search stays a disk search.
        if let Some(res) = resolve_local(&g, "search for notes.txt") {
            assert_ne!(
                res.params.get("web"),
                Some(&Value::Bool(true)),
                "search for notes.txt -> {res:?}"
            );
        }
        let res = resolve_local(&g, "find config.json in file system").expect("resolves");
        assert_ne!(
            res.params.get("web"),
            Some(&Value::Bool(true)),
            "find config.json in file system -> {res:?}"
        );
        // A topic that is not a program is only an official website request
        // when "official" is said.
        if let Some(res) = resolve_local(&g, "go to my website") {
            assert!(
                res.params.get("officialOf").is_none(),
                "go to my website -> {res:?}, want a plain site request"
            );
        }
    }

    /// "exit repl" / "quit python" closes the running Python REPL: the close
    /// action on the python program.
    ///
    /// Go: `TestReplExitResolutionIsCloseOnPython` (r4f_fixes_test.go).
    #[test]
    fn repl_exit_resolution_is_close_on_python() {
        let g = seed_graph();
        for req in [
            "exit repl",
            "close repl",
            "quit python",
            "exit python",
            "close the python repl",
        ] {
            let res = resolve_local_ctx(&g, req, &ResolveContext::default())
                .unwrap_or_else(|| panic!("{req:?} resolved to nothing"));
            assert!(
                res.action_id == "act.close" && res.concept_id == "app.python",
                "{req:?} -> {res:?}, want act.close on app.python"
            );
        }
    }

    /// A banner's "Dismiss for 7 days" button is a page element clicked with its
    /// words as the selector; the digit anchors the page row and a word beside
    /// it is found by its length, even when the reader misreads the word.
    ///
    /// Go: `TestR5dDismissBannerSelectorAndAnchors` (r5d_fixes_test.go).
    #[test]
    fn r5d_dismiss_banner_selector_and_anchors() {
        let g = seed_graph();
        let browser = ResolveContext {
            site: "banner.test".into(),
            on_screen: on_screen_of(&[
                "desktop.web-browser",
                "web.page",
                "browser.viewport",
                "browser.tab",
            ]),
            ..Default::default()
        };
        let banner = "We use cookies. Dismiss for 7 days";
        for text in [
            "click Dismiss for 7 days",
            "click 'Dismiss for 7 days'",
            "click \"Dismiss for 7 days\"",
        ] {
            let res = resolve_local_ctx(&g, text, &browser)
                .unwrap_or_else(|| panic!("{text:?} resolved to nothing"));
            assert!(
                res.concept_id == "web.page.element" && res.action_id == "act.click",
                "{text:?} -> {res:?}, want web.page.element/act.click"
            );
            let sel = str_param(&res.params, "select");
            assert!(
                sel.contains("dismiss") && sel.contains("7"),
                "{text:?} select = {sel:?}, want the banner words"
            );
            let sel_words: Vec<String> = sel.split_whitespace().map(String::from).collect();
            let hw: Vec<String> = reader_norm(banner)
                .split_whitespace()
                .map(String::from)
                .collect();
            let got = anchored_tokens(&sel_words, &hw);
            // The digit 7 anchors the row and a word beside it is found by its
            // length ("day" beside "7" is the 3-letter "for").
            assert!(
                got.get(&1).copied().unwrap_or(false),
                "{text:?}: the digit 7 is not anchored: anchoredTokens({sel_words:?}, {banner:?}) = {got:?}"
            );
            assert!(
                got.len() >= 2,
                "{text:?}: anchoredTokens({sel_words:?}, {banner:?}) = {got:?}, want the banner row matched"
            );
        }
        // The same row read by a flaky letter reader (Dismiss misread as
        // "Dlsniss", same length): the anchor 7 and the word lengths still find
        // it.
        let read = "We use cookies. Dlsniss for 7 days";
        let sel: Vec<String> = ["dismiss", "7", "days"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let hw: Vec<String> = reader_norm(read)
            .split_whitespace()
            .map(String::from)
            .collect();
        let got = anchored_tokens(&sel, &hw);
        assert!(
            got.len() >= 2,
            "anchoredTokens({sel:?}, {read:?}) = {got:?}, want the misread banner matched"
        );
    }
}

/// The understanding_test.go / compound_test.go cases of the resolver.
#[cfg(test)]
mod understanding_tests {
    use super::*;

    /// Reading a file's contents is reading THAT file: the file is the target
    /// and its path the parameter; a folder's contents are listed instead.
    ///
    /// Go: `TestResolveFileReadIsReadingThatFile` (understanding_test.go).
    #[test]
    fn resolve_file_read_is_reading_that_file() {
        let g = seed_graph();
        for (text, want) in [
            (
                "show me the contents of /root/greeting.txt",
                "/root/greeting.txt",
            ),
            (
                "show the contents of /root/greeting.txt",
                "/root/greeting.txt",
            ),
            ("what's in /root/greeting.txt", "/root/greeting.txt"),
            ("what is in /root/greeting.txt", "/root/greeting.txt"),
            ("read /root/greeting.txt", "/root/greeting.txt"),
            ("cat /root/greeting.txt", "/root/greeting.txt"),
            ("read the file notes.txt", "notes.txt"),
            ("what does the file say?", ""),
        ] {
            let Some(res) = resolve_local(&g, text) else {
                panic!("{text:?} -> nil");
            };
            assert!(
                res.action_id == "act.read"
                    && res.concept_id == "file"
                    && res.concept_name == "file",
                "{text:?} -> {}/{} (actOn {}), want read/file: it must not list the file manager",
                res.concept_id,
                res.action_id,
                res.act_on
            );
            let Some(q) = res.question.as_deref() else {
                panic!("{text:?} -> no question, want kind file");
            };
            assert_eq!(q.kind, "file", "{text:?} -> question kind {}", q.kind);
            assert_eq!(str_param(&res.params, "path"), want, "{text:?} -> path");
        }
        // A folder's contents are listed, not read as a file.
        for text in [
            "show me the contents of the Downloads folder",
            "list the contents of the Desktop folder",
        ] {
            assert!(
                file_ask_question(text).is_none(),
                "{text:?} read as a file question; a folder is listed instead"
            );
        }
    }

    /// File actions name the file, never the file manager: concept, action, path,
    /// name and destination.
    ///
    /// Go: `TestResolveFileActionsWithPaths` (understanding_test.go).
    #[test]
    fn resolve_file_actions_with_paths() {
        let g = seed_graph();
        let cases = [
            (
                "delete the file junk.txt",
                "file",
                "act.delete",
                "",
                "junk.txt",
                "",
            ),
            (
                "delete the file /root/junk.txt",
                "file",
                "act.delete",
                "/root/junk.txt",
                "",
                "",
            ),
            (
                "rename the file /root/oldname.txt to /root/newname.txt",
                "file",
                "act.rename",
                "/root/oldname.txt",
                "",
                "/root/newname.txt",
            ),
            (
                "copy /root/keep.txt to /root/backup/",
                "file",
                "act.copy",
                "/root/keep.txt",
                "",
                "/root/backup/",
            ),
        ];
        for (text, concept, action, path, name, to) in cases {
            let Some(res) = resolve_local(&g, text) else {
                panic!("{text:?} -> nil");
            };
            assert!(
                res.concept_id == concept && res.action_id == action,
                "{text:?} -> {}/{}, want {concept}/{action} (the file, not the file manager)",
                res.concept_id,
                res.action_id
            );
            assert_eq!(str_param(&res.params, "path"), path, "{text:?} -> path");
            assert_eq!(str_param(&res.params, "name"), name, "{text:?} -> name");
            assert_eq!(str_param(&res.params, "to"), to, "{text:?} -> to");
        }
    }

    /// "create ... called X in <place>" keeps the destination: the name is not
    /// the place, and the place is a role of the message too.
    ///
    /// Go: `TestResolveCreateKeepsPlaceAndName` (understanding_test.go).
    #[test]
    fn resolve_create_keeps_place_and_name() {
        let g = seed_graph();
        let cases = [
            (
                "create a new folder called work in your home folder",
                "folder",
                "work",
                "~",
            ),
            (
                "create a folder called work in my home folder",
                "folder",
                "work",
                "~",
            ),
            (
                "create a new folder called reports",
                "folder",
                "reports",
                "",
            ),
            (
                "create a folder called photos on the Desktop",
                "folder",
                "photos",
                "~/Desktop",
            ),
            (
                "create a folder called data in Documents",
                "folder",
                "data",
                "~/Documents",
            ),
            ("create a new file called todo.txt", "file", "todo.txt", ""),
        ];
        for (text, concept, name, path) in cases {
            let Some(res) = resolve_local(&g, text) else {
                panic!("{text:?} -> nil");
            };
            assert_eq!(res.action_id, "act.create", "{text:?} action");
            assert_eq!(res.concept_id, concept, "{text:?} concept");
            assert_eq!(
                str_param(&res.params, "name"),
                name,
                "{text:?} -> name (the place is not part of the name)"
            );
            assert_eq!(str_param(&res.params, "path"), path, "{text:?} -> path");
        }
        // The place is a role of the message too (not dropped from the reading).
        let f = parse_semantics(&g, "create a new folder called work in your home folder");
        assert!(
            f.roles.name == "work" && f.roles.path == "~" && f.roles.destination == "~",
            "roles = {:?}, want name=work path=~ destination=~",
            (
                f.roles.name.clone(),
                f.roles.path.clone(),
                f.roles.destination.clone()
            )
        );
    }

    /// Opening a file in the text editor, saving the document there, and typing
    /// the text after a colon.
    ///
    /// Go: `TestResolveOpenFileInEditorAndSave` (understanding_test.go).
    #[test]
    fn resolve_open_file_in_editor_and_save() {
        let g = seed_graph();
        let res = resolve_local(&g, "open /root/shopping.txt in a text editor").expect("resolves");
        assert!(
            res.concept_id == "desktop.text-editor" && res.action_id == "act.open",
            "open file in editor -> {res:?}, want desktop.text-editor / act.open"
        );
        assert_eq!(str_param(&res.params, "path"), "/root/shopping.txt");
        // "save the file" is saving the document in the editor, not a file
        // manager action.
        let res = resolve_local(&g, "save the file").expect("resolves");
        assert!(
            res.concept_id == "desktop.text-editor" && res.action_id == "act.save",
            "save the file -> {res:?}, want desktop.text-editor / act.save"
        );
        let res = resolve_local(&g, "save the file as /root/notes.txt").expect("resolves");
        assert!(
            res.concept_id == "desktop.text-editor" && res.action_id == "act.save",
            "save as -> {res:?}, want desktop.text-editor / act.save"
        );
        assert_eq!(str_param(&res.params, "path"), "/root/notes.txt");
        // Typing the text after a colon is the text to type.
        let res = resolve_local(&g, "type: buy milk and eggs").expect("resolves");
        assert_eq!(res.action_id, "act.type", "type: text -> {res:?}");
        assert_eq!(str_param(&res.params, "text"), "buy milk and eggs");
    }

    /// BUG 3: "create a folder called alpha with a file notes.txt in it" is
    /// two steps (folder alpha, then file notes.txt), not one folder named
    /// with the whole phrase. BUG 4: "create a file todo.txt on the desktop
    /// saying buy milk" writes the text into the file.
    #[test]
    #[test]
    fn create_folder_with_a_file_and_file_saying_content() {
        let g = seed_graph();
        let got = clauses("create a folder called alpha with a file notes.txt in it");
        assert_eq!(
            got,
            vec!["create a folder called alpha", "create a file notes.txt in it"],
            "clauses = {got:?}"
        );
        let res = resolve_local(&g, &got[0]).expect("folder clause");
        assert_eq!(res.action_id, "act.create", "folder clause = {res:?}");
        assert_eq!(str_param(&res.params, "name"), "alpha", "folder name");
        let res = resolve_local(&g, &got[1]).expect("file clause");
        assert_eq!(res.action_id, "act.create", "file clause = {res:?}");
        assert_eq!(str_param(&res.params, "name"), "notes.txt", "file name");
        // With an action clause first ("open a terminal and create a folder
        // ... with a file ... in it") the bare file clause carries the
        // nearest verb (create), not the first clause's (open).
        let got = clauses("open a terminal and create a folder called alpha with a file notes.txt in it");
        assert_eq!(
            got,
            vec!["open a terminal", "create a folder called alpha", "create a file notes.txt in it"],
            "clauses = {got:?}"
        );

        let res = resolve_local(&g, "create a file todo.txt on the desktop saying buy milk")
            .expect("file with content resolves");
        assert_eq!(res.action_id, "act.save", "{res:?}");
        assert_eq!(
            res.params.get("writeText").and_then(|v| v.as_bool()),
            Some(true),
            "{res:?}"
        );
        assert_eq!(str_param(&res.params, "text"), "buy milk", "{res:?}");
        let p = str_param(&res.params, "path");
        assert!(p.ends_with("Desktop/todo.txt"), "path = {p:?}");
        // "create a file called report.txt in /root with the text hello":
        // the place is the folder and the text is the content.
        let res = resolve_local(&g, "create a file called report.txt in /root with the text hello")
            .expect("file with content in a folder resolves");
        assert_eq!(res.action_id, "act.save", "{res:?}");
        assert_eq!(str_param(&res.params, "text"), "hello", "{res:?}");
        assert_eq!(str_param(&res.params, "path"), "/root/report.txt", "{res:?}");
    }

    /// "switch to the terminal window" / "focus the file manager window" is
    /// act.switch-window on the program whose window is switched to.
    ///
    /// Go: `TestResolveSwitchToWindow` (understanding_test.go).
    #[test]
    fn resolve_switch_to_window() {
        let g = seed_graph();
        for text in [
            "switch to the terminal window",
            "switch to the file manager window",
            "focus the terminal window",
        ] {
            let Some(res) = resolve_local(&g, text) else {
                panic!("{text:?} -> nil");
            };
            assert_eq!(res.action_id, "act.switch-window", "{text:?} action");
            assert!(
                g.is_a(&res.concept_id, "program") || res.concept_id == C_WINDOW,
                "{text:?} -> concept {}, want the program whose window is switched to",
                res.concept_id
            );
        }
    }

    /// Questions about a named thing: the calculator's display, the desktop
    /// background's colour (also by hex name).
    ///
    /// Go: `TestQuestionKindsForThingValues` (understanding_test.go).
    #[test]
    fn question_kinds_for_thing_values() {
        let g = seed_graph();
        let res = resolve_local(&g, "what does the calculator show?").expect("resolves");
        let q = res.question.as_deref().expect("a question");
        assert!(
            q.kind == "what" && q.about == "app.calculator",
            "calculator question -> kind {} about {}",
            q.kind,
            q.about
        );
        let res = resolve_local(&g, "what color is the desktop background?").expect("resolves");
        assert_eq!(
            res.question
                .as_deref()
                .map(|q| q.kind.clone())
                .unwrap_or_default(),
            "color",
            "colour question"
        );
        let res = resolve_local(&g, "what is the desktop background color?").expect("resolves");
        assert_eq!(
            res.question
                .as_deref()
                .map(|q| q.kind.clone())
                .unwrap_or_default(),
            "color",
            "colour question (other word order)"
        );
        // "#ffc0cb" is pink among the colours the space knows.
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        let r = Runner::new(RunnerDeps {
            space: Some(s),
            request: "what color is the desktop background?".into(),
            no_sentinel: true,
            ..Default::default()
        });
        assert_eq!(r.color_name_for_hex("#ffc0cb"), "pink");
        assert_eq!(r.color_name_for_hex("#ffc0c8"), "pink", "quantized pink");
    }

    /// "if X, do Y" and "do Y if X" are one conditional clause; a chain keeps
    /// its steps and only the clauses around a condition are joined.
    ///
    /// Go: `TestConditionalClauseSegmentation` (compound_test.go).
    #[test]
    fn conditional_clause_segmentation() {
        let cases: Vec<(&str, Vec<&str>)> = vec![
            (
                "if the terminal is open, close it",
                vec!["if the terminal is open, close it"],
            ),
            (
                "if no terminal is open, open one",
                vec!["if no terminal is open, open one"],
            ),
            (
                "if the terminal is open then close it",
                vec!["if the terminal is open, close it"],
            ),
            (
                "close the terminal if it is open",
                vec!["close the terminal if it is open"],
            ),
            (
                "open a terminal, then if the terminal is open, close it",
                vec!["open a terminal", "if the terminal is open, close it"],
            ),
            (
                "create a folder called work in /root, then create a file called notes.txt in it",
                vec![
                    "create a folder called work in /root",
                    "create a file called notes.txt in it",
                ],
            ),
        ];
        for (text, want) in cases {
            let got = clauses(text);
            assert_eq!(got, want, "{text:?}");
        }
    }

    /// Clauses split a chain of tasks at its connectors ("and", ", then", ";").
    ///
    /// Go: `TestClauses` (chain_test.go).
    #[test]
    fn clauses_split_a_chain_of_tasks() {
        let cases: Vec<(&str, Vec<&str>)> = vec![
            (
                "open the applications menu and close it",
                vec!["open the applications menu", "close it"],
            ),
            (
                "open a terminal, type ls then press enter",
                vec!["open a terminal", "type ls", "press enter"],
            ),
            ("drag and drop the file", vec!["drag and drop the file"]),
            (
                "open terminal and firefox",
                vec!["open terminal", "open firefox"],
            ),
            (
                "open a terminal and a text editor",
                vec!["open a terminal", "open a text editor"],
            ),
            (
                "close the terminal and the file manager",
                vec!["close the terminal", "close the file manager"],
            ),
            (
                "maximize the window; move it to the top-left corner",
                vec!["maximize the window", "move it to the top-left corner"],
            ),
        ];
        for (text, want) in cases {
            let got = clauses(text);
            assert_eq!(got, want, "{text:?}");
        }
    }

    /// A pronoun in the second clause carries the thing the first one named.
    ///
    /// Go: `TestPronounCarriesTheThing` (chain_test.go).
    #[test]
    fn pronoun_carries_the_thing() {
        for (input, thing, want) in [
            ("close it", "applications menu", "close applications menu"),
            (
                "then close it",
                "applications menu",
                "close applications menu",
            ),
            ("close that", "file manager", "close file manager"),
        ] {
            let got = replace_pronoun(input, thing);
            let got = got.strip_prefix("then ").unwrap_or(&got).to_string();
            assert_eq!(got, want, "replacePronoun({input:?}, {thing:?})");
        }
        assert!(has_bare_pronoun("and close it"), "pronoun detection off");
        assert!(
            !has_bare_pronoun("and close the menu"),
            "pronoun detection off"
        );
    }

    /// "create a folder" / "... called X" / "... named X": the name is the
    /// parameter and a way to create a folder exists.
    ///
    /// Go: `TestCreateFolder` (create_test.go), resolve half.
    #[test]
    fn create_folder_names() {
        let g = seed_graph();
        for (text, want) in [
            ("create a folder", ""),
            ("create a new folder called test", "test"),
            ("make a folder named \"my photos\"", "my photos"),
        ] {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("{text:?} -> nil"));
            assert_eq!(res.action_id, "act.create", "{text:?} -> {res:?}");
            assert_eq!(str_param(&res.params, "name"), want, "{text:?} name");
        }
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        assert!(
            !s.plans("act.create", "folder").is_empty(),
            "no way to create a folder"
        );
    }

    /// A bare "close" closes everything on the display.
    ///
    /// Go: `TestCloseAloneClosesEverything` (create_test.go).
    #[test]
    fn close_alone_closes_everything() {
        let g = seed_graph();
        let res = resolve_local(&g, "close").expect("close resolves");
        assert!(
            res.action_id == "act.close" && res.act_on == "display",
            "close -> {res:?}, want act.close on display"
        );
    }

    /// Rich semantic parsing: create with a name and a place, counts, find,
    /// unknown programs, and clauses keeping the case of a file name.
    ///
    /// Go: `TestSemanticParsingRich` (create_test.go).
    #[test]
    fn semantic_parsing_rich() {
        let g = seed_graph();
        let res = resolve_local(&g, "create dir with name My_Project-1 in /tmp").expect("resolves");
        assert!(
            res.action_id == "act.create"
                && res.concept_id == "folder"
                && str_param(&res.params, "name") == "My_Project-1"
                && str_param(&res.params, "path") == "/tmp",
            "create dir with name+path -> name {:?} path {:?}",
            str_param(&res.params, "name"),
            str_param(&res.params, "path")
        );
        let res = resolve_local(&g, "create a folder named photos").expect("resolves");
        assert!(
            res.action_id == "act.create"
                && res.concept_id == "folder"
                && str_param(&res.params, "name") == "photos",
            "create folder named photos"
        );
        let res = resolve_local(&g, "create dir foo_bar").expect("resolves");
        assert!(
            res.action_id == "act.create"
                && res.concept_id == "folder"
                && str_param(&res.params, "name") == "foo_bar",
            "create dir direct"
        );
        // Close N windows.
        let res = resolve_local(&g, "close 3 windows").expect("resolves");
        assert!(
            res.action_id == "act.close"
                && res.concept_id == C_WINDOW
                && int_param(&res.params, "count") == 3,
            "close 3 windows"
        );
        let res = resolve_local(&g, "close two windows").expect("resolves");
        assert!(
            res.action_id == "act.close"
                && res.concept_id == C_WINDOW
                && int_param(&res.params, "count") == 2,
            "close two windows"
        );
        // Find in the file system.
        let res = resolve_local(&g, "find config.json in file system").expect("resolves");
        assert!(
            (res.action_id == "act.find" || res.action_id == "act.search")
                && str_param(&res.params, "query") == "config.json"
                && str_param(&res.params, "path") == "/",
            "find in fs"
        );
        let res = resolve_local(&g, "search for notes.txt in Documents").expect("resolves");
        assert!(
            (res.action_id == "act.find" || res.action_id == "act.search")
                && str_param(&res.params, "query") == "notes.txt"
                && str_param(&res.params, "path") == "~/Documents",
            "search in Documents"
        );
        // Launch an unknown / uninstalled app.
        let res = resolve_local(&g, "launch nonexistentapp123").expect("resolves");
        assert!(
            res.action_id == "act.open"
                && str_param(&res.params, "name") == "nonexistentapp123"
                && res.params.get("unknownProgram") == Some(&Value::Bool(true)),
            "launch unknown app -> {:?}",
            res.params
        );
        // Clauses preserve the case of file names.
        let cls = clauses("open file manager and create dir MyFolder_2");
        assert!(
            cls.len() == 2 && cls[0] == "open file manager" && cls[1] == "create dir MyFolder_2",
            "clauses = {cls:?}"
        );
    }
}

#[cfg(test)]
mod workday_resolve_tests {
    use super::*;

    /// Go: `TestProgramsInTextPrefersTheLongerName` (workday_fixes_test.go).
    #[test]
    fn test_programs_in_text_prefers_the_longer_name() {
        let g = seed_graph();
        let tokens = tokenize("tile the terminal and the file manager side by side");
        let vocab = vocabulary(&g);
        let progs = programs_in_text(&g, &tokens, &vocab);
        let ids: Vec<String> = progs.iter().map(|p| p.id.clone()).collect();
        assert!(
            ids.len() == 2 && ids[0] == "desktop.terminal" && ids[1] == "desktop.file-manager",
            "programsInText = {ids:?}, want [desktop.terminal desktop.file-manager] (never Nautilus via its one-word alias \"files\")"
        );
    }

    /// Go: `TestClausesKeepTwoProgramsTiledTogether` (workday_fixes_test.go).
    #[test]
    fn test_clauses_keep_two_programs_tiled_together() {
        let got = clauses("tile the terminal and the file manager side by side");
        assert_eq!(
            got.len(),
            1,
            "Clauses = {got:?}, want one clause (one tiling of two windows)"
        );
        let got = clauses("put the calculator and the terminal side by side");
        assert_eq!(got.len(), 1, "Clauses = {got:?}, want one clause");
        // Real two-step requests still split.
        let c = clauses("open a terminal and create a folder called work");
        assert_eq!(c.len(), 2, "Clauses = {c:?}, want two clauses");
        let c = clauses("close the terminal and move the file manager to the left half");
        assert_eq!(c.len(), 2, "Clauses = {c:?}, want two clauses");
    }
}

/// Go: context_fixes_test.go (the resolution tests not covered elsewhere).
#[cfg(test)]
mod context_fix_tests {
    use super::*;

    /// A correction follow-up ("i mean ...", "I said ...", "no, ...") replaces
    /// the previous place (Go: TestCorrectionPrefixReadsTheMeantRequest).
    #[test]
    fn correction_prefix_reads_the_meant_request() {
        let g = seed_graph();
        for (msg, want) in [
            ("i mean go to /home/root", "go to /home/root"),
            ("I said go to /root/ctxcorr", "go to /root/ctxcorr"),
            (
                "i meant open the Downloads folder",
                "open the Downloads folder",
            ),
            ("no, go to /tmp", "go to /tmp"),
            ("sorry, go to /root/Desktop", "go to /root/Desktop"),
            ("actually, open a terminal", "open a terminal"),
        ] {
            let rest = correction_rest(msg)
                .unwrap_or_else(|| panic!("CorrectionRest({msg:?}) = none, want {want:?}"));
            assert_eq!(rest, want, "CorrectionRest({msg:?})");
            let res =
                resolve_local_ctx(&g, &rest, &ResolveContext::default()).unwrap_or_else(|| {
                    panic!("the correction {rest:?} (from {msg:?}) does not resolve")
                });
            assert_ne!(
                res.concept_id, "average",
                "{msg:?} was read as the average: the correction words leaked"
            );
        }
        for msg in [
            "open a terminal",
            "no",
            "i mean",
            "remember that I prefer dark mode",
            "yes",
        ] {
            assert!(
                correction_rest(msg).is_none(),
                "CorrectionRest({msg:?}) = {:?}, want no correction",
                correction_rest(msg)
            );
        }
    }

    /// The old place is not kept alongside the new one
    /// (Go: TestCorrectionReplacesThePreviousPlace).
    #[test]
    fn correction_replaces_the_previous_place() {
        let g = seed_graph();
        let rest = correction_rest("i mean go to /home/root").expect("no correction read");
        let res =
            resolve_local_ctx(&g, &rest, &ResolveContext::default()).expect("correction resolves");
        assert_eq!(
            res.concept_id, "desktop.file-manager",
            "correction resolved to {res:?}, want the file manager"
        );
        assert_eq!(
            res.params
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            "/home/root",
            "path"
        );
        assert!(
            !res.reason.contains("/usr/local/bin"),
            "the old place leaked into the correction: {}",
            res.reason
        );
        // "i mean the left one": the previous request done differently.
        let eff = complete_correction(&g, "the left one", "close the right terminal window")
            .expect("CompleteCorrection(the left one)");
        assert!(
            eff.contains("left"),
            "CompleteCorrection(the left one) = {eff:?}"
        );
    }

    /// "open vlc" is VLC itself, not the generic video-player kind
    /// (Go: TestVlcResolvesToItsOwnProgram).
    #[test]
    fn vlc_resolves_to_its_own_program() {
        let g = seed_graph();
        let res = resolve_local_ctx(&g, "open vlc", &ResolveContext::default()).expect("open vlc");
        assert_eq!(
            res.concept_id, "app.vlc",
            "open vlc resolved to {:?}",
            res.concept_id
        );
        let res = resolve_local_ctx(&g, "open a video player", &ResolveContext::default())
            .expect("open a video player");
        assert_eq!(
            res.concept_id, "desktop.video-player",
            "open a video player resolved to {:?}",
            res.concept_id
        );
    }

    /// GIMP knowledge: a new canvas is a new image (Ctrl+N), and drawing a
    /// rectangle is the rectangle select tool then a drag
    /// (Go: TestGimpNewCanvasAndRectangle).
    #[test]
    fn gimp_new_canvas_and_rectangle() {
        let g = seed_graph();
        let cs = clauses("create new canvas and draw rectangle");
        assert_eq!(cs.len(), 2, "clauses = {cs:?}, want two");
        let res = resolve_local_ctx(&g, &cs[0], &ResolveContext::default())
            .expect("create new canvas resolves");
        assert_eq!(
            (res.action_id.as_str(), res.concept_id.as_str()),
            ("act.create", "media.image-document")
        );
        let ways = g
            .out("act.create", REL_MEANS)
            .iter()
            .filter(|e| {
                e.meta_string("scope") == "media.image-document"
                    && e.meta_string("key").trim_start_matches('+') == "ctrl+n"
            })
            .count();
        assert!(ways > 0, "no Ctrl+N way for creating a new image in GIMP");
        let res = resolve_local_ctx(&g, &cs[1], &ResolveContext::default())
            .expect("draw rectangle resolves");
        assert_eq!(
            (res.action_id.as_str(), res.concept_id.as_str()),
            ("act.draw", "geo.rectangle")
        );
        let tool = g
            .out("act.draw", REL_MEANS)
            .iter()
            .filter(|e| {
                e.meta_string("scope") == "geo.rectangle"
                    && e.to == "act.key"
                    && e.meta_string("key").trim_start_matches('+') == "r"
            })
            .count();
        assert!(
            tool > 0,
            "no R (rectangle select tool) way for drawing a rectangle"
        );
        let gimp = g.get("app.gimp").expect("GIMP is not seeded");
        assert_eq!(gimp.name, "GIMP");
    }

    fn browser_on_screen() -> ResolveContext {
        ResolveContext {
            site: "example.com".into(),
            on_screen: Some(Arc::new(|id: &str| {
                matches!(
                    id,
                    "desktop.web-browser"
                        | "browser.tab"
                        | "browser.tab-bar"
                        | "browser.chrome"
                        | "web.page"
                        | "web.site"
                )
            })),
            ..Default::default()
        }
    }

    /// A named text on the page a browser shows ("click on About") targets the
    /// page content (Go: TestNamedPageTextTargetsPageContent).
    #[test]
    fn named_page_text_targets_page_content() {
        let g = seed_graph();
        let rc = browser_on_screen();
        let res =
            resolve_local_ctx(&g, "click on About", &rc).expect("click on About did not resolve");
        assert_eq!(
            (res.act_on.as_str(), res.action_id.as_str()),
            ("web.page.link", "act.click"),
            "click on About resolved to {} {} (actOn {}), want act.click on web.page.link",
            res.action_id,
            res.concept_id,
            res.act_on
        );
        let sel = res
            .params
            .get("select")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        assert!(
            sel.contains("about"),
            "select = {sel:?}, want the words naming the page text"
        );
        // Without a browser on screen the same words are not a page click.
        if let Some(res) = resolve_local_ctx(&g, "click on About", &ResolveContext::default()) {
            assert_ne!(
                res.act_on, "web.page.link",
                "click on About outside a browser resolved to page content: {res:?}"
            );
        }
    }

    /// "show me where you see freeBSD text on the screen" with a browser page
    /// on screen is a show question, not a request to click the page's text
    /// block: the words "text"/"screen" belong to the question, and the show
    /// question is answered (a box on the word, or "I cannot see it").
    #[test]
    fn show_question_on_a_page_is_not_a_page_click() {
        let g = seed_graph();
        let rc = browser_on_screen();
        for text in [
            "show me where you see freeBSD text on the screen",
            "show me where you see zzqqxx text on the screen",
        ] {
            let res = resolve_local_ctx(&g, text, &rc);
            if let Some(res) = &res {
                assert_ne!(
                    (res.action_id.as_str(), res.concept_id.as_str()),
                    ("act.click", "web.page.text-block"),
                    "{text:?} resolved to a click on the page's text block: {res:?}"
                );
                // What is resolved is a question, not an action: the engine
                // answers it (showAnswer) instead of acting.
                let q = res
                    .question
                    .as_ref()
                    .unwrap_or_else(|| panic!("{text:?} resolved to an action, not a question: {res:?}"));
                assert_eq!(q.kind, "show", "{text:?}: question kind");
            }
            let q = parse_question(text, "", "").expect("a show question");
            assert_eq!(q.kind, "show", "{text:?}: question kind");
        }
    }

    /// A question naming a page element kind ("what links are on the page")
    /// is a question, not act.click on that element with the question's
    /// words as the selector (BUG 8: it clicked a link named "what are").
    #[test]
    fn question_naming_a_page_element_is_not_a_page_click() {
        let g = seed_graph();
        let rc = browser_on_screen();
        for text in [
            "what links are on the page",
            "what is on the page",
            "what buttons are on the page",
            "which images are on the page",
        ] {
            let q = parse_question(text, "", "").expect("a question");
            let res = resolve_local_ctx(&g, text, &rc);
            if let Some(res) = &res {
                // Still a question (answered by the QA path), never a page
                // element action on the question's words.
                assert!(
                    res.question.is_some() || res.act_on != "web.page.link",
                    "{text:?} ({}) resolved to {} on {}: {res:?}",
                    q.kind,
                    res.action_id,
                    res.act_on
                );
                assert!(
                    !(res.action_id == "act.click" && res.act_on == "web.page.link"),
                    "{text:?} ({}) resolved to a click on the page's link: {res:?}",
                    q.kind
                );
            }
            assert!(
                page_element_resolution(&g, text, "example.com", &tokenize(text)).is_none(),
                "{text:?} still resolves as a page element"
            );
        }
    }

    /// Several tabs ("close previous three tabs") are tabs of the browser
    /// strip, counted and closed one by one (Go: TestClosePreviousTabsResolvesToTabStrip).
    #[test]
    fn close_previous_tabs_resolves_to_tab_strip() {
        let g = seed_graph();
        let rc = ResolveContext {
            site: "example.com".into(),
            on_screen: Some(Arc::new(|id: &str| {
                matches!(
                    id,
                    "desktop.web-browser"
                        | "browser.tab"
                        | "browser.tab-bar"
                        | "web.page"
                        | "web.site"
                )
            })),
            ..Default::default()
        };
        let res = resolve_local_ctx(&g, "close previous three tabs", &rc)
            .expect("close previous three tabs did not resolve");
        assert_eq!(
            (res.action_id.as_str(), res.concept_id.as_str()),
            ("act.close-tab", "browser.tab"),
            "resolved to {} {}",
            res.action_id,
            res.concept_id
        );
        assert_eq!(
            res.params.get("count").and_then(|v| v.as_i64()),
            Some(3),
            "count"
        );
        assert_eq!(
            res.params.get("previous").and_then(|v| v.as_bool()),
            Some(true),
            "\"previous\" was not kept"
        );
        let res =
            resolve_local_ctx(&g, "close two tabs", &rc).expect("close two tabs did not resolve");
        assert_eq!(
            (res.action_id.as_str(), res.concept_id.as_str()),
            ("act.close-tab", "browser.tab")
        );
        assert_eq!(
            res.params.get("count").and_then(|v| v.as_i64()),
            Some(2),
            "count"
        );
    }

    /// A question or a "search on the web" is a web search in the browser; a
    /// file name is still searched on disk (Go: TestSearchQuestionIsAWebSearch).
    #[test]
    fn search_question_is_a_web_search() {
        let g = seed_graph();
        for text in [
            "search what is vlc",
            "search the web for gimp",
            "google what is thunar",
        ] {
            let res = resolve_local_ctx(&g, text, &ResolveContext::default())
                .unwrap_or_else(|| panic!("{text:?} did not resolve"));
            assert_eq!(
                res.params.get("web").and_then(|v| v.as_bool()),
                Some(true),
                "{text:?} is not read as a web search: {res:?}"
            );
            assert_eq!(res.concept_id, "desktop.web-browser", "{text:?} target");
        }
        for text in [
            "find config.json in file system",
            "search for notes.txt",
            "locate *.go in /tmp",
        ] {
            let res = resolve_local_ctx(&g, text, &ResolveContext::default())
                .unwrap_or_else(|| panic!("{text:?} did not resolve"));
            assert_ne!(
                res.params.get("web").and_then(|v| v.as_bool()),
                Some(true),
                "{text:?} is a filesystem search, not a web search: {res:?}"
            );
        }
    }
}

#[cfg(test)]
mod r4a_scroll_tests {
    use super::*;
    use crate::test_support::*;

    /// Scrolling speed: "slowly" and "very slowly" are small steps, "fast"
    /// big ones, and the speed is named in the resolution.
    ///
    /// Go: `TestR4aScrollSpeed` (r4a_fixes_test.go).
    #[test]
    fn test_r4a_scroll_speed() {
        let g = seed_graph();
        for (text, want) in [
            ("slowly scroll down", "slowly"),
            ("very slowly scroll down", "very slowly"),
            ("fast scroll down", "fast"),
            ("scroll down", ""),
        ] {
            let Some(res) = resolve_local_ctx(&g, text, &ResolveContext::default()) else {
                panic!("{text:?} -> nil, want act.scroll");
            };
            assert_eq!(res.action_id, "act.scroll", "{text:?} -> {res:?}, want act.scroll");
            let got = param_str(&res, "speed");
            assert_eq!(got, want, "{text:?} speed = {got:?}, want {want:?}");
            let dir = param_str(&res, "direction");
            assert_eq!(dir, "down", "{text:?} direction = {dir:?}, want down");
        }
        // The detail names the speed (the plan describes itself with it).
        let r = Runner::new(RunnerDeps { space: Some(new_test_space()), ..Default::default() });
        for (speed, dir, want) in [
            ("very slowly", "down", "scroll (down, very slowly)"),
            ("slowly", "down", "scroll (down, slowly)"),
            ("fast", "down", "scroll (down, fast)"),
        ] {
            let p = Plan {
                goal: "act.scroll".to_string(),
                primitive: "act.scroll".to_string(),
                params: [("speed".to_string(), serde_json::json!(speed)), ("direction".to_string(), serde_json::json!(dir))]
                    .into_iter()
                    .collect(),
                ..Default::default()
            };
            let got = r.describe_plan(&p);
            assert_eq!(got, want, "describePlan({speed}) = {got:?}, want {want:?}");
        }
    }
}

/// Wave-5 fix-test ports of the resolver (r5h, r3i, r3n, r5c, r5b).
#[cfg(test)]
mod wave5_tests {
    use super::*;

    /// "save/discard and close the editor" is one step; two unrelated tasks still split.
    ///
    /// Go: `TestR5hSaveAndCloseIsOneClause` (r5h_fixes_test.go).
    #[test]
    fn r5h_save_and_close_is_one_clause() {
        for req in [
            "discard the changes and close the editor",
            "save and close the editor",
            "save the file then quit",
            "close the editor without saving",
        ] {
            let got = clauses(req);
            assert_eq!(got.len(), 1, "Clauses({req:?}) = {got:?}, want one step");
        }
        let got = clauses("open the editor and close the terminal");
        assert_eq!(got.len(), 2, "two unrelated tasks still split: {got:?}");
    }

    /// "maximize the active window" names the window in use, not the input-focus
    /// state and not background settings.
    ///
    /// Go: `TestActiveWindowResolvesToDesktopWindow` (r3i_fixes_test.go).
    #[test]
    fn active_window_resolves_to_desktop_window() {
        let g = seed_graph();
        for text in [
            "maximize the active window",
            "maximize the current window",
            "maximize the focused window",
            "maximize the foreground window",
            "minimize the active window",
            "close the active window",
            "restore the active window",
        ] {
            let res = resolve_local(&g, text).unwrap_or_else(|| panic!("{text:?} did not resolve"));
            assert!(
                res.concept_id == C_WINDOW && res.act_on == C_WINDOW,
                "{text:?} -> concept={} actOn={}, want {C_WINDOW}",
                res.concept_id,
                res.act_on
            );
            assert_eq!(
                res.params.get("window").and_then(|v| v.as_str()),
                Some("active"),
                "{text:?} params={:?}, want window=active",
                res.params
            );
        }
        let res = resolve_local(&g, "maximize the active window").expect("resolves");
        assert_eq!(res.action_id, "act.maximize");
        // A named program still wins ("maximize the terminal").
        let res = resolve_local(&g, "maximize the terminal").expect("resolves");
        assert_eq!(res.concept_id, "desktop.terminal");
    }

    /// "open a terminal and a text editor" is two steps, each opening its program.
    ///
    /// Go: `TestOpenTwoProgramsInOneRequest` (r3n_fixes_test.go).
    #[test]
    fn open_two_programs_in_one_request() {
        let g = seed_graph();
        let cls = clauses("open a terminal and a text editor");
        assert_eq!(
            cls,
            vec!["open a terminal", "open a text editor"],
            "clauses = {cls:?}, want two steps"
        );
        let rc = ResolveContext { whole: "open a terminal and a text editor".into(), ..Default::default() };
        for (i, want) in ["desktop.terminal", "desktop.text-editor"].iter().enumerate() {
            let res = resolve_local_ctx(&g, &cls[i], &rc).unwrap_or_else(|| panic!("clause {} -> nil", cls[i]));
            assert!(
                res.action_id == "act.open" && res.act_on == *want,
                "clause {:?} -> {res:?}, want act.open on {want}",
                cls[i]
            );
        }
        for (text, want) in [
            ("open a terminal and type ls", vec!["open a terminal", "type ls"]),
            ("open a terminal and a python shell", vec!["open a terminal", "open a python shell"]),
            ("close the terminal and the file manager", vec!["close the terminal", "close the file manager"]),
            ("open the file manager and create a folder here", vec!["open the file manager", "create a folder here"]),
        ] {
            let got = clauses(text);
            assert_eq!(got, want, "{text:?}");
        }
    }

    /// Site addresses: IP hosts and host:port are websites, not localhost or versions.
    ///
    /// Go: `TestR5cSiteDomainIPAndHostPort` (r5c_fixes_test.go).
    #[test]
    fn r5c_site_domain_ip_and_host_port() {
        for (text, domain, url, ok) in [
            ("go to http://127.0.0.1:8001/", "127.0.0.1:8001", "http://127.0.0.1:8001/", true),
            ("go to http://192.168.1.10:8080/x", "192.168.1.10:8080", "http://192.168.1.10:8080/x", true),
            ("open http://127.0.0.1:8001/page.html", "127.0.0.1:8001", "http://127.0.0.1:8001/page.html", true),
            ("go to 127.0.0.1:8001", "127.0.0.1:8001", "127.0.0.1:8001", true),
            ("go to 192.168.1.10", "192.168.1.10", "192.168.1.10", true),
            ("go to localhost:8001", "localhost:8001", "localhost:8001", true),
            ("go to example.com:8080/x", "example.com:8080", "example.com:8080/x", true),
            ("go to http://r4a.test:8001/", "r4a.test:8001", "http://r4a.test:8001/", true),
            ("go to kernel.org", "kernel.org", "kernel.org", true),
            // Not addresses: a time, a version, a file name, a three-part version.
            ("meet at 10:30", "", "", false),
            ("version 6.1.197", "", "", false),
            ("version 1.2.3", "", "", false),
            ("save notes.md", "", "", false),
        ] {
            let got = site_domain_in(text);
            let want = if ok { Some((domain.to_string(), url.to_string())) } else { None };
            assert_eq!(got, want, "siteDomainIn({text:?})");
        }
        let g = seed_graph();
        let res = resolve_local(&g, "go to http://127.0.0.1:8001/").expect("resolves");
        assert!(
            res.concept_id == "web.site" && res.action_id == "act.open" && res.act_on == "web.site",
            "resolved {res:?}, want web.site / act.open"
        );
        assert_eq!(str_param(&res.params, "domain"), "127.0.0.1:8001");
        assert_eq!(str_param(&res.params, "url"), "http://127.0.0.1:8001/");
        let res = resolve_local(&g, "go to http://192.168.1.10:8080/x").expect("resolves");
        assert_eq!(str_param(&res.params, "domain"), "192.168.1.10:8080");
        let res = resolve_local(&g, "go to localhost:8001").expect("resolves");
        assert_eq!(str_param(&res.params, "domain"), "localhost:8001");
    }

    /// A follow-up that names its own entry ("hover over settings", "open system"
    /// after a menu) is not completed from the previous request; a pronoun is.
    ///
    /// Go: `TestR5bMenuFollowupsKeepEntryNames` (r5b_menu_fixes_test.go).
    #[test]
    fn r5b_menu_followups_keep_entry_names() {
        let g = seed_graph();
        let menu_prevs = [
            "open the applications menu",
            "open applications menu->settings",
            "open the applications menu and click settings",
        ];
        for prev in std::iter::once("open settings").chain(menu_prevs.iter().copied()) {
            for req in ["hover over settings", "hover over system", "hover over multimedia"] {
                assert!(
                    complete_followup(&g, req, prev).is_none(),
                    "follow-up {req:?} after {prev:?} was read as a completion: a hover names the thing hovered"
                );
            }
        }
        for prev in menu_prevs {
            for req in ["open system", "open multimedia"] {
                assert!(
                    complete_followup(&g, req, prev).is_none(),
                    "follow-up {req:?} after {prev:?} was read as a completion: an entry of the open menu names itself"
                );
            }
        }
        // A pronoun still takes the previous subject.
        let eff = complete_followup(&g, "hover over it", "open settings").expect("hover over it completed");
        assert!(eff.to_lowercase().contains("settings"), "hover over it -> {eff:?}, want the previous subject");
    }
}

/// Wave-7 fix-test ports of the resolver (r4b tab requests).
#[cfg(test)]
mod wave7_tests {
    use super::*;
    use serde_json::json;

    fn browser_on_screen_tabs() -> ResolveContext {
        ResolveContext {
            on_screen: Some(Arc::new(|id: &str| {
                matches!(
                    id,
                    "browser.tab" | "browser.tab-bar" | "browser.tab-new-button" | "desktop.web-browser"
                        | "browser.window" | "web.page" | "web.site"
                )
            })),
            ..Default::default()
        }
    }

    /// New-tab pages are tabs like any other: counts, new-tab closing by side,
    /// moving a tab to an end, the tab named kept as the selector.
    ///
    /// Go: `TestR4bTabRequestsResolve` (r4b_tab_fixes_test.go).
    #[test]
    fn r4b_tab_requests_resolve() {
        let g = seed_graph();
        let rc = browser_on_screen_tabs();
        struct Want {
            concept: &'static str,
            action: &'static str,
            params: Vec<(&'static str, Value)>,
            unset: Vec<&'static str>,
        }
        let w = |concept, action, params: Vec<(&'static str, Value)>, unset: Vec<&'static str>| Want {
            concept,
            action,
            params,
            unset,
        };
        let cases: Vec<(&str, Want)> = vec![
            ("open 2 new tabs", w("desktop.web-browser", "act.new-tab", vec![("count", json!(2))], vec![])),
            ("open two new tabs", w("desktop.web-browser", "act.new-tab", vec![("count", json!(2))], vec![])),
            ("open a new tab", w("desktop.web-browser", "act.new-tab", vec![], vec!["count"])),
            (
                "move python tab all the way to the right",
                w("browser.tab", "act.move", vec![("select", json!("python")), ("tabPlace", json!("last"))], vec!["corner", "dx", "dy"]),
            ),
            ("move the python tab to the far right", w("browser.tab", "act.move", vec![("select", json!("python")), ("tabPlace", json!("last"))], vec![])),
            ("move the python tab to the left end", w("browser.tab", "act.move", vec![("select", json!("python")), ("tabPlace", json!("first"))], vec![])),
            ("move the python tab one position to the right", w("browser.tab", "act.move", vec![("select", json!("python")), ("tabPlace", json!("next"))], vec![])),
            ("open python tab", w("browser.tab", "act.click", vec![("select", json!("python"))], vec![])),
            ("show me the python tab", w("browser.tab", "act.click", vec![("select", json!("python"))], vec![])),
            ("close new tabs", w("browser.tab", "act.close-tab", vec![("newTab", json!(true)), ("allNew", json!(true))], vec!["select", "tabPos"])),
            ("close all new tabs", w("browser.tab", "act.close-tab", vec![("newTab", json!(true)), ("allNew", json!(true))], vec![])),
            ("close the new tab on the right", w("browser.tab", "act.close-tab", vec![("newTab", json!(true)), ("newTabSide", json!("right"))], vec!["allNew"])),
            ("close the new tab", w("browser.tab", "act.close-tab", vec![("newTab", json!(true))], vec!["allNew", "newTabSide"])),
            ("close the previous tab", w("browser.tab", "act.close-tab", vec![("tabPos", json!("previous"))], vec![])),
            ("close the tab on the left", w("browser.tab", "act.close-tab", vec![("tabPos", json!("previous"))], vec!["where"])),
            ("close the tab on the right", w("browser.tab", "act.close-tab", vec![("tabPos", json!("next"))], vec!["where"])),
            ("close all tabs except the active one", w("browser.tab", "act.close-tab", vec![("others", json!(true))], vec![])),
            ("right click on the tab with wikipedia", w("browser.tab", "act.right-click", vec![("select", json!("wikipedia"))], vec![])),
            ("switch to the tab with python.org", w("browser.tab", "act.click", vec![("select", json!("python.org"))], vec![])),
        ];
        for (req, want) in &cases {
            let res = resolve_local_ctx(&g, req, &rc).unwrap_or_else(|| panic!("{req:?} -> nil"));
            assert_eq!(res.action_id, want.action, "{req:?} action");
            assert_eq!(res.concept_id, want.concept, "{req:?} concept");
            for (k, v) in &want.params {
                let got = res.params.get(*k).cloned().unwrap_or(Value::Null);
                assert_eq!(&got, v, "{req:?} -> params[{k}] (all: {:?})", res.params);
            }
            for k in &want.unset {
                assert!(res.params.get(*k).is_none(), "{req:?} -> params[{k}] = {:?}, want it unset", res.params.get(*k));
            }
        }
        // "how many new tabs are open?" is a tabs question counting new-tab pages.
        let q = parse_question("how many new tabs are open?", "display", "").expect("tabs question");
        assert!(q.kind == "tabs" && q.count && q.new_tabs, "how many new tabs are open? -> kind {} count {} new_tabs {}", q.kind, q.count, q.new_tabs);
        let q2 = parse_question("how many tabs are open?", "browser.state", "browser state").expect("tabs question");
        assert!(!q2.new_tabs, "how many tabs are open? -> want a tabs count of all tabs");
    }
}

#[cfg(test)]
mod site_suite_tests {
    use super::*;
    use crate::test_support::*;

    /// Website addresses are values the parser reads as addresses, not as the
    /// words they are made of: "kernel.org" is the site kernel.org, not the
    /// Linux kernel ("kernel").
    ///
    /// Go: `TestSiteDomainValues` (site_test.go).
    #[test]
    fn test_site_domain_values() {
        for (text, domain, url, ok) in [
            ("go to kernel.org", "kernel.org", "kernel.org", true),
            ("open https://kernel.org/releases", "kernel.org", "https://kernel.org/releases", true),
            ("check www.example.com/path now", "www.example.com", "www.example.com/path", true),
            ("look at the sub.domain.co.uk site", "sub.domain.co.uk", "sub.domain.co.uk", true),
            ("save notes.md", "", "", false),
            ("open config.json", "", "", false),
            ("download image.png from the folder", "", "", false),
            ("version 1.2", "", "", false),
            ("e.g. something", "", "", false),
        ] {
            let got = site_domain_in(text);
            let (d, u, got_ok) = match &got {
                Some((d, u)) => (d.as_str(), u.as_str(), true),
                None => ("", "", false),
            };
            assert!(
                got_ok == ok && d == domain && u == url,
                "{text:?} -> ({d:?}, {u:?}, {got_ok}), want ({domain:?}, {url:?}, {ok})"
            );
        }
        let g = seed_graph();
        assert!(g.get("web.site").is_some(), "concept web.site missing");
        assert!(g.is_a("web.site", "information"), "a website is information");
        let res = resolve_local(&g, "go to kernel.org").expect("go to kernel.org");
        assert!(
            res.concept_id == "web.site" && res.action_id == "act.open" && res.act_on == "web.site",
            "\"go to kernel.org\" -> {res:?}, want web.site / act.open"
        );
        assert!(
            param_str(&res, "domain") == "kernel.org" && param_str(&res, "url") == "kernel.org",
            "params = {:?}, want the domain and the address",
            res.params
        );
        // The clause that names the address decides what is asked of the site.
        match resolve_local(&g, "go to kernel.org and download latest LTS kernel") {
            Some(res) if res.action_id == "act.open" && res.concept_id == "web.site" => {}
            other => panic!("the whole request should open the site first: {other:?}"),
        }
        match resolve_local(&g, "download from kernel.org") {
            Some(res)
                if res.action_id == "act.download"
                    && res.concept_id == "web.site"
                    && param_str(&res, "domain") == "kernel.org" => {}
            other => panic!("download from kernel.org -> {other:?}"),
        }
        // The address is not read as the words its name is made of.
        let res = resolve_local(&g, "go to kernel.org").expect("go to kernel.org");
        assert!(
            res.concept_id != "os.kernel" && res.concept_id != "linux" && res.concept_id != "term.kernel",
            "the domain was read as the Linux kernel: {res:?}"
        );
    }

    /// The open browser is the current context the request belongs to: "go to
    /// kernel.org" is connected to that browser — the resolution says so and
    /// the semantic frame is bound to it.
    ///
    /// Go: `TestBrowserContextBinding` (site_test.go).
    #[test]
    fn test_browser_context_binding() {
        let s = new_test_space();
        let firefox = r#"{"windows":[{"id":7,"title":"Mozilla Firefox","class":"firefox","instance":"Navigator","type":"normal","x":100,"y":100,"width":1000,"height":700}]}"#;
        let img = new_synth_screen(1920, 1080).with_panel().img;
        let _ = s.new_observation(Some(Arc::new(img.clone())), firefox, Point::default(), false, std::time::Duration::ZERO);

        // The resolver binds the site request to the open browser when it is
        // told what is on screen.
        let rc = ResolveContext {
            on_screen: Some(Arc::new(|id: &str| id == "desktop.web-browser")),
            ..Default::default()
        };
        let res = resolve_local_ctx(s.graph(), "go to kernel.org", &rc).expect("resolution");
        assert_eq!(
            param_str(&res, "context"),
            "desktop.web-browser",
            "resolution = {res:?}, want the browser context bound"
        );
        assert!(
            res.reason.contains("browser open now"),
            "reason = {:?}, want the current browser context",
            res.reason
        );
        // Without a browser on screen nothing is bound.
        let res = resolve_local_ctx(s.graph(), "go to kernel.org", &ResolveContext::default()).expect("resolution");
        let ctx_param = res.params.get("context");
        assert!(
            ctx_param.is_none() || ctx_param == Some(&Value::Null),
            "resolution = {res:?}, want no context"
        );

        // The semantic frame of the request is bound to the browser open now.
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "go to kernel.org".to_string(),
            ..Default::default()
        });
        let mut f = parse_semantics(s.graph(), "go to kernel.org");
        assert!(f.context.is_none(), "a frame parsed without a screen has no context: {:?}", f.context);
        r.bind_semantic_context(&mut f);
        match &f.context {
            Some(c) if c.concept_id == "desktop.web-browser" && c.on_screen => {}
            other => panic!("the request is not bound to the open browser: {other:?}"),
        }
        // A request that has nothing to do with the browser is not bound.
        let r2 = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "close the terminal".to_string(),
            ..Default::default()
        });
        let mut f2 = parse_semantics(s.graph(), "close the terminal");
        r2.bind_semantic_context(&mut f2);
        assert!(f2.context.is_none(), "an unrelated request was bound to the browser: {:?}", f2.context);
        // With no browser open, the request is not bound.
        let s2 = new_test_space();
        let _ = s2.new_observation(Some(Arc::new(img)), r#"{"windows":[]}"#, Point::default(), false, std::time::Duration::ZERO);
        let r3 = Runner::new(RunnerDeps {
            space: Some(s2.clone()),
            request: "go to kernel.org".to_string(),
            ..Default::default()
        });
        let mut f3 = parse_semantics(s2.graph(), "go to kernel.org");
        r3.bind_semantic_context(&mut f3);
        assert!(f3.context.is_none(), "nothing is open, yet the request was bound: {:?}", f3.context);
    }

    /// The site is opened by the browser's own command with the address
    /// ("firefox https://kernel.org", "xdg-open https://kernel.org").
    ///
    /// Go: `TestSiteOpenWayCommand` (site_test.go).
    #[test]
    fn test_site_open_way_command() {
        let s = new_test_space();
        let plans = s.plans("act.open", "web.site");
        let run = plans.iter().any(|p| p.primitive == "act.run" && p.command);
        assert!(run, "no command way to open a site: {plans:?}");
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "go to kernel.org".to_string(),
            ..Default::default()
        });
        let res = resolve_local(s.graph(), "go to kernel.org").expect("go to kernel.org");
        let cmd = r.fill_command(&res, "{browser} {url}").expect("fillCommand");
        assert!(cmd.contains("https://kernel.org"), "command = {cmd:?}, want the site's address");
        let cmd = r.fill_command(&res, "{browser} {domain}").expect("fillCommand domain");
        assert!(cmd.trim().ends_with("kernel.org"), "command = {cmd:?}, want the bare domain");
    }
}

/// Go: `r3ah_fixes_test.go` — the calculator's keys, and the workspace switch
/// cells, resolved to the right concept.
#[cfg(test)]
mod r3ah_resolve_tests {
    use super::*;

    /// "click the 4 button on the calculator" is about the 4 key, the
    /// calculator being where it is — not about the calculator (whose window
    /// centre is the MR key, and beside it the menu bar).
    ///
    /// Go: `TestKeyButtonOnProgramResolvesToTheKey` (r3ah_fixes_test.go).
    #[test]
    fn key_button_on_program_resolves_to_the_key() {
        let g = seed_graph();
        for (text, want) in [
            (
                "click the 4 button on the calculator",
                "desktop.button-digit-4",
            ),
            (
                "press the sqrt button on the calculator",
                "desktop.button-op-sqrt",
            ),
            (
                "press the 7 button on the calculator",
                "desktop.button-digit-7",
            ),
            ("press 5 on the calculator", "desktop.button-digit-5"),
        ] {
            let Some(res) = resolve_local(&g, text) else {
                panic!("{text:?} did not resolve");
            };
            let ok = res.act_on == want
                || res.concept_id == want
                || (want.ends_with('-') && res.act_on.starts_with(want));
            assert!(
                ok,
                "{text:?} resolved to {} (actOn {}); want the key {want}",
                res.concept_id, res.act_on
            );
        }
        // The program itself is still the program when no key is named.
        for (text, want) in [
            ("open the calculator", "app.calculator"),
            ("close the calculator", "app.calculator"),
            ("maximize the calculator window", "desktop.calculator"),
        ] {
            let Some(res) = resolve_local(&g, text) else {
                panic!("{text:?} did not resolve");
            };
            assert_eq!(
                res.concept_id, want,
                "{text:?} resolved to {res:?}; want {want}"
            );
        }
    }

    /// "click workspace 1 on the panel" clicks the workspace (its cell in the
    /// switcher), not the calculator's 1 key: a number written right after the
    /// thing the request names ("workspace 1") is that thing's number, not a
    /// key press. A key is still the target when named as one.
    ///
    /// Go: `TestClickWorkspaceOnPanelIsTheWorkspaceNotTheOneKey`
    /// (r3ah_fixes_test.go).
    #[test]
    fn click_workspace_on_panel_is_the_workspace_not_the_one_key() {
        let g = seed_graph();
        for text in [
            "click workspace 1 on the panel",
            "click workspace 2 on the panel",
            "click workspace 1",
        ] {
            let Some(res) = resolve_local(&g, text) else {
                panic!("{text:?} did not resolve");
            };
            assert!(
                res.act_on == "workspace" || res.concept_id == "workspace",
                "{text:?} resolved to concept={} actOn={} ({}); want the workspace",
                res.concept_id,
                res.act_on,
                res.reason
            );
        }
        for (text, want) in [
            ("click the 4 button", "desktop.button-digit-4"),
            ("press the 7 key", "desktop.button-digit-7"),
            (
                "click the 4 button on the calculator",
                "desktop.button-digit-4",
            ),
        ] {
            let Some(res) = resolve_local(&g, text) else {
                panic!("{text:?} did not resolve");
            };
            assert!(
                res.act_on == want || res.concept_id == want,
                "{text:?} resolved to {res:?}; want {want}"
            );
        }
    }
}
