//! Port of `backend/internal/execution-engine/concept-space/v1/memory_recall.go`.
//!
//! Remembered names and answers from memory: a user's "remember that my
//! project folder is /root/projects" is more than a sentence in a log: it
//! names a place. The request that follows ("create a file called notes.txt in
//! my project folder") is read with that name put in place of the words ("in
//! /root/projects"), and a question about it ("what is my favorite color?",
//! "when is my meeting?") is answered from what was kept — never by looking
//! at the screen for something to do. "What did you do?" / "what was I doing?"
//! are answered from the world timeline and the task memory.

use crate::*;
use chrono::{DateTime, Utc};
use regex::Regex;
use std::sync::OnceLock;
use th_core::Ctx;

fn re_remembered_kv() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^(.{2,60}?)\s+(?:is|are|was|were|equals?|=|:)\s+(.+)$").expect("valid regex"))
}

/// parseRememberedKV reads a remembered statement as a name → value fact.
/// Only a real name (a noun phrase with a content word, not a whole sentence)
/// and a non-empty value are taken.
pub fn parse_remembered_kv(text: &str) -> Option<(String, String)> {
    let text = text.trim().trim_end_matches(['.', '!']).trim();
    let m = re_remembered_kv().captures(text)?;
    let phrase = m.get(1).map(|x| x.as_str().trim()).unwrap_or("").to_string();
    let value = m.get(2).map(|x| x.as_str().trim()).unwrap_or("").to_string();
    if content_tokens(&phrase).is_empty() || value.is_empty() || tokens_of(&phrase).len() > 6 {
        return None;
    }
    Some((phrase, value))
}

/// tokensOf: the raw lower-case words of a text.
pub fn tokens_of(s: &str) -> Vec<String> {
    word_regex().find_iter(&s.to_lowercase()).map(|m| m.as_str().to_string()).collect()
}

fn word_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[a-z0-9]+(?:\+[a-z0-9]+)*").expect("valid regex"))
}

/// rememberedFact is a name → value pair the user asked to remember.
#[derive(Clone, Debug, Default)]
pub struct RememberedFact {
    pub phrase: String,
    pub value: String,
    pub importance: f64,
    pub updated_at: DateTime<Utc>,
}

impl ConceptMemory {
    /// Returns the remembered name → value facts still live, most important
    /// first.
    pub fn remembered_facts(&self) -> Vec<RememberedFact> {
        let inner = self.lock();
        let now = Utc::now();
        let mut out: Vec<RememberedFact> = Vec::new();
        for el in inner.elements.values() {
            if el.kind != ELEM_REMEMBERED {
                continue;
            }
            if !is_zero_time(&el.expires_at) && now > el.expires_at {
                continue;
            }
            let v = match el.value.as_ref().and_then(|v| v.as_str()) {
                Some(v) if !v.trim().is_empty() && !el.text.trim().is_empty() => v.trim().to_string(),
                _ => continue,
            };
            out.push(RememberedFact {
                phrase: el.text.trim().to_string(),
                value: v,
                importance: el.importance,
                updated_at: el.updated_at,
            });
        }
        out.sort_by(|a, b| {
            if a.importance != b.importance {
                return b.importance.total_cmp(&a.importance);
            }
            b.updated_at.cmp(&a.updated_at)
        });
        out
    }

    /// ExpandRemembered puts the remembered names and places into a request:
    /// after "remember that my project folder is /root/projects", "create a
    /// file called notes.txt in my project folder" is read as "create a file
    /// called notes.txt in /root/projects". Whole phrases only (so "my
    /// project" never eats "my project folder"), the longest first, and a
    /// possessive is left alone.
    pub fn expand_remembered(&self, request: &str) -> (String, bool) {
        if request.trim().is_empty() {
            return (request.to_string(), false);
        }
        let mut facts = self.remembered_facts();
        if facts.is_empty() {
            return (request.to_string(), false);
        }
        facts.sort_by(|a, b| b.phrase.chars().count().cmp(&a.phrase.chars().count()));
        let mut out = request.to_string();
        let mut changed = false;
        for f in &facts {
            let pattern = format!(r"(?i)\b{}\b", regex::escape(&f.phrase));
            let re = match Regex::new(&pattern) {
                Ok(re) => re,
                Err(_) => continue,
            };
            let loc = match re.find(&out) {
                Some(m) => m,
                None => continue,
            };
            // "my project folder's contents" names something of the folder,
            // not the folder itself: leave it for the request to resolve.
            let rest = &out[loc.end()..];
            if rest.starts_with('\'') || rest.starts_with('\u{2019}') {
                continue;
            }
            out = format!("{}{}{}", &out[..loc.start()], f.value, rest);
            changed = true;
        }
        if !changed {
            return (request.to_string(), false);
        }
        (out, true)
    }

