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
            if !question_words().iter().any(|q| *q == w.as_str()) {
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

pub fn question_words() -> &'static [&'static str] {
    &[
        "what", "when", "where", "which", "who", "how", "why", "do", "did", "does", "was", "were", "are", "am", "have",
        "has", "had", "will", "would", "can", "could", "remember", "recall", "know", "tell", "show", "remind", "again",
        "say", "said", "asked", "ask", "anything",
    ]
}

pub fn re_question_start() -> &'static Regex {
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
    pub fn memory_recall_answer(&mut self) -> Option<String> {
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
    pub fn answer_from_memory(&mut self, ctx: &Ctx, text: &str) -> anyhow::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FakeReporter, new_test_space};
    use std::sync::Arc;

    /// Reads a message and keeps what it states, as Engine.Run does for a
    /// message that only asks to remember something (Go's `applyRemember`).
    fn apply_remember(s: &Arc<Space>, text: &str) {
        let frame = parse_semantics(s.graph(), text);
        assert!(
            semantic_only_kind(&frame),
            "{:?} is not a semantic-only message (kind {})",
            text,
            frame.kind
        );
        s.memory().apply_semantics(&frame, "t-remember", "");
    }

    fn runner(s: &Arc<Space>, request: &str) -> Runner {
        Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "q".into(),
            request: request.into(),
            reporter: Some(FakeReporter::new()),
            no_sentinel: true,
            ..Default::default()
        })
    }

    #[test]
    fn parse_remembered_kv_reads_name_and_value() {
        assert_eq!(parse_remembered_kv("my project folder is /root/projects"), Some(("my project folder".into(), "/root/projects".into())));
        assert_eq!(parse_remembered_kv("my favorite color = blue"), Some(("my favorite color".into(), "blue".into())));
        assert_eq!(parse_remembered_kv("my meeting is at 3pm in room 4"), Some(("my meeting".into(), "at 3pm in room 4".into())));
        assert!(parse_remembered_kv("hello there").is_none());
        assert!(parse_remembered_kv("the is ").is_none());
    }

    #[test]
    fn remembered_place_is_substituted_into_task() {
        let s = new_test_space();
        apply_remember(&s, "remember that my project folder is /root/projects");

        let (expanded, ok) = s.memory().expand_remembered("create a file called notes.txt in my project folder");
        assert!(ok, "the remembered place was not substituted into the task");
        assert_eq!(expanded, "create a file called notes.txt in /root/projects");
        // The task the engine would read resolves with the real path.
        let res = resolve_local_ctx(s.graph(), &expanded, &ResolveContext::default()).expect("resolution");
        assert_eq!(res.params.get("path").and_then(|v| v.as_str()), Some("/root/projects"), "resolution = {:?}", res);
        assert_eq!(res.params.get("name").and_then(|v| v.as_str()), Some("notes.txt"), "name = {:?}, want notes.txt", res.params.get("name"));
        // A phrase that is only part of the remembered one is left alone: "my
        // project" does not mean /root/projects on its own.
        assert!(!s.memory().expand_remembered("create a folder in my project").1, "a partial phrase was substituted");
        // Another remembered name is not touched by this one.
        assert!(!s.memory().expand_remembered("open the file manager").1, "an unrelated request was rewritten");
        // A possessive is not the place itself.
        let (got, ok) = s.memory().expand_remembered("show me my project folder's contents");
        assert!(!ok && !got.contains("/root/projects"), "possessive was expanded: {:?}", got);
    }

    #[test]
    fn remembered_facts_answered() {
        let s = new_test_space();
        apply_remember(&s, "remember that my favorite color is blue");
        apply_remember(&s, "remember that my meeting is at 3pm in room 4");
        apply_remember(&s, "remember that my project folder is /root/projects");

        for (q, want) in [
            ("what is my favorite color?", "blue"),
            ("what's my favorite color?", "blue"),
            ("when is my meeting?", "3pm"),
            ("where is my project folder?", "/root/projects"),
            ("do you remember my meeting?", "meeting"),
        ] {
            let mut r = runner(&s, q);
            let ans = r.memory_recall_answer();
            if q.starts_with("do you remember") {
                // "do you remember ..." is a memory question of the question
                // path, not one of the recalled-fact questions.
                assert!(ans.is_none(), "{:?} was answered by the recall shortcut: {:?}", q, ans);
                continue;
            }
            let Some(ans) = ans else {
                panic!("{:?}: no answer from memory", q);
            };
            assert!(
                ans.to_lowercase().contains(&want.to_lowercase()),
                "{:?} → {:?}, want it to mention {:?}",
                q,
                ans,
                want
            );
        }
        // A question about something never remembered is left to the question
        // path (the screen): it is not answered from an unrelated remembered name.
        let mut r = runner(&s, "what is the background color?");
        if let Some(ans) = r.memory_recall_answer() {
            panic!("unrelated question answered from memory: {:?}", ans);
        }
        // "what did you do?" is answered from the task memory, not the screen.
        let mut r = runner(&s, "what did you do so far?");
        if let Some(ans) = r.memory_recall_answer() {
            panic!("nothing was done yet, but got {:?}", ans);
        }
    }

    #[test]
    fn remembered_fact_revision_on_update() {
        let s = new_test_space();
        apply_remember(&s, "remember that my favorite color is blue");
        apply_remember(&s, "remember that my favorite color is red");

        let mut r = runner(&s, "what is my favorite color?");
        let ans = r.memory_recall_answer();
        let ok = ans.is_some();
        let ans = ans.unwrap_or_default();
        assert!(
            ok && ans.contains("red") && !ans.contains("blue"),
            "answer = {:?} ok={}, want the latest value (red)",
            ans,
            ok
        );
        let revs = s.memory().revisions().list(REV_SCOPE_ELEMENT, "remembered:favorite color");
        assert!(revs.len() >= 2, "revisions = {:?}, want the creation and the update", revs);
        let found_old = revs.iter().any(|rv| {
            rv.changes
                .iter()
                .any(|c| c.field == "value" && c.old == Some(serde_json::json!("blue")) && c.new == Some(serde_json::json!("red")))
        });
        assert!(found_old, "no revision records blue → red: {:?}", revs);
    }

    #[test]
    fn what_did_you_do_from_timeline() {
        let s = new_test_space();
        let m = s.memory();
        m.record_event("task-start", "", "", "request: what time is it?", 0);
        m.record_event("task-end", "display", "display", "completed: The clock shows 12:00.", 10);
        m.record_event("task-start", "", "", "request: open a terminal", 0);
        m.record_event("task-end", "desktop.terminal", "terminal", "completed: open a terminal: xfce4-terminal started, window confirmed", 1500);

        let ans = m.recent_work_answer(false);
        assert!(ans.contains("open a terminal") && ans.contains("xfce4-terminal"), "what did you do = {:?}", ans);
        assert!(!ans.contains("what time"), "a question was reported as work: {:?}", ans);
        let ans = m.recent_work_answer(true);
        assert!(ans.contains("You asked me to open a terminal"), "what was I doing = {:?}", ans);
        // The runner answers it from memory without looking at the screen.
        let mut r = runner(&s, "what did you do?");
        let got = r.memory_recall_answer();
        assert!(
            got.as_deref().map(|g| g.contains("open a terminal")).unwrap_or(false),
            "memory_recall_answer = {:?}",
            got
        );

        // In a fresh memory (no timeline) the last task kept in semantic memory
        // is the answer.
        let m2 = ConceptMemory::new();
        m2.remember_element(SemanticElement {
            kind: ELEM_TASK.into(),
            key: "last.task".into(),
            text: "open the file manager".into(),
            value: Some(serde_json::json!({"outcome": "completed", "summary": "open the file manager: thunar window on screen"})),
            importance: 0.5,
            source: "engine".into(),
            tier: TIER_SHORT.into(),
            ..Default::default()
        });
        let got = m2.recent_work_answer(false);
        assert!(got.contains("open the file manager") && got.contains("thunar"), "last task answer = {:?}", got);
    }

    #[test]
    fn question_does_not_replace_last_task() {
        let s = new_test_space();
        let rep = FakeReporter::new();
        let mut done = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t1".into(),
            request: "open a terminal".into(),
            reporter: Some(rep.clone()),
            no_sentinel: true,
            ..Default::default()
        });
        done.ep_mut().outcome = STATUS_COMPLETED.into();
        done.ep_mut().summary = "open a terminal: window confirmed".into();
        done.ep_mut().target = Some(Box::new(Resolution {
            concept_id: "desktop.terminal".into(),
            action_id: "act.open".into(),
            ..Default::default()
        }));
        done.record_task_memory();

        let mut q = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t2".into(),
            request: "what is my favorite color?".into(),
            reporter: Some(rep.clone()),
            no_sentinel: true,
            ..Default::default()
        });
        q.ep_mut().target = Some(Box::new(Resolution { concept_id: "display".into(), action_id: "act.ask".into(), ..Default::default() }));
        q.ep_mut().outcome = STATUS_COMPLETED.into();
        q.ep_mut().summary = "My favorite color is blue.".into();
        q.record_task_memory();

        let el = s.memory().recent_element("last.task").expect("last.task");
        assert_eq!(el.text, "open a terminal", "last.task = {:?}, want the task before the question", el.text);
        // The last task is durable: it survives a restart (drained to SQLite).
        let (els, _, _, _) = s.memory().drain_semantic_dirty();
        let durable = els.iter().any(|e| e.key == "last.task" && e.text == "open a terminal");
        assert!(durable, "last.task was not durable: drained {:?}", els);
        // ... and a restored memory answers from it when the timeline is empty.
        let restored = ConceptMemory::new();
        restored.restore_semantic(&els, &[]);
        let ans = restored.recent_work_answer(true);
        assert!(ans.contains("open a terminal"), "restored memory answer = {:?}", ans);
    }

    /// A minimal session for the engine: a blank screen and no windows.
    struct BlankSession;

    impl Session for BlankSession {
        fn capture_screenshot(&self, _ctx: &Ctx) -> anyhow::Result<Arc<Frame>> {
            Ok(Arc::new(Frame::filled(1920, 1080, [0xff, 0xff, 0xff, 0xff])))
        }
        fn windows_json(&self, _ctx: &Ctx) -> anyhow::Result<String> {
            Ok("{\"windows\":[]}".to_string())
        }
        fn cursor_position(&self) -> (i32, i32) {
            (0, 0)
        }
    }

    #[test]
    fn remember_statement_is_not_a_followup() {
        let s = new_test_space();
        let rep = FakeReporter::new();
        let mut task = Task {
            id: "t-rem".into(),
            message: "remember that my favorite color is blue".into(),
            previous_message: "create a file called notes.txt in my project folder".into(),
            ..Default::default()
        };
        let deps = Dependencies { reporter: Some(rep.clone()), session: Some(Arc::new(BlankSession)), ..Default::default() };
        // Go's test installs the space with SetDefault and runs alone; here
        // the tests of the binary run in parallel threads, so the space is
        // installed for this thread only (`Engine::run` reads `default()`).
        let res = with_thread_space(&s, || Engine::new().run(&Ctx::background(), &mut task, &deps));
        if let Err(err) = res {
            panic!("Run: {err}");
        }
        // The semantic-only path closes through `finish_semantic_task`, which
        // cannot see the task crate and so attaches no reporter: the
        // confirmation is read off the world timeline (Go reads
        // fakeReporter.detail here).
        let detail = s
            .memory()
            .snapshot()
            .timeline
            .iter()
            .rev()
            .find(|e| e.kind == "task-end")
            .map(|e| e.summary.clone())
            .unwrap_or_default();
        assert!(detail.contains("completed"), "status detail = {:?}", detail);
        assert!(
            detail.contains("my favorite color is blue") && !detail.contains("file manager"),
            "remember confirmation = {:?}, want the statement kept as asked",
            detail
        );
        let _ = &rep;
        let el = s.memory().elements_of_kind(ELEM_REMEMBERED);
        assert!(!el.is_empty() && el[0].value == Some(serde_json::json!("blue")), "remembered facts = {:?}", el);
        s.stop_crash_watch();
    }

    #[test]
    fn what_did_you_do_tells_the_whole_session() {
        let s = new_test_space();
        let m = s.memory();
        m.record_event("task-start", "", "", "request: open a browser and go to example.com", 0);
        m.record_event(
            "task-end",
            "web.site",
            "website",
            "completed: go to example.com: open by run a command (chromium https://example.com); website confirmed after 262ms",
            26000,
        );
        m.record_event("task-start", "", "", "request: open a new tab", 0);
        m.record_event(
            "task-end",
            "desktop.web-browser",
            "web browser",
            "broken: new tab web browser did not succeed: no window of the web browser on screen for key",
            18000,
        );
        m.record_event("task-start", "", "", "request: what time is it?", 0);
        m.record_event("task-end", "display", "display", "completed: The clock shows 14:32.", 10);
        for (i, req) in ["open a terminal", "list the files in the terminal", "open a text editor", "save the file as /root/meeting.txt"]
            .iter()
            .enumerate()
        {
            m.record_event("task-start", "", "", &format!("request: {req}"), 0);
            m.record_event(
                "task-end",
                "program",
                "program",
                &format!("completed: {req}: done in {} ms; window confirmed", 100 + i),
                100,
            );
        }
        // The question being answered now is already started (its task-start
        // is recorded before the answer is looked up) but not ended.
        m.record_event("task-start", "", "", "request: what did you do?", 0);

        let ans = m.recent_work_answer(false);
        for want in [
            "open a browser and go to example.com",
            "open a new tab — did not work (new tab web browser did not succeed",
            "open a terminal",
            "list the files in the terminal",
            "open a text editor",
            "save the file as /root/meeting.txt",
        ] {
            assert!(ans.contains(want), "what did you do = {:?}, want it to tell {:?}", ans, want);
        }
        assert!(!ans.contains("what time is it"), "a question was reported as work: {:?}", ans);
        assert!(!ans.contains("website confirmed after 262ms"), "a long session's lines should be compact: {:?}", ans);
        // Once answered, the account starts again: the next "what did you do?"
        // tells what was done since.
        m.record_event("task-end", "display", "display", &format!("completed: {ans}"), 5);
        m.record_event("task-start", "", "", "request: close the calculator", 0);
        m.record_event("task-end", "desktop.calculator", "calculator", "completed: close the calculator: closed 1 window(s)", 3000);
        let ans = m.recent_work_answer(false);
        assert!(
            ans.contains("close the calculator") && !ans.contains("open a terminal"),
            "after the question was answered the account should start afresh: {:?}",
            ans
        );
        // Very long accounts drop their oldest tasks and say so.
        for i in 0..20 {
            m.record_event("task-start", "", "", &format!("request: task number {i}"), 0);
            m.record_event("task-end", "program", "program", &format!("completed: task number {i}: done"), 10);
        }
        let ans = m.recent_work_answer(false);
        assert!(
            ans.contains("earlier task(s)") && ans.contains("task number 19") && !ans.contains("task number 0 —"),
            "a very long account should drop its oldest tasks and say so: {:?}",
            ans
        );
    }

    #[test]
    fn first_clause_and_short_outcome() {
        assert_eq!(first_clause("open the terminal: it started. Then more."), "open the terminal: it started");
        assert_eq!(first_clause("did the thing — success"), "did the thing");
        assert_eq!(short_outcome("could not find the window — no such window", "broken"), "did not work (could not find the window)");
        assert_eq!(short_outcome("opened it", "completed"), "opened it");
        assert_eq!(short_outcome("  ", "completed"), "");
        assert_eq!(upper_first("hello there"), "Hello there");
    }
    /// A finished task's goals and what it kept are written before the task
    /// ends: a restart right after it does not bring the goal back
    /// "in-progress" nor lose a remembered fact (Go
    /// `TestTaskMemoryPersistsAcrossRestart`).
    #[test]
    fn task_memory_persists_across_restart() {
        use crate::test_support::{TempDir, WdDesktop, WdTermActuator, run_task};
        let dir = TempDir::new("mem-recall-restart");
        let path = dir.join("space.db");
        let s = open(&path, "1920x1080").expect("open the space");
        let d = WdDesktop::new();
        let act: Arc<dyn Actuator> = WdTermActuator::new(d.clone());
        let mut run = |id: &str, message: &str| {
            let mut task = Task { id: id.into(), message: message.into(), ..Default::default() };
            let rep = run_task(&s, &d, act.clone(), &mut task);
            assert_eq!(
                rep.status(),
                STATUS_COMPLETED,
                "{message}: status={} detail={}",
                rep.status(),
                rep.detail()
            );
        };
        run("p1", "never close the terminal window");
        run("p2", "remember that my favorite color is blue");
        run("p3", "open a terminal");

        s.close().expect("close the space");
        let s2 = open(&path, "1920x1080").expect("reopen the space");
        // The task goal and its subgoal are met, not left in-progress.
        let goals = s2.memory().goals_list();
        assert!(!goals.is_empty(), "no goals after restart");
        for g in &goals {
            if (g.kind == GOAL_TASK || g.kind == GOAL_SUBGOAL) && g.title == "open a terminal" {
                assert_eq!(g.status, GOAL_MET, "goal {} {:?} is {} after restart, want met", g.id, g.title, g.status);
            }
        }
        // The constraint and the remembered fact survived and are used.
        assert!(
            s2.memory().constraint_blocks("act.close", "desktop.terminal").is_some(),
            "the constraint was lost across the restart"
        );
        let mut r = runner(&s2, "what is my favorite color?");
        let ans = r.memory_recall_answer();
        assert!(
            ans.as_deref().map(|a| a.contains("blue")).unwrap_or(false),
            "remembered fact after restart = {ans:?}"
        );
        let _ = s2.close();
    }

}