    /// recallRemembered finds the remembered name → value fact a question is
    /// about: the remembered name's content words are all in the question
    /// ("what is my favorite color?" → "my favorite color" → "blue"; "when is
    /// my meeting?" → "my meeting" → "at 3pm in room 4").
    pub fn recall_remembered(&self, question: &str) -> Option<(String, String)> {
        let facts = self.remembered_facts();
        if facts.is_empty() {
            return None;
        }
        let qt = content_tokens(question);
        if qt.is_empty() {
            return None;
        }
        let mut asked: Vec<String> = Vec::new();
        for w in &qt {
            if !question_words().contains(w.as_str()) {
                asked.push(w.clone());
            }
        }
        if asked.is_empty() {
            return None;
        }
        let mut best: Option<usize> = None;
        let mut best_score = 0.0f64;
        for (i, f) in facts.iter().enumerate() {
            let ft = content_tokens(&f.phrase);
            if ft.is_empty() {
                continue;
            }
            let mut hits = 0usize;
            for w in &ft {
                let wlen = w.chars().count();
                for a in &asked {
                    if w == a || (wlen >= 3 && (a.contains(w.as_str()) || w.contains(a.as_str()))) {
                        hits += 1;
                        break;
                    }
                }
            }
            if hits == 0 || hits < ft.len() {
                continue; // every word of the remembered name has to be asked about
            }
            let score = hits as f64 / ft.len() as f64 + f.importance * 0.01;
            if score > best_score {
                best = Some(i);
                best_score = score;
            }
        }
        let i = best?;
        Some((facts[i].phrase.clone(), facts[i].value.clone()))
    }

    /// recentWorkAnswer answers "what did you do?" / "what was I doing?" from
    /// the world timeline: the tasks that finished, newest last, each with the
    /// request that asked for it and what came of it. Questions are not
    /// counted as work. When the timeline is empty (a fresh process with
    /// restored memory), the last task kept in semantic memory is used.
    pub fn recent_work_answer(&self, doing: bool) -> String {
        struct Item {
            req: String,
            summary: String,
            status: String,
        }
        let mut items: Vec<Item> = Vec::new();
        let last_el: Option<SemanticElement>;
        {
            let inner = self.lock();
            let mut pending = String::new();
            for ev in &inner.timeline {
                match ev.kind.as_str() {
                    "task-start" => {
                        pending = ev.summary.trim().strip_prefix("request:").unwrap_or(ev.summary.trim()).trim().to_string();
                    }
                    "task-end" => {
                        if pending.is_empty() {
                            continue;
                        }
                        let req = std::mem::take(&mut pending);
                        if parse_question(&req, "", "").is_some() {
                            // A question is not something the engine did; an
                            // answered "what did you do?" starts a new account:
                            // what is reported is everything since it was last
                            // asked... The question being answered now has no
                            // end yet.
                            if re_ask_what_did_you_do().is_match(&req.to_lowercase()) {
                                items.clear();
                            }
                            continue;
                        }
                        let mut sum = ev.summary.clone();
                        let mut status = String::new();
                        for st in ["completed: ", "broken: ", "canceled: "] {
                            if let Some(rest) = sum.strip_prefix(st) {
                                sum = rest.to_string();
                                status = st.trim_end_matches(": ").to_string();
                                break;
                            }
                        }
                        items.push(Item { req, summary: sum, status });
                    }
                    _ => {}
                }
            }
            last_el = inner.elements.get("last.task").filter(|el| !el.text.trim().is_empty()).cloned();
        }

        if items.is_empty() {
            if let Some(last) = &last_el {
                let mut sum = String::new();
                if let Some(v) = last.value.as_ref().and_then(|v| v.as_object()) {
                    sum = v.get("summary").and_then(|x| x.as_str()).unwrap_or("").to_string();
                }
                // The stored summary starts with the request itself; strip
                // that when it is the same, so the answer does not say it
                // twice.
                let prefix = format!("{}:", last.text.trim());
                let sum = sum.trim();
                let sum = sum.strip_prefix(prefix.as_str()).unwrap_or(sum).trim().to_string();
                items.push(Item { req: last.text.trim().to_string(), summary: sum, status: String::new() });
            }
        }
        if items.is_empty() {
            return String::new();
        }
        if doing {
            let it = items.last().expect("non-empty");
            if it.summary.is_empty() {
                return format!("You asked me to {}.", it.req);
            }
            return format!("You asked me to {} — {}.", it.req, it.summary);
        }
        // A short session (three tasks or fewer) is told in full. A long one —
        // a workday with the browser, a terminal and a text editor — is told
        // as a whole: every task since the question was last asked, one
        // compact line each (what was asked, what came of it), the failed ones
        // named as such, the oldest ones dropped first when the account gets
        // too long.
        if items.len() <= 3 {
            if items.len() == 1 {
                let it = &items[0];
                if it.summary.is_empty() {
                    return format!("I did what you asked: {}.", it.req);
                }
                return format!("I did what you asked: {} — {}.", it.req, it.summary);
            }
            let mut parts: Vec<String> = Vec::new();
            for (i, it) in items.iter().enumerate() {
                if it.summary.is_empty() {
                    parts.push(format!("{}) {}", i + 1, it.req));
                    continue;
                }
                parts.push(format!("{}) {} — {}", i + 1, it.req, it.summary));
            }
            return format!("So far: {}.", parts.join("; "));
        }
        const MAX_ITEMS: usize = 14;
        let mut older = 0usize;
        if items.len() > MAX_ITEMS {
            older = items.len() - MAX_ITEMS;
            items = items.split_off(older);
        }
        let mut parts: Vec<String> = Vec::new();
        for (i, it) in items.iter().enumerate() {
            let outcome = short_outcome(&it.summary, &it.status);
            if outcome.is_empty() {
                parts.push(format!("{}) {}", i + 1, it.req));
                continue;
            }
            parts.push(format!("{}) {} — {}", i + 1, it.req, outcome));
        }
        let mut head = "Since you last asked, I did ".to_string();
        if older > 0 {
            head = format!("{} earlier task(s) and, since you last asked, ", older);
        }
        format!("{}{}.", head, parts.join("; "))
    }
}

fn question_words() -> &'static [&'static str] {
    &[
        "what", "when", "where", "which", "who", "how", "why", "do", "did", "does", "was", "were", "are", "am", "have",
        "has", "had", "will", "would", "can", "could", "remember", "recall", "know", "tell", "show", "remind", "again",
        "say", "said", "asked", "ask", "anything",
    ]
}

fn re_question_start() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^\s*(what|when|where|who|which|how|did|do|does|is|are|was|were|can|could|would|will|list|tell|show)\b")
            .expect("valid regex")
    })
}

/// "what did you do?", "what have you done so far?", "what have you been
/// doing?"
fn re_ask_what_did_you_do() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\bwhat\s+(?:did|have)\s+you\s+(?:just\s+|so\s+far\s+)?(?:do|done|been\s+doing)\b|\bwhat\s+did\s+you\s+do\b|\bwhat\s+you\s+did\b")
            .expect("valid regex")
    })
}

/// "what was I doing?", "what am I doing?", "where was I?"
fn re_ask_what_was_i_doing() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\bwhat\s+(?:was|am)\s+i\s+(?:doing|working\s+on|up\s+to)\b|\bwhere\s+was\s+i\b").expect("valid regex")
    })
}

/// shortOutcome condenses what came of a task to one clause for a long
/// account: the first clause of its summary, cut at a sentence or a detail
/// marker; a task that did not work says so with its reason.
pub fn short_outcome(summary: &str, status: &str) -> String {
    let summary = summary.trim();
    if summary.is_empty() {
        return String::new();
    }
    if !status.is_empty() && status != "completed" {
        let reason = first_clause(summary);
        if reason.is_empty() {
            return "did not work".to_string();
        }
        return format!("did not work ({})", reason);
    }
    first_clause(summary)
}

/// firstClause is the beginning of a summary up to its first detail marker
/// (" — ", "; ", ": " after a few words) or sentence end, at most ~110
/// characters.
pub fn first_clause(s: &str) -> String {
    let mut s = s.trim().to_string();
    if let Some(i) = s.find(". ") {
        s = s[..i].to_string();
    }
    if let Some(i) = s.find(" — ") {
        s = s[..i].to_string();
    }
    if let Some(i) = s.find("; ") {
        s = s[..i].to_string();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s.chars().count() > 110 {
        let mut cut: String = s.chars().take(110).collect();
        if let Some(i) = cut.rfind(' ') {
            if cut[..i].chars().count() > 60 {
                cut = cut[..i].to_string();
            }
        }
        s = format!("{}…", cut);
    }
    s
}

/// upperFirst upper-cases the first letter of a sentence.
pub fn upper_first(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        return s.to_string();
    }
    let mut chars = s.chars();
    let first = chars.next().expect("non-empty");
    let first = if first.is_ascii_lowercase() { first.to_ascii_uppercase() } else { first };
    format!("{}{}", first, chars.as_str())
}

impl Runner {
    /// memoryRecallAnswer answers a question about what the engine did or
    /// about what the user asked it to remember, from the task memory and
    /// semantic memory — never by looking at the screen for an action to take.
    /// Returns None when the message is not such a question (or when the
    /// question path already answers it).
    pub fn memory_recall_answer(&self) -> Option<String> {
        let m = self.s.memory();
        let req = self.deps.request.trim().to_string();
        if req.is_empty() {
            return None;
        }
        if let Some(q) = parse_question(&req, "", "") {
            match q.kind.as_str() {
                "goal" | "memory" | "changes" | "fact" => return None, // answered by the question path
                _ => {}
            }
        }
        let low = req.to_lowercase();
        if !req.ends_with('?') && !re_question_start().is_match(&low) {
            return None;
        }
        let doing = re_ask_what_was_i_doing().is_match(&low);
        if re_ask_what_did_you_do().is_match(&low) || doing {
            let ans = m.recent_work_answer(doing);
            if !ans.is_empty() {
                return Some(ans);
            }
            return None;
        }
        // A question about something the user asked to remember ("what is my
        // favorite color?", "when is my meeting?") is answered from what was
        // kept, whatever the on-screen question parser would make of it.
        if let Some((phrase, value)) = m.recall_remembered(&req) {
            return Some(format!("{} is {}.", upper_first(&phrase), value));
        }
        None
    }

    /// answerFromMemory reports an answer read from memory as the task's
    /// result: the question and answer are kept (so "what did I just ask?"
    /// has an answer) and the answer is shown on the desktop when it can be.
    pub fn answer_from_memory(&self, ctx: &Ctx, text: &str) -> anyhow::Result<()> {
        let mut text = text.to_string();
        self.event("judge", "display", "", "a question about memory: answered from the task memory and what was kept");
        {
            let m = self.s.memory();
            m.remember_element(SemanticElement {
                kind: ELEM_QUESTION.into(),
                key: "last.question".into(),
                text: self.deps.request.clone(),
                importance: 0.4,
                confidence: 0.9,
                source: "user".into(),
                tier: TIER_SHORT.into(),
                task_ids: vec![self.deps.task_id.clone()],
                ..Default::default()
            });
            m.remember_element(SemanticElement {
                kind: ELEM_ANSWER.into(),
                key: "last.answer".into(),
                text: text.clone(),
                importance: 0.5,
                confidence: 0.9,
                source: "engine".into(),
                tier: TIER_SHORT.into(),
                task_ids: vec![self.deps.task_id.clone()],
                ..Default::default()
            });
        }
        let shown = self.say(ctx, &text);
        if !shown.is_empty() {
            text = format!("{} ({})", text, shown);
        }
        self.finish(STATUS_COMPLETED, &text)
    }
}
