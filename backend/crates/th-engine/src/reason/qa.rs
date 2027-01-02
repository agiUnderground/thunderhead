//! Port of `backend/internal/execution-engine/concept-space/v1/qa.go`.
//!
//! Questions and answers. A question asks for information, not for a change:
//! what the clock shows, how many windows are open, whether a program runs,
//! where a thing is, what is on the screen. The request is parsed for what is
//! asked and about what; the engine then looks — and acts where it must to see
//! (opens the clock popup) — until it holds the value, and reports it: on the
//! task and as a message on the desktop that goes away by itself (a word takes
//! a fifth of a second).

use crate::*;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What a request asks.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Question {
    /// time | count | exists | where | what | fact | goal | memory | winstate |
    /// activewindow | workspace | tabs | site
    pub kind: String,
    /// Concept the question is about ("" = the desktop).
    pub about: String,
    /// The question as asked.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// What it asks about, when it names something.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub query: String,
    /// tabs: which tab is active
    #[serde(skip_serializing_if = "is_false")]
    pub active: bool,
    /// tabs: how many
    #[serde(skip_serializing_if = "is_false")]
    pub count: bool,
    /// tabs: the count is of the new-tab (blank) pages
    #[serde(skip_serializing_if = "is_false")]
    pub new_tabs: bool,
}

/// `reShowPrefix` opens a request to show a thing ("show me where you see X",
/// "point out the terminal", "highlight the button").
pub fn re_show_prefix() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^\s*(?:please\s+)?(?:show(?:\s+me)?|point(?:\s+out|\s+to)?|highlight|mark|indicate|draw\s+(?:a\s+)?box(?:\s+around)?|circle|outline)\s+(.*)$")
            .expect("valid regex")
    });
    &RE
}

/// `factQuestions` names the fact a question asks for by its words: a concept
/// of the concept space whose value the engine knows how to read (its done-by
/// command). The words are matched longest first (in list order).
fn fact_questions() -> &'static [(Regex, &'static str)] {
    static FACTS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
        [
            (r"\b(kernel|linux)\b.*\b(version|release)\b|\bversion\b.*\b(kernel|linux)\b", "os.kernel-version"),
            (r"\b(operating system|os|distribution|distro|linux)\b.*\b(version|name|is (this|it))\b|\b(what|which)\s+(os|operating system|distribution|distro|linux)\b|\b(name of the|which) (distribution|distro)\b", "os.name"),
            (r"\b(kernel|linux)\b", "os.name"),
            (r"\b(uptime|how long .*(running|up)|running since|since when)\b", "os.uptime"),
            (r"\b(ip|network)\b.*\b(address|addr)\b|\b(my|lan|local) ip\b|\bip\b", "os.ip"),
            (r"\b(memory|ram)\b", "os.memory"),
            (r"\b(disk|storage|free space|hard drive|ssd)\b", "os.disk"),
            (r"\b(cpu|processor|cores?)\b", "os.cpu"),
            (r"\b(host|computer|machine) ?name\b|\bhostname\b", "os.hostname"),
            (r"\b(who am i|which user|user ?name|logged in|current user|what user)\b", "os.user"),
        ]
        .into_iter()
        .map(|(re, id)| (Regex::new(re).expect("static regex"), id))
        .collect()
    });
    &FACTS
}

static RE_QUESTION_START: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(what|which|how many|how much|how long|how big|how old|how fast|where|when|who|why|is there|are there|is |are |does |do |can you|could you|list|tell me|show me|name )").expect("static regex")
});
static RE_TIME_WORDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(time|clock|hour|date|day|today)\b").expect("static regex"));
static RE_DATE_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(date|day is it|day is today|day today|today'?s date|which day|what day)\b")
        .expect("static regex")
});
static RE_TIME_ONLY_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(time|hour|o'?clock|what time|clock)\b").expect("static regex")
});
static RE_WORKSPACE_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(which|what)\s+(workspace|desktop|virtual desktop)\b|\b(workspace|desktop)\s+(am i|are we|i am|we are|is (this|current|active))\b|\bcurrent (workspace|desktop)\b|\bwhere am i\b")
        .expect("static regex")
});
static RE_COUNT_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(how many|how much|number of|count|amount of)\b").expect("static regex")
});
static RE_EXISTS_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(is there|are there|is |are |exists?\b|open|opened|running|run|installed|any)\b")
        .expect("static regex")
});
static RE_WHERE_WORDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(where|in which part|on which side)").expect("static regex"));
static RE_WHAT_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(what|which|list|name)\b.*\b(open|on the screen|on screen|visible|running|see|shown)\b",
    )
    .expect("static regex")
});
/// Reading a file's contents ("show me the contents of /root/a.txt",
/// "what does the file say?") and asking a thing's property ("what colour is
/// the desktop background?").
static RE_SHOW_CONTENTS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:show|display|print|dump|cat|read|view)\s+(?:me\s+)?(?:the\s+)?(?:contents?|content|text)\b")
        .expect("static regex")
});
static RE_WHATS_IN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bwhat(?:'s|\s+is|\s+are)\s+(?:in|inside)\s+").expect("static regex")
});
static RE_FILE_SAYS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bwhat\s+does\s+(?:the\s+|that\s+|this\s+)?(?:file|text file|document)\b.*\b(?:say|says|contain|contains|hold|holds|have|has|read|show)\b")
        .expect("static regex")
});
static RE_READ_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:please\s+)?(?:read|cat)\s+(?:the\s+)?(?:file\s+)?(?:/|~|\./|\.\./|[A-Za-z0-9_-]+\.[A-Za-z0-9]{1,6}\b)")
        .expect("static regex")
});
static RE_ASK_COLOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:what|which)\b[^?]*\bcolou?r\b|\b(?:colou?r|background\s+colou?r)\s+of\s+the\s+(?:desktop|background|wallpaper)\b")
        .expect("static regex")
});
static RE_SHOW_WHERE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bwhere\b").expect("static regex"));
static RE_SHOW_SCREEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:on|in)\s+(?:the\s+)?screen\b|\bon\s+screen\b|\byou\s+see\b|\bvisible\b|\bcan\s+see\b")
        .expect("static regex")
});
static RE_TIME_VALUE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b([01]?\d|2[0-3]):[0-5]\d\b").expect("static regex"));
static RE_CLOCK_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b([01]?\d|2[0-3])\s*[:.lI|;]\s*([0-5]\d)\b").expect("static regex")
});
static RE_AMBIGUOUS_OPENER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(show me|tell me|list|name)\b").expect("static regex"));
/// The verb a request to check a fact of the computer opens with ("check the
/// kernel version", "verify the hostname", "show me the kernel version"): the
/// thing asked for is a fact, not an action.
static RE_CHECK_FACT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:please\s+|can you\s+|could you\s+)?(?:check|verify|show|display|tell me|report|print|find out|look at|what is|what's)\b")
        .expect("static regex")
});
/// Go's `reRefSameFor` (semantic.go): "do the same for firefox" is a command,
/// not a question.
static RE_QA_REF_SAME_FOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:do|apply|make|run|repeat)\s+the\s+same\s+(?:for|with|to|on)\s+(.+)$")
        .expect("static regex")
});

fn show_stop_word(w: &str) -> bool {
    matches!(
        w,
        "where"
            | "you"
            | "i"
            | "we"
            | "see"
            | "sees"
            | "can"
            | "do"
            | "does"
            | "on"
            | "in"
            | "the"
            | "a"
            | "an"
            | "screen"
            | "is"
            | "are"
            | "there"
            | "it"
            | "of"
            | "to"
            | "at"
            | "me"
            | "my"
            | "this"
            | "that"
            | "please"
            | "shown"
            | "visible"
            | "currently"
            | "now"
            | "display"
            | "displayed"
            | "point"
            | "out"
            | "locate"
            | "find"
    )
}

fn show_kind_word(w: &str) -> bool {
    matches!(
        w,
        "text"
            | "word"
            | "words"
            | "button"
            | "link"
            | "icon"
            | "image"
            | "label"
            | "heading"
            | "title"
            | "window"
            | "box"
            | "bar"
            | "field"
            | "logo"
    )
}

/// `parseQuestion` tells whether a request is a question and what it asks.
pub fn parse_question(text: &str, concept_id: &str, concept_name: &str) -> Option<Box<Question>> {
    let t = text.trim().to_lowercase();
    // "do it again" is a command to repeat the previous task (followup.rs
    // RE_FOLLOWUP_AGAIN), not a question: "do " opens it like "do you ..."
    // does, and the follow-up gate in the runner skips messages that parse as
    // a question ("again"/"repeat" alone never matched a question word).
    if is_repeat_request(&t) {
        return None;
    }
    // "is the file saved?", "does the file have unsaved changes?": answered
    // from the editor's title (the * marker) — before the memory questions,
    // whose "changes" word would otherwise claim it.
    if let Some(mut q) = saved_question(&t, concept_id) {
        q.text = text.trim().to_string();
        return Some(Box::new(q));
    }
    // Questions about goals and memory ("what are my goals?", "what did I ask
    // you to remember?", "what was I doing?") are answered from the semantic
    // memory, not from the screen.
    if let Some(mut q) = memory_question(&t) {
        q.text = text.trim().to_string();
        q.about = String::new();
        return Some(Box::new(q));
    }
    // Reading a file's contents ("show me the contents of
    // /root/greeting.txt", "what does the file say?", "cat
    // /root/greeting.txt") is answered by reading that file, whatever the
    // other words resolve to.
    if let Some(q) = file_ask_question(text) {
        return Some(Box::new(q));
    }
    // What a folder holds ("what files are in this folder?", "what is in the
    // Downloads folder?", "which files are in /root/docs?"): answered by
    // listing the folder on disk.
    if let Some(q) = folder_list_question(text) {
        return Some(Box::new(q));
    }
    // "do the same for firefox" starts with "do" but is a command, not a
    // question: only "do you/i/we/they ..." asks.
    if t.starts_with("do ")
        && !t.starts_with("do you")
        && !t.starts_with("do i")
        && !t.starts_with("do we")
        && !t.starts_with("do they")
        && !t.starts_with("do it")
    {
        return None;
    }
    if RE_QA_REF_SAME_FOR.is_match(&t) || is_resume_request(&t) {
        return None;
    }
    // "Show me where you see freeBSD text on the screen": the thing asked to
    // see is looked for on the screen.
    if let Some(mut q) = show_question(&t, concept_id) {
        q.text = text.trim().to_string();
        return Some(Box::new(q));
    }
    // "check the kernel version", "show the hostname": a request to check a
    // fact of the computer is a fact question although no question word
    // ("what", "which") opens it — the verb is "check"/"verify"/"show".
    if !t.contains("window") && RE_CHECK_FACT.is_match(&t) {
        for (re, id) in fact_questions() {
            if re.is_match(&t) {
                return Some(Box::new(Question {
                    kind: "fact".into(),
                    about: (*id).into(),
                    text: text.trim().to_string(),
                    ..Default::default()
                }));
            }
        }
    }
    // "show me the terminal" is a command; "tell me the time" is a question:
    // the ambiguous openers ask only when information words follow.
    if !t.ends_with('?')
        && RE_AMBIGUOUS_OPENER.is_match(&t)
        && !RE_TIME_WORDS.is_match(&t)
        && !RE_COUNT_WORDS.is_match(&t)
        && !RE_EXISTS_WORDS.is_match(&t)
        && !RE_WHAT_WORDS.is_match(&t)
    {
        return None;
    }
    let asked = t.ends_with('?') || RE_QUESTION_START.is_match(&t);
    if !asked {
        return None;
    }
    // A question about the browser's tabs ("which tab is active?", "what tabs
    // are open?", "how many tabs?") is answered from the browser's tab strip —
    // before the window state questions: "which tab is active?" is about a
    // tab, not a window's state.
    if t.contains("tab") {
        let kind = if RE_COUNT_WORDS.is_match(&t) || t.contains("how many") {
            "count"
        } else {
            "what"
        };
        let mut tq = Question {
            kind: kind.into(),
            about: concept_id.into(),
            ..Default::default()
        };
        if tab_question(&mut tq, &t) {
            tq.text = text.trim().to_string();
            return Some(Box::new(tq));
        }
    }
    // "is the terminal maximized?", "which window is active?", "is the file
    // manager on this workspace?": questions about a window's state, the
    // window in front, or the workspace a window is on are answered from the
    // window manager's own records before the generic existence/count
    // questions ("is the terminal running" must not be what "is the terminal
    // maximized" answers).
    if let Some(mut q) = window_question(&t, concept_id) {
        q.text = text.trim().to_string();
        return Some(Box::new(q));
    }
    // "what is open?", "what windows are open?", "list the open windows": the
    // list of open windows from the window manager, not an inventory of every
    // shape recognized on the screen.
    if let Some(mut q) = open_windows_question(&t) {
        q.text = text.trim().to_string();
        return Some(Box::new(q));
    }
    let mut q = Question {
        about: concept_id.into(),
        ..Default::default()
    };
    // A fact about the computer ("which version of kernel this system is
    // using?"): the concept asked for is the fact, wherever the tokenizer put
    // the other words.
    for (re, id) in fact_questions() {
        if re.is_match(&t) && !t.contains("window") {
            return Some(Box::new(Question {
                kind: "fact".into(),
                about: (*id).into(),
                ..Default::default()
            }));
        }
    }
    if RE_DATE_WORDS.is_match(&t)
        && !RE_TIME_ONLY_WORDS.is_match(&t)
        && (!RE_COUNT_WORDS.is_match(&t) || t.contains("date"))
    {
        // "what is the date?", "what day is it today?": the date, not the time.
        q.kind = "date".into();
    } else if RE_TIME_WORDS.is_match(&t) && (!RE_COUNT_WORDS.is_match(&t) || t.contains("time")) {
        q.kind = "time".into();
    } else if RE_COUNT_WORDS.is_match(&t) {
        q.kind = "count".into();
    } else if RE_WHERE_WORDS.is_match(&t) {
        q.kind = "where".into();
    } else if RE_WORKSPACE_WORDS.is_match(&t) {
        q.kind = "workspace".into();
    } else if RE_ASK_COLOR.is_match(&t)
        && (t.contains("background")
            || t.contains("desktop")
            || t.contains("wallpaper")
            || matches!(concept_id, "desktop.wallpaper" | "background" | "desktop"))
    {
        q.kind = "color".into();
    } else if RE_WHAT_WORDS.is_match(&t) {
        q.kind = "what".into();
    } else if RE_EXISTS_WORDS.is_match(&t) {
        q.kind = "exists".into();
    } else {
        q.kind = "what".into();
    }
    // "what time is it", "what's on the screen": the display is not the subject.
    if q.kind == "time" || (q.kind == "what" && matches!(concept_id, "display" | "desktop")) {
        q.about = String::new();
    }
    let _ = concept_name;
    // A question about the browser's tabs ("which tab is active?", "what tabs
    // are open?") is answered from the browser's tab strip.
    if t.contains("tab") && matches!(q.kind.as_str(), "what" | "count" | "exists" | "where") {
        let mut tq = q;
        tab_question(&mut tq, &t);
        return Some(Box::new(tq));
    }
    // What the browser's address bar shows ("what does the address bar show?",
    // "which site am I on?", "what page is open?"): read from the address bar
    // of the browser open now.
    if q.kind == "what" || q.kind == "exists" {
        let words: Vec<String> = t
            .split_whitespace()
            .map(|w| {
                w.trim_matches(|c| matches!(c, '?' | ',' | '.' | '!'))
                    .to_string()
            })
            .collect();
        let has = |want: &[&str]| words.iter().any(|w| want.iter().any(|x| w == x));
        if has(&["address", "url", "site", "website"])
            || (has(&["page"]) && has(&["open", "shown", "showing"]))
        {
            return Some(Box::new(Question {
                kind: "site".into(),
                about: "browser.url-bar".into(),
                text: text.trim().to_string(),
                ..Default::default()
            }));
        }
    }
    Some(Box::new(q))
}

/// `reWhatsOpen` matches a question about which windows are open ("what is
/// open?", "what's open?", "what windows are open?", "which windows are
/// running?", "list the open windows", "what is open on the desktop?").
static RE_WHATS_OPEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:what(?:'s|\s+is|\s+are)?|which|list|name|show me|tell me)\s+(?:the\s+|all\s+)?(?:(?:programs?|apps?|applications?|windows?)\s+)?(?:that\s+are\s+|that\s+is\s+|are\s+|is\s+)?(?:open|opened|running)(?:\s+(?:right\s+now|now|currently|at\s+the\s+moment|on\s+the\s+desktop|on\s+the\s+screen))?(?:\s+(?:windows?|programs?|apps?|applications?))?\s*\??\s*$")
        .expect("static regex")
});

/// `openWindowsQuestion` recognises the general "what is open?" question: the
/// answer is the window manager's list of open windows. A question that names
/// its own subject (tabs, files, a folder, a page) is not this question.
pub fn open_windows_question(t: &str) -> Option<Question> {
    if !RE_WHATS_OPEN.is_match(t) {
        return None;
    }
    for other in [
        "tab",
        "file",
        "folder",
        "directory",
        "page",
        "site",
        "document",
    ] {
        if t.contains(other) {
            return None;
        }
    }
    Some(Question {
        kind: "count".into(),
        about: C_WINDOW.into(),
        ..Default::default()
    })
}

fn under_x11_window(obs: &Observation, r: Rect) -> bool {
    if !obs.has_windows() || r.is_empty() {
        return false;
    }
    for w in x11_windows_of(obs) {
        if !w.app() || w.minimized {
            continue;
        }
        let wr = w.rect();
        if wr.is_empty() {
            continue;
        }
        if wr.intersection(&r).area() * 10 >= r.area() * 6 {
            return true;
        }
    }
    false
}

impl Runner {
    /// `quietSpot` is where a box of the given size sits on the quietest part
    /// of the screen: low entropy (bare desktop, not text or detail) and under
    /// no window the window manager lists. A grid of 24 px cells is costed and
    /// a box-sized window is slid over it; the centre of the screen is the
    /// fallback.
    pub fn quiet_spot(&self, w: i32, h: i32) -> (i32, i32) {
        let Some(obs) = self.s.latest_frame() else {
            return (960 - w / 2, 540 - h / 2);
        };
        const CELL: i32 = 24;
        let cols = (obs.w / CELL).max(1);
        let rows = (obs.h / CELL).max(1);
        let mut cost = vec![0.0f64; (cols * rows) as usize];
        let chrome = browser_chrome_areas(&obs, self.s.graph());
        for cy in 0..rows {
            for cx in 0..cols {
                let rect = Rect {
                    x0: cx * CELL,
                    y0: cy * CELL,
                    x1: obs.w.min((cx + 1) * CELL),
                    y1: obs.h.min((cy + 1) * CELL),
                };
                let mut c = region_entropy(&obs, rect, 4);
                if under_x11_window(&obs, rect) {
                    c += 6.0;
                }
                // The browser's own toolbar and tab strip are no resting place
                // either: an icon there opens the browser's menus and notices
                // on a hover alone.
                for ch in &chrome {
                    if ch.overlaps(&rect) {
                        c += 12.0;
                        break;
                    }
                }
                cost[(cy * cols + cx) as usize] = c;
            }
        }
        let bw = ((w + CELL - 1) / CELL).max(1);
        let bh = ((h + CELL - 1) / CELL).max(1);
        let mut best = 1e9f64;
        let mut bx = (obs.w - w) / 2;
        let mut by = (obs.h - h) / 2;
        let mut cy = 0;
        while cy + bh <= rows {
            let mut cx = 0;
            while cx + bw <= cols {
                let mut sum = 0.0f64;
                for y in cy..cy + bh {
                    for x in cx..cx + bw {
                        sum += cost[(y * cols + x) as usize];
                    }
                }
                // Slightly prefer the middle of the screen among equally quiet
                // places.
                sum +=
                    ((cx + bw / 2 - cols / 2).abs() + (cy + bh / 2 - rows / 2).abs()) as f64 * 0.01;
                if sum < best {
                    best = sum;
                    bx = cx * CELL;
                    by = cy * CELL;
                }
                cx += 1;
            }
            cy += 1;
        }
        (bx.max(0), by.max(0))
    }

    /// `say` reports the answer on the desktop when the actuator can show
    /// messages: large, where the screen is quiet, for long enough to read.
    pub fn say(&mut self, ctx: &Ctx, text: &str) -> String {
        if self.deps.actuator.is_none() || !self.host_actuator {
            return String::new();
        }
        // Go type-asserts the actuator for `Speaker`; only the host actuator
        // shows a message box (a synthetic session's actuator does not).
        let words = text.split_whitespace().count() as i32;
        let seconds = say_duration(words);
        let (w, h) = measure_message(text, SAY_FONT_PX);
        let (x, y) = self.quiet_spot(w, h);
        // Deferred on the space: the box goes up when the whole task is over
        // (the task-end guard in Engine::run), after every observation and
        // text recognition — shown right away, the next clause of the same
        // task observed it and the letter readers read the answer back as
        // screen text.
        self.s.set_pending_say(text.to_string(), seconds, x, y);
        let _ = ctx;
        format!("shown on the desktop for {seconds}s at ({x},{y})")
    }

    /// `answer` finds the answer to a question and reports it.
    pub fn answer(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let Some(q) = res.question.clone() else {
            return Ok(());
        };
        let q = *q;
        self.event(
            "judge",
            &res.concept_id,
            "",
            &format!(
                "a question ({}{}): look for the answer",
                q.kind,
                about_suffix(self, &q.about)
            ),
        );
        #[allow(unused_assignments)]
        let mut text = String::new();
        match q.kind.as_str() {
            "time" => text = self.read_clock(ctx),
            "date" => text = self.read_date(ctx),
            "workspace" => {
                if is_window_concept_id(&q.about) {
                    text = self.workspace_answer(ctx, res, &q);
                } else {
                    text = self.current_workspace_answer(ctx);
                }
            }
            "count" => text = self.count_answer(ctx, res, &q),
            "exists" => text = self.exists_answer(ctx, res, &q),
            "where" => text = self.where_answer(ctx, res, &q),
            "fact" => text = self.fact_answer(ctx, &q),
            "goal" => text = self.goal_answer(&q),
            "memory" => text = self.memory_answer(&q),
            "changes" => text = self.changes_answer(&q),
            "file" => text = self.file_contents_answer(ctx, &q),
            "files" => text = self.files_in_folder_answer(ctx, &q),
            "color" => text = self.color_answer(ctx, &q),
            "show" => text = self.show_answer(ctx, res, &q),
            "winstate" => text = self.window_state_answer(ctx, res, &q),
            "activewindow" => text = self.active_window_answer(ctx, res, &q),
            "saved" => text = self.saved_answer(ctx, res, &q),
            "tabs" => text = self.tabs_answer(ctx, res, &q),
            "site" => text = self.site_answer(ctx),
            _ => text = self.what_answer(ctx, res),
        }
        if text.is_empty() {
            return Err(self.fail(
                ctx,
                &format!(
                    "the question is understood ({}{}) but the concept space knows no way to find the answer yet",
                    q.kind,
                    about_suffix(self, &q.about)
                ),
            ));
        }
        // The exchange itself is kept: "what did I just ask?" has an answer.
        let task_id = self.deps.task_id.clone();
        self.s.memory().remember_element(SemanticElement {
            kind: ELEM_QUESTION.into(),
            key: "last.question".into(),
            text: self.deps.request.clone(),
            importance: 0.4,
            confidence: 0.9,
            source: "user".into(),
            tier: TIER_SHORT.into(),
            task_ids: vec![task_id.clone()],
            ..Default::default()
        });
        self.s.memory().remember_element(SemanticElement {
            kind: ELEM_ANSWER.into(),
            key: "last.answer".into(),
            text: text.clone(),
            importance: 0.5,
            confidence: 0.9,
            source: "engine".into(),
            tier: TIER_SHORT.into(),
            task_ids: vec![task_id],
            ..Default::default()
        });
        let shown = self.say(ctx, &text);
        if !shown.is_empty() {
            text.push_str(&format!(" ({shown})"));
        }
        self.finish(STATUS_COMPLETED, &text)
    }

    /// `factAnswer` reads a fact about the computer: the concept's own edge
    /// says which command prints the value (`uname -r` for the kernel
    /// version); with a terminal open the command is typed at its prompt the
    /// way a person would — the command line and Enter, nothing else — and
    /// what it printed is read off the terminal; the value itself is confirmed
    /// with the same command on this computer, so the answer never depends on
    /// reading the pixels alone.
    pub fn fact_answer(&mut self, ctx: &Ctx, q: &Question) -> String {
        let Some(c) = self.s.graph().get(&q.about) else {
            return String::new();
        };
        // Go type-asserts the (unwrapped) actuator for `Read`: only the host
        // actuator can read a command's output from this computer.
        if !self.host_actuator || (self.deps.actuator.is_none() && self.raw.is_none()) {
            return String::new();
        }
        for e in self.s.graph().out(&q.about, REL_DONE_BY) {
            let cmd = e.meta_string("cmd");
            if cmd.is_empty() {
                continue;
            }
            self.event(
                "act",
                &q.about,
                "",
                &format!("read the value: run `{cmd}` on this computer"),
            );
            self.subtask(3, &format!("Read the {}", c.name), true, None);
            let out = match self.actuator_read(&cmd) {
                Ok(out) => out,
                Err(err) => {
                    self.event("judge", &q.about, "", &format!("the command failed: {err}"));
                    continue;
                }
            };
            let value = out.split_whitespace().collect::<Vec<_>>().join(" ");
            if value.is_empty() {
                continue;
            }
            // A terminal is open: the same command is typed at its prompt, so
            // the person sees the value being read where they work (`uname -r`).
            let mut shown_in = String::new();
            if !self.deps.behind_the_scenes
                && self.deps.actuator.is_some()
                && self.visible_terminal(ctx).is_some()
            {
                self.event(
                    "act",
                    &q.about,
                    "desktop.terminal",
                    &format!("read the value in the terminal: {cmd}"),
                );
                self.subtask(
                    3,
                    &format!("Read the {} (typing {} in the terminal)", c.name, cmd),
                    true,
                    None,
                );
                let what = format!("reading the {}", c.name);
                let (ran, tout, terr) = self.run_visible_plain(ctx, &cmd, &what, None, true);
                if ran && terr.is_none() && terminal_shows_value(&tout, &value) {
                    shown_in = format!(" (typed {cmd} in the terminal and read it there)");
                } else if ran && terr.is_none() {
                    // The command ran in the terminal (the shell's prompt came
                    // back after it); the letter reader is noisy on small
                    // terminal text, and the value is the one this computer
                    // reports for the same command.
                    shown_in = format!(" (typed {cmd} in the terminal)");
                } else if ran {
                    let msg = terr.as_ref().map(|e| e.to_string()).unwrap_or_default();
                    self.event(
                        "judge",
                        &q.about,
                        "desktop.terminal",
                        &format!("the terminal did not show the value: {msg}"),
                    );
                }
            }
            // Remember what was read: reading the same thing later with a
            // different value creates a new revision of the fact (old → new,
            // when, command), so the engine can answer what changed.
            self.s.memory().set_fact_meta(
                &format!("fact:{}", q.about),
                &q.about,
                Value::String(value.clone()),
                0.95,
                "command",
                Duration::ZERO,
                RevisionMeta {
                    cause: "observed".into(),
                    source: "command".into(),
                    confidence: 0.95,
                    reason: format!("read by `{cmd}`"),
                    ..Default::default()
                },
            );
            self.event("met", &q.about, "", &format!("the {} is {}", c.name, value));
            if !shown_in.is_empty() {
                return format!("The {} is {}{}.", c.name, value, shown_in);
            }
            return format!("The {} is {}.", c.name, value);
        }
        String::new()
    }

    /// Runs a command on this computer and reads what it printed (Go's host
    /// actuator `Read`): only the host actuator can read (a synthetic
    /// session's actuator has no host to read from).
    fn actuator_read(&self, cmd: &str) -> Result<String, String> {
        if !self.host_actuator {
            return Err("no host to read from".into());
        }
        match std::process::Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .env("DISPLAY", th_config::display())
            .output()
        {
            Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).into_owned()),
            Ok(o) => Err(format!(
                "{}: exit status {}",
                o.status,
                String::from_utf8_lossy(&o.stderr).trim()
            )),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// `terminalShowsValue` reports whether the text read off the terminal is the
/// value: its first word (the version "7.0.0-56-generic", the host name) — or
/// a close reading of it that shares its digits and letters — is on screen.
pub fn terminal_shows_value(shown: &str, value: &str) -> bool {
    if shown.trim().is_empty() || value.trim().is_empty() {
        return false;
    }
    let first = value.split_whitespace().next().unwrap_or("");
    let c = compact_for_match(shown);
    if c.contains(&compact_for_match(first)) {
        return true;
    }
    // The letter reader can misread a letter; the digits of a version are
    // what identify it ("7.0.0" in "7.0.0-56-generic").
    let digits: String = first.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 3 && c.contains(&digits) {
        return true;
    }
    false
}

fn about_suffix(r: &Runner, id: &str) -> String {
    if id.is_empty() {
        return String::new();
    }
    if let Some(c) = r.s.graph().get(id) {
        return format!(" about the {}", c.name);
    }
    format!(" about {id}")
}

/// Reads the time out of an area of the frame: labels inside it (the clock's
/// own lines), the lower ones first; else the lower half of the area itself.
fn clock_read_in(r: &Runner, obs: &Arc<Observation>, area: Rect) -> String {
    let area = area.clamp(obs.w, obs.h);
    if area.is_empty() {
        return String::new();
    }
    let px = Pixels::new(obs.clone(), "qa");
    let words = r.s.words();
    // Labels inside the area (the clock's own lines), the lower ones first:
    // the time is below the date.
    let mut labels: Vec<Arc<Evidence>> = obs
        .evidence("desktop.label")
        .into_iter()
        .filter(|l| area.pad(2).contains_rect(&l.rect))
        .collect();
    labels.sort_by(|a, b| b.rect.y0.cmp(&a.rect.y0));
    for l in &labels {
        let t = l.detail_string("text");
        if !t.is_empty() {
            let m = clock_value(&t);
            if !m.is_empty() {
                return m;
            }
        }
        let (t, _) = read_text(&px, l.rect, Some(words.as_ref()));
        if !t.is_empty() {
            let m = clock_value(&t);
            if !m.is_empty() {
                return m;
            }
        }
    }
    // No label was found: read the lower half of the area itself.
    let (t, _) = read_text(
        &px,
        Rect {
            x0: area.x0,
            y0: area.y0 + area.h() / 2,
            x1: area.x1,
            y1: area.y1,
        },
        Some(words.as_ref()),
    );
    if !t.is_empty() {
        clock_value(&t)
    } else {
        String::new()
    }
}

impl Runner {
    /// `readClock` answers what the clock shows with the geometric letter
    /// reader: the panel clock's time line (the lower line of its area), else
    /// the clock popup's large digits (the clock is clicked open for that),
    /// else the system time (said to be so).
    pub fn read_clock(&mut self, ctx: &Ctx) -> String {
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        // The clock's own prober (the panel item whose text reads a time) is
        // run here: on a frame that did not change the concepts are kept and
        // their probers are not run again, so the clock evidence may not be
        // there yet.
        let _ = self.s.ensure_evidence(ctx, &obs, "de.panel-clock", 0);
        for e in obs.evidence("de.panel-clock") {
            let v = clock_read_in(self, &obs, e.rect);
            if !v.is_empty() {
                return format!("The panel clock shows {v}.");
            }
        }
        // The clock popup shows the time in large digits: open it and read
        // again — unless it is open already (clicking the clock again would
        // close it, and a calendar popup shows the date, not the time).
        let mut popup_open = false;
        for w in x11_windows_of(&obs) {
            if !w.app() && clock_popup_window(&w) {
                popup_open = true;
            }
        }
        for clk in obs.evidence("de.panel-clock") {
            if popup_open {
                break;
            }
            let (cx, cy) = clk.rect.center();
            self.event(
                "act",
                "de.panel-clock",
                "",
                &format!("open the clock popup at ({cx},{cy}) to read the time"),
            );
            let _ = self.act_click(ctx, cx, cy);
            sleep_ctx(ctx, Duration::from_millis(900));
            if let Some(again) = self.observe(ctx, true) {
                let v = clock_read_in(
                    self,
                    &again,
                    Rect {
                        x0: cx - 500,
                        y0: cy - 20,
                        x1: cx + 500,
                        y1: cy + 700,
                    },
                );
                if !v.is_empty() {
                    let _ = self.act_tap_key(ctx, "esc", None); // close the popup
                    sleep_ctx(ctx, Duration::from_millis(300));
                    return format!("The clock shows {v} (read from its popup).");
                }
                let _ = self.act_tap_key(ctx, "esc", None);
            }
            break;
        }
        format!(
            "The clock on the panel could not be read; the system time is {}.",
            chrono::Local::now().format("%H:%M:%S %Z (%a, %d %b %Y)")
        )
    }

    /// `readDate` answers what the date is: the panel clock's date line
    /// (Xfce's clock shows the date above the time), else the clock popup's
    /// heading ("Thursday 31 December 2026") when it is open, else the system
    /// date (said to be so).
    pub fn read_date(&mut self, ctx: &Ctx) -> String {
        let now = chrono::Local::now();
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        // The clock's own prober is run here (see readClock): the clock's
        // evidence may not be in the frame's kept concepts yet.
        let _ = self.s.ensure_evidence(ctx, &obs, "de.panel-clock", 0);
        let px = Pixels::new(obs.clone(), "qa");
        let words = self.s.words();
        let is_date = |t: &str| !date_line_value(&t.to_lowercase()).is_empty();
        // The panel clock's labels: the upper line is the date (the time is
        // below).
        let mut labels: Vec<Arc<Evidence>> = Vec::new();
        for clk in obs.evidence("de.panel-clock") {
            for l in obs.evidence("desktop.label") {
                if clk.rect.pad(2).contains_rect(&l.rect) {
                    labels.push(l);
                }
            }
        }
        labels.sort_by(|a, b| a.rect.y0.cmp(&b.rect.y0));
        for l in &labels {
            let t = l.detail_string("text");
            if !t.is_empty() && is_date(&t) {
                return format!(
                    "The panel clock shows the date {}.",
                    date_line_value(&t.to_lowercase())
                );
            }
            let (t, _) = read_text(&px, l.rect, Some(words.as_ref()));
            if !t.is_empty() && is_date(&t) {
                return format!(
                    "The panel clock shows the date {}.",
                    date_line_value(&t.to_lowercase())
                );
            }
        }
        // No label was read as a date: read the upper line (the date sits
        // above the time in a two-line panel clock) of the clock's own area.
        for clk in obs.evidence("de.panel-clock") {
            let area = clk.rect.clamp(obs.w, obs.h);
            if area.is_empty() {
                continue;
            }
            let (t, _) = read_text(
                &px,
                Rect {
                    x0: area.x0,
                    y0: area.y0,
                    x1: area.x1,
                    y1: area.y0 + area.h() / 2,
                },
                Some(words.as_ref()),
            );
            if !t.is_empty() && is_date(&t) {
                return format!(
                    "The panel clock shows the date {}.",
                    date_line_value(&t.to_lowercase())
                );
            }
        }
        // The clock popup, when open, heads with the date in words.
        for w in x11_windows_of(&obs) {
            if w.app() || !clock_popup_window(&w) {
                continue;
            }
            for l in obs.evidence("desktop.label") {
                if !w.rect().pad(4).contains_rect(&l.rect) {
                    continue;
                }
                let mut t = l.detail_string("text");
                if t.is_empty() {
                    let (r, _) = read_text(&px, l.rect, Some(words.as_ref()));
                    t = r;
                }
                let v = date_in_words(&t);
                if !v.is_empty() {
                    return format!("The clock shows {v} (read from its calendar popup).");
                }
            }
        }
        format!(
            "The date on the panel clock could not be read; the system date is {}.",
            now.format("%A, %-d %B %Y")
        )
    }
}

/// `dateLineValue` reads a clock's date line ("2026-12-31", "31 Dec 2026",
/// "12/31/2026") as a date in words; "" when it is not a date.
pub fn date_line_value(low: &str) -> String {
    static RE_ISO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(\d{4})-(\d{1,2})-(\d{1,2})\b").expect("static regex"));
    static RE_DMY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(\d{1,2})\s+(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\s+(\d{4})\b")
            .expect("static regex")
    });
    static RE_MDY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(\d{1,2})/(\d{1,2})/(\d{4})\b").expect("static regex"));

    let trimmed = low.trim();
    let trimmed = trimmed.strip_prefix("date ").unwrap_or(trimmed).trim();
    // The letter reader takes a zero in the panel's small date text for two
    // strokes "()" ("2()26-12-31"): a misread zero is still a zero in a date.
    let low = normalize_clock_text(trimmed);
    if let Some(m) = RE_ISO.captures(&low) {
        // Go's `time.Parse("2006-01-02", ...)` needs two-digit month and day.
        if m[2].len() == 2
            && m[3].len() == 2
            && let Ok(d) = chrono::NaiveDate::parse_from_str(
                &format!("{}-{}-{}", &m[1], &m[2], &m[3]),
                "%Y-%m-%d",
            )
        {
            return d.format("%a, %-d %b %Y").to_string();
        }
    }
    if let Some(m) = RE_DMY.captures(&low) {
        let mon = capitalize_first(&m[2]);
        if let Ok(d) =
            chrono::NaiveDate::parse_from_str(&format!("{} {} {}", &m[1], mon, &m[3]), "%d %b %Y")
        {
            return d.format("%a, %-d %b %Y").to_string();
        }
    }
    if let Some(m) = RE_MDY.captures(&low)
        && let Ok(d) =
            chrono::NaiveDate::parse_from_str(&format!("{}/{}/{}", &m[1], &m[2], &m[3]), "%m/%d/%Y")
    {
        return d.format("%a, %-d %b %Y").to_string();
    }
    String::new()
}

/// `capitalizeFirst` upper-cases the first letter of a text.
fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

/// `dateInWords` reads a date written in words ("Thursday 31 December 2026",
/// "Dec 31, 2026"); "" when the text holds no date.
pub fn date_in_words(text: &str) -> String {
    static RE_LONG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b((?:mon|tues|wednes|thurs|fri|satur|sun)day)?\s*(\d{1,2})\s+(january|february|march|april|may|june|july|august|september|october|november|december)\s+(\d{4})\b")
            .expect("static regex")
    });
    static RE_SHORT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\s+(\d{1,2}),?\s+(\d{4})\b")
            .expect("static regex")
    });
    let low = text.to_lowercase();
    if let Some(m) = RE_LONG.captures(&low) {
        let s = format!(
            "{} {} {} {}",
            m.get(1).map(|x| x.as_str()).unwrap_or(""),
            &m[2],
            &m[3],
            &m[4]
        );
        return capitalize_first(s.trim());
    }
    if let Some(m) = RE_SHORT.captures(&low) {
        return format!("{} {} {}", &m[2], &m[1], &m[3]).trim().to_string();
    }
    String::new()
}

impl Runner {
    /// `currentWorkspaceAnswer` says which workspace (virtual desktop) is
    /// shown: the window manager's current desktop, else the switcher's
    /// shaded cell.
    pub fn current_workspace_answer(&mut self, ctx: &Ctx) -> String {
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        let (mut cur, mut n) = x11_desktops(&obs);
        if cur < 0 || n <= 0 {
            let (cells, cc) = pager_cells(&obs);
            if !cells.is_empty() {
                cur = cc;
                n = cells.len() as i32;
            }
        }
        if cur < 0 || n <= 0 {
            return "There is only one workspace.".to_string();
        }
        // What is on it: the windows the window manager lists on this desktop.
        let mut titles: Vec<String> = Vec::new();
        for w in x11_windows_of(&obs) {
            if w.app() && !w.minimized {
                titles.push(w.title.trim().to_string());
            }
        }
        let mut msg = format!("You are on workspace {} of {}", cur + 1, n);
        if titles.is_empty() {
            msg += " (no windows on it).";
        } else {
            msg += &format!(" ({}).", titles.join(", "));
        }
        msg
    }

    /// `countAnswer` counts what the question is about: windows (the window
    /// manager's, visible and minimized), a program's windows, or the
    /// instances of a concept recognized on screen.
    pub fn count_answer(&mut self, ctx: &Ctx, res: &Resolution, q: &Question) -> String {
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        let mut about = q.about.clone();
        if about.is_empty() && (res.concept_id == C_WINDOW || res.concept_id == "program") {
            about = res.concept_id.clone();
        }
        if about == C_WINDOW || about == "program" || about.is_empty() {
            let mut visible: Vec<String> = Vec::new();
            let mut minimized: Vec<String> = Vec::new();
            for w in x11_windows_of(&obs) {
                if !w.app() || w.title.is_empty() {
                    continue;
                }
                if w.minimized {
                    minimized.push(program_title(&w.title));
                } else {
                    visible.push(program_title(&w.title));
                }
            }
            let n = visible.len() + minimized.len();
            if n == 0 {
                return "No window is open.".to_string();
            }
            if minimized.is_empty() {
                return format!("{n} window(s) are open: {}.", visible.join(", "));
            }
            if visible.is_empty() {
                return format!(
                    "{n} window(s) are open, all minimized: {}.",
                    minimized.join(", ")
                );
            }
            return format!(
                "{n} window(s) are open: {}; minimized: {}.",
                visible.join(", "),
                minimized.join(", ")
            );
        }
        let cid = about.clone();
        if self.s.graph().is_a(&cid, "program") {
            let mut visible: Vec<String> = Vec::new();
            let mut minimized: Vec<String> = Vec::new();
            for w in self.x11_program_windows(&obs, &cid) {
                if w.minimized {
                    minimized.push(w.title.clone());
                } else {
                    visible.push(w.title.clone());
                }
            }
            let mut name = res.concept_name.clone();
            if let Some(c) = self.s.graph().get(&cid) {
                name = c.name.clone();
            }
            let n = visible.len() + minimized.len();
            if n == 0 {
                return format!("No {name} window is open.");
            }
            return format!(
                "{n} {name} window(s) are open ({} minimized).",
                minimized.len()
            );
        }
        // Anything else: what is recognized of it on screen.
        let mut n = 0;
        for inst in self.s.new_evaluator(&obs).evaluate(ctx, &cid, 24) {
            if inst.identified {
                n += 1;
            }
        }
        format!("{n} {}(s) recognized on screen.", res.concept_name)
    }

    /// `existsAnswer` says whether the thing is there: a window or a program
    /// (also when minimized, also when merely installed).
    pub fn exists_answer(&mut self, ctx: &Ctx, res: &Resolution, q: &Question) -> String {
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        let mut about = q.about.clone();
        if about.is_empty() || about == "program" {
            about = res.concept_id.clone();
        }
        if about == C_WINDOW || about == "desktop" || about == "display" || about.is_empty() {
            let mut titles: Vec<String> = Vec::new();
            for w in x11_windows_of(&obs) {
                if w.app() && !w.title.is_empty() {
                    titles.push(program_title(&w.title));
                }
            }
            if titles.is_empty() {
                return "No. No window is open.".to_string();
            }
            return format!("Yes. Open: {}.", titles.join(", "));
        }
        if self.s.graph().is_a(&about, "program") {
            let ws = self.x11_program_windows(&obs, &about);
            if !ws.is_empty() {
                let min = ws.iter().filter(|w| w.minimized).count();
                if min == ws.len() {
                    return format!(
                        "Yes. The {} is running, minimized ({min} window).",
                        res.concept_name
                    );
                }
                return format!(
                    "Yes. The {} is running ({} window(s), {min} minimized).",
                    res.concept_name,
                    ws.len()
                );
            }
            let probe = Resolution {
                concept_id: about.clone(),
                concept_name: res.concept_name.clone(),
                action_id: "act.open".into(),
                action_name: String::new(),
                act_on: about.clone(),
                ..Default::default()
            };
            let cmds = self.commands_for(
                &probe,
                &Plan {
                    command: true,
                    ..Default::default()
                },
            );
            if !cmds.is_empty() {
                // Not on this workspace — but running on another one: the
                // window manager lists every window with its desktop.
                let (cur, _) = x11_desktops(&obs);
                let desks = self.windows_on_other_desktops(&about, cur);
                if !desks.is_empty() {
                    let where_ = if desks.len() == 1 {
                        format!("workspace {}", desks[0] + 1)
                    } else {
                        "another workspace".to_string()
                    };
                    return format!(
                        "No. The {} is running on {where_}, not on this one (workspace {}).",
                        res.concept_name,
                        cur + 1
                    );
                }
                return format!("No. The {} is installed but not running.", res.concept_name);
            }
            return format!("No {} is running.", res.concept_name);
        }
        for inst in self.s.new_evaluator(&obs).evaluate(ctx, &about, 8) {
            if inst.identified {
                return format!(
                    "Yes. The {} is on screen at ({},{})–({},{}).",
                    res.concept_name, inst.rect.x0, inst.rect.y0, inst.rect.x1, inst.rect.y1
                );
            }
        }
        format!("No {} is on screen.", res.concept_name)
    }

    /// `windowsOnOtherDesktops` lists the desktops (0-based) the program's
    /// windows are on, as `wmctrl -lx` lists them — the window manager's
    /// client list covers every workspace, the observation's only the current
    /// one.
    pub fn windows_on_other_desktops(&self, pid: &str, current: i32) -> Vec<i32> {
        if pid.is_empty() {
            return Vec::new();
        }
        let out = match self.actuator_read("wmctrl -lx 2>/dev/null") {
            Ok(out) => out,
            Err(_) => return Vec::new(),
        };
        let mut desks: Vec<i32> = Vec::new();
        for line in out.split('\n') {
            let fs: Vec<&str> = line.split_whitespace().collect();
            if fs.len() < 4 {
                continue;
            }
            let Ok(d) = fs[1].parse::<i32>() else {
                continue;
            };
            if d < 0 || d == current {
                continue;
            }
            let cls = fs[2];
            let mut w = X11Window {
                title: fs[4..].join(" "),
                ..Default::default()
            };
            if let Some(i) = cls.find('.') {
                w.class = cls[i + 1..].to_string();
                w.instance = cls[..i].to_string();
            } else {
                w.class = cls.to_string();
            }
            if !self.window_names_program(&w, pid) {
                continue;
            }
            if !desks.contains(&d) {
                desks.push(d);
            }
        }
        desks
    }

    /// `whereAnswer` says where the thing is on screen, in pixels and in words.
    pub fn where_answer(&mut self, ctx: &Ctx, res: &Resolution, q: &Question) -> String {
        let mut cid = q.about.clone();
        if cid.is_empty() {
            cid = res.concept_id.clone();
        }
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        let mut best: Option<Arc<Instance>> = None;
        for inst in self.s.new_evaluator(&obs).evaluate(ctx, &cid, 8) {
            if inst.identified && best.as_ref().is_none_or(|b| inst.posterior > b.posterior) {
                best = Some(inst);
            }
        }
        let Some(best) = best else {
            return format!("The {} is not on screen.", res.concept_name);
        };
        let screen = obs_rect_size(self);
        let mut parts: Vec<&str> = Vec::new();
        for side in ["left", "right", "top", "bottom"] {
            if in_screen_region(best.rect, side, screen) {
                parts.push(match side {
                    "left" => "left half",
                    "right" => "right half",
                    "top" => "upper half",
                    _ => "lower half",
                });
            }
        }
        format!(
            "The {} is at ({},{})–({},{}), {}.",
            res.concept_name,
            best.rect.x0,
            best.rect.y0,
            best.rect.x1,
            best.rect.y1,
            parts.join(", ")
        )
    }
}

/// A window state flag the window manager keeps for a window.
static RE_SAVED_Q: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(saved|unsaved|modified)\b").expect("static regex"));
static RE_WIN_STATE_Q: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(maximi[sz]ed|minimi[sz]ed|fullscreen|full[- ]screen|tiled|shaded|rolled up|snapped|hidden|visible|shown|active|focused)\b")
        .expect("static regex")
});
/// "which window is active?", "what is the active window?", "which window is
/// in front?".
static RE_WIN_ACTIVE_Q: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bactive\s+(?:window|app|application|program)\b|\b(?:window|app|application|program)\s+(?:is\s+)?(?:in\s+front|on\s+top)\b|\b(?:which|what)\s+(?:window|app|application|program)\b[^?]*\b(?:active|focus(?:ed)?|in\s+front|on\s+top)\b")
        .expect("static regex")
});
static RE_WORKSPACE_Q: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bworkspace\b|\bvirtual\s+desktop\b").expect("static regex"));
static RE_WS_NUMBER_Q: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)workspace\s+(\d+)").expect("static regex"));

/// `savedQuestion` recognises "is the file saved?" / "does the file have
/// unsaved changes?" / "is the document modified?" — a question about the
/// editor's modified marker, whatever concept the other words resolve to.
pub fn saved_question(t: &str, concept_id: &str) -> Option<Question> {
    if !RE_SAVED_Q.is_match(t) {
        return None;
    }
    if !(t.ends_with('?') || RE_QUESTION_START.is_match(t)) {
        return None;
    }
    // "what was saved?" / "what did you save?" is a memory question
    if t.contains("what") || t.contains("which") || t.contains("did you") || t.contains("do you") {
        return None;
    }
    Some(Question {
        kind: "saved".into(),
        about: concept_id.into(),
        ..Default::default()
    })
}

/// `windowQuestion` reads the questions that are about a window's state, the
/// window in front, or the workspace a window is on.
pub fn window_question(t: &str, concept_id: &str) -> Option<Question> {
    if let Some(q) = saved_question(t, concept_id) {
        return Some(q);
    }
    if !is_window_concept_id(concept_id) {
        return None;
    }
    if RE_WORKSPACE_Q.is_match(t) {
        let mut q = Question {
            kind: "workspace".into(),
            about: concept_id.into(),
            ..Default::default()
        };
        q.query = if t.contains("which workspace") || t.contains("what workspace") {
            "which".into()
        } else if t.contains("this workspace") || t.contains("current workspace") {
            "this".into()
        } else if let Some(m) = RE_WS_NUMBER_Q.captures(t) {
            format!("number:{}", &m[1])
        } else {
            "this".into()
        };
        return Some(q);
    }
    if RE_WIN_ACTIVE_Q.is_match(t) {
        return Some(Question {
            kind: "activewindow".into(),
            about: concept_id.into(),
            ..Default::default()
        });
    }
    if let Some(m) = RE_WIN_STATE_Q.captures(t) {
        return Some(Question {
            kind: "winstate".into(),
            about: concept_id.into(),
            query: m[1].to_lowercase(),
            ..Default::default()
        });
    }
    None
}

/// `isWindowConceptID` reports whether a resolved concept is a window (a
/// program or the window itself), not the desktop, display or a workspace.
pub fn is_window_concept_id(id: &str) -> bool {
    !matches!(
        id,
        "" | "display" | "desktop" | "workspace" | "background" | "desktop.wallpaper"
    )
}

/// `activeAppWindow` is the application window the window manager reports as
/// active (focused) on screen, if any.
pub fn active_app_window(obs: &Observation) -> Option<X11Window> {
    for w in x11_windows_of(obs) {
        if w.app() && w.active && !w.minimized && w.width > 0 && w.height > 0 {
            return Some(w);
        }
    }
    None
}

impl Runner {
    /// `isTiledWindow` reports whether a window fills one half of the work area
    /// beside the screen's middle (a left or right half, not maximized).
    pub fn is_tiled_window(&self, obs: &Observation, w: &X11Window) -> bool {
        if w.maximized || w.fullscreen || w.minimized || w.shaded {
            return false;
        }
        let work = desktop_work_area(obs);
        if work.is_empty() || work.w() <= 0 {
            return false;
        }
        let rw = w.rect();
        let half = work.w() / 2;
        if (rw.w() - half).abs() > 40 {
            return false;
        }
        (rw.x0 - work.x0).abs() <= 40 || (rw.x1 - work.x1).abs() <= 40
    }

    /// `windowProgramName` names the program a window belongs to: the program
    /// concept whose window it is, else the window's class.
    pub fn window_program_name(&self, w: &X11Window) -> String {
        for c in self.s.graph().concepts() {
            if c.id == "program" || !self.s.graph().is_a(&c.id, "program") {
                continue;
            }
            if self.window_names_program(w, &c.id) {
                return c.name.clone();
            }
        }
        if !w.class.is_empty() {
            return w.class.clone();
        }
        w.title.clone()
    }

    /// `windowStateAnswer` answers "is the terminal maximized?" (and minimized,
    /// fullscreen, tiled, shaded, visible, active) from what the window manager
    /// reports about the program's window: its state flags (\\_NET_WM_STATE)
    /// and its frame — the being-open of the program is not the state asked
    /// about.
    pub fn window_state_answer(&mut self, ctx: &Ctx, res: &Resolution, q: &Question) -> String {
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        let mut about = q.about.clone();
        if about.is_empty() {
            about = res.concept_id.clone();
        }
        let mut name = res.concept_name.clone();
        if let Some(c) = self.s.graph().get(&about)
            && !c.name.is_empty()
        {
            name = c.name.clone();
        }
        let mut wins: Vec<X11Window> = Vec::new();
        if about == C_WINDOW || about == "desktop.window" || about == "program" {
            if let Some(w) = active_app_window(&obs) {
                wins.push(w);
            }
        } else {
            wins = self.x11_program_windows(&obs, &about);
        }
        let state = q.query.clone();
        if wins.is_empty() {
            return format!("No. No {name} window is open.");
        }
        let mut yes = false;
        for w in &wins {
            match state.as_str() {
                "maximized" | "maximised" => yes = yes || w.maximized,
                "fullscreen" | "full-screen" => yes = yes || w.fullscreen,
                "minimized" | "minimised" => yes = yes || w.minimized,
                "shaded" | "rolled up" => yes = yes || w.shaded,
                "hidden" => yes = yes || w.minimized || w.shaded,
                "visible" | "shown" => yes = yes || (!w.minimized && !w.shaded),
                "active" | "focused" => yes = yes || w.active,
                "tiled" | "snapped" => yes = yes || self.is_tiled_window(&obs, w),
                _ => {}
            }
        }
        let w = &wins[0];
        let where_ = format!("{}x{} at {},{}", w.width, w.height, w.x, w.y);
        let mut note = "";
        if w.minimized {
            note = "; its window is minimized";
        } else if w.shaded {
            note = "; its window is rolled up";
        }
        if state == "minimized" || state == "minimised" {
            if yes {
                return format!("Yes. The {name} is minimized ({where_}).");
            }
            return format!("No. The {name} is not minimized ({where_}).");
        }
        if yes {
            if state == "tiled" || state == "snapped" {
                let (cx, _) = w.rect().center();
                let side = if cx >= obs.w / 2 { "right" } else { "left" };
                return format!("Yes. The {name} is tiled to the {side} half ({where_}{note}).");
            }
            return format!("Yes. The {name} is {state} ({where_}{note}).");
        }
        format!("No. The {name} is not {state} ({where_}{note}).")
    }

    /// `activeWindowAnswer` answers "which window is active?": the window the
    /// window manager reports as focused, by its program and title; with no
    /// window in front it says so (the desktop has focus).
    pub fn active_window_answer(&mut self, ctx: &Ctx, res: &Resolution, q: &Question) -> String {
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        let Some(w) = active_app_window(&obs) else {
            let mut n = 0;
            for x in x11_windows_of(&obs) {
                if x.app() && x.width > 0 && x.height > 0 {
                    n += 1;
                }
            }
            if n == 0 {
                return "No window is active — no window is open.".to_string();
            }
            return "No window is active — the desktop has focus (every window is minimized or behind it)."
                .to_string();
        };
        let name = self.window_program_name(&w);
        let where_ = format!("{}x{} at {},{}", w.width, w.height, w.x, w.y);
        if !q.about.is_empty()
            && q.about != C_WINDOW
            && q.about != "desktop.window"
            && q.about != "program"
        {
            let mut want = res.concept_name.clone();
            if let Some(c) = self.s.graph().get(&q.about)
                && !c.name.is_empty()
            {
                want = c.name.clone();
            }
            if self.window_names_program(&w, &q.about) {
                return format!(
                    "Yes. The {want} is the active window ({:?}, {where_}).",
                    w.title
                );
            }
            return format!(
                "No. The active window is the {name} ({:?}), not the {want}.",
                w.title
            );
        }
        format!("The active window is the {name}: {:?} ({where_}).", w.title)
    }

    /// `workspaceAnswer` answers "is the file manager on this workspace?" and
    /// "which workspace is the file manager on?" from the window manager's own
    /// records: the current desktop (\\_NET_CURRENT_DESKTOP) and the workspace
    /// of every window (\\_NET_WM_DESKTOP) — a window on another workspace is
    /// unmapped, so the on-screen snapshot alone cannot tell where it is.
    pub fn workspace_answer(&mut self, ctx: &Ctx, res: &Resolution, q: &Question) -> String {
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        let (cur, n) = x11_desktops(&obs);
        let mut about = q.about.clone();
        if about.is_empty() {
            about = res.concept_id.clone();
        }
        let mut name = res.concept_name.clone();
        if let Some(c) = self.s.graph().get(&about)
            && !c.name.is_empty()
        {
            name = c.name.clone();
        }
        struct WsWindow {
            desktop: i32,
            #[allow(dead_code)]
            minimized: bool,
        }
        let mut wins: Vec<WsWindow> = Vec::new();
        let mut seen: HashMap<u32, bool> = HashMap::new();
        let all = about.is_empty()
            || about == C_WINDOW
            || about == "desktop.window"
            || about == "program";
        for w in x11_windows_of(&obs) {
            if !w.app() || seen.get(&w.id).copied().unwrap_or(false) {
                continue;
            }
            if !all && !self.window_names_program(&w, &about) {
                continue;
            }
            wins.push(WsWindow {
                desktop: w.desktop,
                minimized: w.minimized,
            });
            seen.insert(w.id, true);
        }
        // Windows on other workspaces are unmapped and absent from the snapshot:
        // the window manager's client list knows the workspace of each.
        for c in x11_window_desktops_fn(&th_config::display()) {
            if seen.get(&c.id).copied().unwrap_or(false) {
                continue;
            }
            if !all {
                let w = X11Window {
                    class: c.class.clone(),
                    instance: c.instance.clone(),
                    title: c.title.clone(),
                    ..Default::default()
                };
                if !self.window_names_program(&w, &about) {
                    continue;
                }
            }
            wins.push(WsWindow {
                desktop: c.desktop,
                minimized: false,
            });
            seen.insert(c.id, true);
        }
        if wins.is_empty() {
            return format!("No. No {name} window is open.");
        }
        let ws_name = |d: i32| -> String {
            if d < 0 {
                return "on every workspace".to_string();
            }
            if n > 0 {
                return format!("workspace {} of {}", d + 1, n);
            }
            format!("workspace {}", d + 1)
        };
        let mut on_cur = 0;
        for w in &wins {
            if w.desktop == cur || w.desktop == -1 {
                on_cur += 1;
            }
        }
        if let Some(rest) = q.query.strip_prefix("number:") {
            let mut want: i32 = rest.trim().parse().unwrap_or(0);
            if want < 1 {
                want = 1;
            }
            for w in &wins {
                if w.desktop == want - 1 || w.desktop == -1 {
                    return format!("Yes. The {name} is on {}.", ws_name(w.desktop));
                }
            }
            return format!("No. The {name} is on {}.", ws_name(wins[0].desktop));
        }
        if q.query == "which" {
            return format!("The {name} is on {}.", ws_name(wins[0].desktop));
        }
        if cur >= 0 && n > 0 {
            if on_cur > 0 {
                return format!("Yes. The {name} is on this workspace ({}).", ws_name(cur));
            }
            return format!(
                "No. The {name} is on {} — this is {}.",
                ws_name(wins[0].desktop),
                ws_name(cur)
            );
        }
        if on_cur > 0 {
            return format!("Yes. The {name} is on this workspace.");
        }
        format!("No. The {name} is on {}.", ws_name(wins[0].desktop))
    }

    /// `whatAnswer` lists what is on screen: the concepts recognized, with
    /// counts (and the window manager's windows when the question is about
    /// them).
    pub fn what_answer(&mut self, ctx: &Ctx, res: &Resolution) -> String {
        // A question about a named thing ("what does the calculator show?",
        // "what does the file say?") is answered about that thing, not with an
        // inventory of everything on the screen.
        if let Some(q) = &res.question
            && !q.about.is_empty()
        {
            let text = self.thing_value_answer(ctx, &q.about);
            if !text.is_empty() {
                return text;
            }
        }
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        let mut counts: HashMap<String, i32> = HashMap::new();
        for inst in &self.seen {
            if inst.identified {
                *counts.entry(inst.concept_name.clone()).or_insert(0) += 1;
            }
        }
        if counts.is_empty() {
            counts = HashMap::new();
            for e in obs.all_evidence() {
                if let Some(c) = self.s.graph().get(&e.concept_id)
                    && !c.hidden
                {
                    *counts.entry(c.name.clone()).or_insert(0) += 1;
                }
            }
        }
        if res.concept_id == C_WINDOW {
            let q = Question {
                kind: "count".into(),
                about: C_WINDOW.into(),
                ..Default::default()
            };
            return self.count_answer(ctx, res, &q);
        }
        if counts.is_empty() {
            return "Nothing is recognized on the screen.".to_string();
        }
        let mut names: Vec<String> = counts.keys().cloned().collect();
        names.sort();
        let parts: Vec<String> = names
            .iter()
            .map(|n| format!("{n} ×{}", counts[n]))
            .collect();
        format!("On screen: {}.", parts.join(", "))
    }

    /// `filesInFolderAnswer` lists what a folder holds: the folder the question
    /// names (a path), else the folder the file manager shows ("this folder"),
    /// the terminal's folder, or home.
    pub fn files_in_folder_answer(&mut self, ctx: &Ctx, q: &Question) -> String {
        let mut dir = q.query.trim().to_string();
        if !dir.is_empty() {
            dir = expand_path(&dir);
        } else {
            if let Some(fm) = self.file_manager_window(ctx) {
                dir = self.fm_current_folder(ctx, &fm);
            }
            if dir.is_empty() {
                if let Some(f) = self.s.memory().get_fact("fm.folder")
                    && let Some(p) = f.value.as_str()
                {
                    dir = p.to_string();
                }
            }
            if dir.is_empty() {
                if let Some(f) = self.s.memory().get_fact("terminal.cwd")
                    && let Some(p) = f.value.as_str()
                {
                    dir = p.to_string();
                }
            }
            if dir.is_empty() {
                dir = home_dir();
            }
        }
        let dir = th_config::clean_path(&dir);
        if !std::fs::metadata(&dir).map(|m| m.is_dir()).unwrap_or(false) {
            return format!("The folder {dir} is not there.");
        }
        let names = dir_names(&dir);
        if names.is_empty() {
            return format!("The folder {dir} is empty.");
        }
        self.event(
            "met",
            "folder",
            "",
            &format!("listed {dir}: {}", names.join(", ")),
        );
        format!(
            "The folder {dir} holds {} entries: {}.",
            names.len(),
            names.join(", ")
        )
    }

    /// `fileContentsAnswer` reads a file and reports what it holds.
    pub fn file_contents_answer(&mut self, ctx: &Ctx, q: &Question) -> String {
        let mut path = q.query.trim().to_string();
        if !path.is_empty() {
            path = self.resolve_file_query_path(&path);
        }
        if path.is_empty() {
            // "what does the file say?": the file opened or named last.
            path = self.recent_file_path();
        }
        if path.is_empty() {
            // "what is in the archive?": the newest archive in Downloads, what
            // this session (or the last download) put there. Only when the
            // question names an archive or a download: "what does the file
            // say?" with no file open is not about an archive some earlier
            // task downloaded (BUG 15: it dumped a stale .deb's bytes from
            // Downloads).
            let t = format!("{} {}", q.text, self.deps.request).to_lowercase();
            if t.contains("archive") || t.contains("download") {
                let a = newest_archive_in_downloads();
                if !a.is_empty() {
                    path = a;
                }
            }
        }
        let _ = ctx;
        if path.is_empty() {
            return "No file is known to read: name the file (its path) and ask again.".to_string();
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            return format!("The file {path} is not there.");
        };
        if meta.is_dir() {
            let names = dir_names(&path);
            if names.is_empty() {
                return format!("The folder {path} is empty.");
            }
            return format!("The folder {path} holds: {}.", names.join(", "));
        }
        // An archive is not text: what it holds is its entries, listed with
        // the archive's own reader (tar -tf / zip) instead of its bytes read
        // as text.
        if is_archive_file(&path) {
            let ents = archive_entries(&path);
            if !ents.is_empty() {
                let mut names: Vec<String> = Vec::new();
                for n in ents {
                    let n = n.trim().trim_start_matches("./").trim_end_matches('/');
                    if !n.is_empty() && n != "." {
                        names.push(n.to_string());
                    }
                }
                if names.is_empty() {
                    return format!("The archive {path} is empty (it holds no entries).");
                }
                const MAX_ARCHIVE_ANSWER: usize = 40;
                let mut shown = &names[..];
                let mut more = String::new();
                if shown.len() > MAX_ARCHIVE_ANSWER {
                    more = format!(" … ({} entries in all)", names.len());
                    shown = &shown[..MAX_ARCHIVE_ANSWER];
                }
                return format!("The archive {path} holds: {}{more}.", shown.join(", "));
            }
        }
        let data = match std::fs::read(&path) {
            Ok(d) => d,
            Err(e) => return format!("The file {path} could not be read: {e}"),
        };
        let text = String::from_utf8_lossy(&data);
        let mut body = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if body.is_empty() {
            return format!("The file {path} is empty.");
        }
        const MAX_FILE_ANSWER: usize = 400;
        if body.chars().count() > MAX_FILE_ANSWER {
            body = body.chars().take(MAX_FILE_ANSWER).collect::<String>() + "…";
        }
        format!("The file {path} contains: {body}")
    }

    /// `resolveFileQueryPath` turns the file a question names into a path: an
    /// absolute or ~ path as written, else a bare name looked for in the folder
    /// shown, the terminal's folder and home.
    pub fn resolve_file_query_path(&self, p: &str) -> String {
        if p.starts_with('/') || p.starts_with('~') {
            return expand_path(p);
        }
        if p.contains('/') {
            return expand_path(p);
        }
        for dir in self.folders_for_file(p) {
            let cand = format!("{dir}/{p}");
            if std::fs::metadata(&cand)
                .map(|m| !m.is_dir())
                .unwrap_or(false)
            {
                return cand;
            }
        }
        for dir in self.folders_for_file(p) {
            if std::fs::metadata(&dir).map(|m| m.is_dir()).unwrap_or(false) {
                return format!("{dir}/{p}");
            }
        }
        expand_path(p)
    }

    /// `foldersForFile` are the folders a bare file name is looked for in: the
    /// folder the file manager shows, the terminal's folder, and home.
    pub fn folders_for_file(&self, _name: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for key in ["fm.folder", "terminal.cwd"] {
            if let Some(f) = self.s.memory().get_fact(key)
                && let Some(p) = f.value.as_str()
                && !p.is_empty()
            {
                out.push(th_config::clean_path(&expand_path(p)));
            }
        }
        let h = home_dir();
        if !h.is_empty() {
            out.push(h);
        }
        uniq_strings(out)
    }

    /// `recentFilePath` is the file most recently named in the session (an
    /// opened file, a path the user gave), "" when none exists.
    pub fn recent_file_path(&self) -> String {
        if let Some(f) = self.s.memory().get_fact("last.file")
            && let Some(p) = f.value.as_str()
            && !p.is_empty()
        {
            return expand_path(p);
        }
        let mut els = self.s.memory().elements_of_kind(ELEM_VALUE);
        els.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
        let now = chrono::Utc::now();
        for el in els {
            // Only a path seen recently: "what does the file say?" is about
            // the file just worked with, not a path another task remembered
            // long ago (BUG 15: a .deb an earlier run downloaded).
            if (now - el.last_seen).num_minutes() > 30 {
                continue;
            }
            let t = el.text.trim();
            if !(t.starts_with('/') || t.starts_with("~/") || t.starts_with("./")) {
                continue;
            }
            let p = expand_path(t);
            if std::fs::metadata(&p).map(|m| !m.is_dir()).unwrap_or(false) {
                return p;
            }
        }
        String::new()
    }

    /// `thingValueAnswer` answers what a named thing shows: the calculator's
    /// display value, the terminal's last lines, a file's contents. "" when the
    /// thing is not one whose value the engine can read.
    pub fn thing_value_answer(&mut self, ctx: &Ctx, about: &str) -> String {
        let g = self.s.graph().clone();
        if about == "file" || about == "file.text" || g.is_a(about, "file") {
            let q = Question {
                kind: "file".into(),
                ..Default::default()
            };
            return self.file_contents_answer(ctx, &q);
        }
        if about == "app.calculator"
            || about == "desktop.calculator"
            || about == "calc.display"
            || g.is_a(about, "desktop.calculator")
        {
            let Some(obs) = self.observe(ctx, true) else {
                return String::new();
            };
            let mut on = false;
            let mut minimized = false;
            for w in x11_windows_of(&obs) {
                if w.app() && self.window_names_program(&w, "desktop.calculator") {
                    if w.minimized {
                        minimized = true;
                        continue;
                    }
                    on = true;
                    break;
                }
            }
            if !on {
                if minimized {
                    return "The calculator is minimized — its window is not on screen."
                        .to_string();
                }
                return "No calculator window is on screen.".to_string();
            }
            self.ensure_calc_display(ctx, &obs);
            let disp = self.calc_display(&obs);
            if disp.is_empty() {
                return "The calculator is on screen, but its display could not be found."
                    .to_string();
            }
            let mut val = read_display(&obs, disp).trim().to_string();
            if val.is_empty() || !is_numeric_reading(&val) {
                // A reading that is not a number is the display's neighbors (a
                // menu open over it, the keys' edges): one more look before
                // saying it cannot be read.
                if let Some(o) = self.observe(ctx, true) {
                    self.ensure_calc_display(ctx, &o);
                    let d2 = self.calc_display(&o);
                    if !d2.is_empty() {
                        let v2 = read_display(&o, d2).trim().to_string();
                        if !v2.is_empty() && is_numeric_reading(&v2) {
                            val = v2;
                        }
                    }
                }
            }
            if val.is_empty() {
                return "The calculator's display could not be read.".to_string();
            }
            if !is_numeric_reading(&val) {
                self.event(
                    "judge",
                    "calc.display",
                    "",
                    &format!("the display reads {val:?}, not a number (a menu over it?)"),
                );
                return format!(
                    "The calculator's display could not be read as a number (it shows {val:?} — a menu may be open over it)."
                );
            }
            self.event(
                "met",
                "calc.display",
                "",
                &format!("the calculator's display reads {val}"),
            );
            return format!("The calculator shows {val}.");
        }
        if about == "desktop.terminal"
            || about == "terminal.output"
            || about == "terminal.prompt"
            || g.is_a(about, "desktop.terminal")
        {
            let lines = self.terminal_tail_lines(ctx, 8);
            if lines.is_empty() {
                return "No terminal window is on screen.".to_string();
            }
            return format!("The terminal shows: {}", lines.join(" | "));
        }
        String::new()
    }

    /// `colorAnswer` answers what colour the desktop background is: the colour
    /// it was last observed to have, or the one it was given, named by the
    /// closest colour the concept space knows.
    pub fn color_answer(&mut self, ctx: &Ctx, q: &Question) -> String {
        let about = q.about.clone();
        let low = q.text.to_lowercase();
        if !about.is_empty()
            && about != "display"
            && about != "desktop"
            && about != "desktop.wallpaper"
            && about != "background"
            && !low.contains("background")
            && !low.contains("desktop")
            && !low.contains("wallpaper")
        {
            return String::new();
        }
        // Look at the screen as it is now: what the background's colour is.
        if self.deps.capture.is_some() {
            self.observe(ctx, true);
        }
        let mut hex = String::new();
        if let Some(f) = self.s.memory().get_fact("background.color")
            && let Some(s) = f.value.as_str()
            && s.starts_with('#')
        {
            hex = s.to_string();
        }
        if hex.is_empty()
            && let Some(c) = self.s.desktop_color()
        {
            hex = rgb_hex(c);
        }
        if hex.is_empty() {
            return String::new();
        }
        let name = self.color_name_for_hex(&hex);
        if !name.is_empty() {
            return format!("The desktop background is {name} ({hex}).");
        }
        format!("The desktop background is {hex}.")
    }

    /// `colorNameForHex` names a colour by the closest colour concept (or its
    /// family when no concept is close): "#ffc0cb" is pink.
    pub fn color_name_for_hex(&self, hex: &str) -> String {
        let Some(c) = parse_hex_color(hex) else {
            return String::new();
        };
        let mut best = String::new();
        let mut best_d = 1 << 30;
        for con in self.s.graph().concepts() {
            let Some(Value::String(rgb_str)) = con.attributes.get("rgb") else {
                continue;
            };
            if rgb_str.is_empty() {
                continue;
            }
            let Some(cc) = parse_hex_color(rgb_str) else {
                continue;
            };
            let d = dist(c, cc);
            if d < best_d {
                best = con.name.clone();
                best_d = d;
            }
        }
        if !best.is_empty() && best_d <= 80 {
            return best;
        }
        nearest_color_family(c)
    }
}

// ---- questions about goals and memory ------------------------------------------

static RE_ASK_MEMORY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:do|did)\s+you\s+(?:remember|recall|know|keep)\b|\bwhat\s+(?:do|did)\s+you\s+(?:remember|recall|know)\b|\bwhat\s+did\s+i\s+(?:ask|tell)\s+you\b|\bwhat\s+(?:is|was)\s+in\s+(?:your\s+|the\s+)?memory\b|\bwhat\s+was\s+i\s+doing\b|\bwhat\s+am\s+i\s+doing\b|\bwhat\s+did\s+i\s+just\s+do\b|\bwhat\s+was\s+(?:my|the)\s+last\s+(?:task|request|command|goal|action|question)\b|\bwhere\s+was\s+i\b|\bwhat\s+(?:have|did)\s+you\s+(?:remembered|stored|kept)\b")
        .expect("static regex")
});
static RE_ASK_GOALS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:my|our|the|any|all)\s+(?:long[- ]term\s+|short[- ]term\s+|current\s+|active\s+|pending\s+)?goals?\b|\bwhat\s+(?:are|were)\s+(?:my|our|your)\s+(?:goals?|objectives?|plans?|tasks?)\b|\bwhat(?:'s|\s+is)\s+next\b|\bwhat\s+(?:should|do)\s+i\s+do\s+next\b|\bwhat\s+(?:am|was)\s+i\s+(?:working\s+(?:on|toward)|trying\s+to\s+do)\b|\b(?:show|list|tell)\s+me\s+(?:my|our|the)?\s*(?:goals?|objectives?|plans?)\b|\b(?:am|are)\s+(?:i|we)\s+making\s+progress\b|\bhow(?:'s|\s+is)\s+(?:my|the)\s+progress\b")
        .expect("static regex")
});
static RE_QUESTION_ABOUT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\babout\s+(.+?)[?.!]*$").expect("static regex"));
static RE_REMEMBER_ABOUT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:remember|remembered|recall)\s+(?:that\s+|about\s+)?(.+?)[?.!]*$")
        .expect("static regex")
});
static RE_ASK_CHANGES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bwhat\s+(?:has\s+|have\s+|did\s+)?change(?:d|s)?\b|\bwhat(?:'s|\s+is)\s+new\b|\b(?:recent\s+)?changes\b|\bhistory\s+of\b|\bwhat\s+happened\s+to\b|\bprevious\s+(?:version|value|state)\b")
        .expect("static regex")
});

/// `memoryQuestion` reads a question about the goals or the memory of the
/// user: what they are working toward, what they asked to remember, what they
/// were doing. It asks only when the message is shaped like a question.
pub fn memory_question(t: &str) -> Option<Question> {
    if !looks_asked(t) {
        return None;
    }
    if RE_ASK_MEMORY.is_match(t) {
        let mut q = Question {
            kind: "memory".into(),
            ..Default::default()
        };
        if let Some(m) = RE_QUESTION_ABOUT.captures(t) {
            q.query = m[1].trim().to_string();
        } else if let Some(m) = RE_REMEMBER_ABOUT.captures(t) {
            q.query = m[1].trim().to_string();
        }
        return Some(q);
    }
    if RE_ASK_GOALS.is_match(t) {
        let mut q = Question {
            kind: "goal".into(),
            ..Default::default()
        };
        if t.contains("next") || t.contains("progress") {
            q.query = "next".into();
        }
        return Some(q);
    }
    if RE_ASK_CHANGES.is_match(t) {
        let mut q = Question {
            kind: "changes".into(),
            ..Default::default()
        };
        if let Some(m) = RE_QUESTION_ABOUT.captures(t) {
            q.query = m[1].trim().to_string();
        } else if let Some(m) = RE_REMEMBER_ABOUT.captures(t) {
            q.query = m[1].trim().to_string();
        }
        return Some(q);
    }
    None
}

/// `looksAsked` reports whether a message is shaped like a question.
pub fn looks_asked(t: &str) -> bool {
    t.trim().ends_with('?') || RE_QUESTION_START.is_match(t) || RE_AMBIGUOUS_OPENER.is_match(t)
}

/// `summarizeElements` renders remembered elements as a short list (at most
/// five, deduplicated by text).
pub fn summarize_elements(els: &[SemanticElement]) -> String {
    let mut items: Vec<String> = Vec::new();
    let mut seen: HashMap<String, bool> = HashMap::new();
    for el in els {
        if items.len() >= 5 {
            break;
        }
        let t = el.text.trim().to_string();
        let low = t.to_lowercase();
        if t.is_empty() || seen.get(&low).copied().unwrap_or(false) {
            continue;
        }
        seen.insert(low, true);
        items.push(t);
    }
    items.join("; ")
}

impl Runner {
    /// `changesAnswer` answers "what changed?" / "what changed about the
    /// background?" from the revision history: the latest revisions of the
    /// concepts and working memory, newest first, each with what changed and
    /// why.
    pub fn changes_answer(&mut self, q: &Question) -> String {
        let mut query = q.query.trim().to_string();
        // "what changed about the background?" names the thing without the
        // article.
        for prefix in ["the ", "a ", "an ", "my ", "our "] {
            if query.to_lowercase().starts_with(prefix) {
                query = query[prefix.len()..].trim().to_string();
                break;
            }
        }
        #[allow(unused_assignments)]
        let mut revs: Vec<Revision> = Vec::new();
        if !query.is_empty() {
            revs = self.s.search_revisions(&RevisionQuery {
                contains: query.clone(),
                desc: true,
                limit: 5,
                ..Default::default()
            });
            if revs.is_empty()
                && let Some(c) = self.s.graph().get(&query)
            {
                revs = self.s.concept_history(&c.id);
            }
        } else {
            revs = self.s.recent_revisions(zero_time(), 5);
        }
        if revs.is_empty() {
            if !query.is_empty() {
                return format!("I have no recorded changes about {query}.");
            }
            return "Nothing has changed yet.".to_string();
        }
        revs.sort_by(|a, b| b.seq.cmp(&a.seq));
        let lines: Vec<String> = revs.iter().take(5).map(describe_revision).collect();
        format!("Recent changes: {}.", lines.join("; "))
    }

    /// `goalAnswer` answers "what are my goals?" / "what's next?" from the goal
    /// tree: long-term goals with their progress, then what is still in play.
    pub fn goal_answer(&mut self, q: &Question) -> String {
        let m = self.s.memory();
        if q.query.to_lowercase().contains("next")
            && let Some(g) = m.resumable_goal(Some(self.s.graph()))
        {
            return format!("Next: {}.", g.title);
        }
        goal_summary_text(Some(m))
    }

    /// `memoryAnswer` answers what the engine remembers: the last task it did
    /// or what the user asked to keep (and what it recalls about a named
    /// thing).
    pub fn memory_answer(&mut self, q: &Question) -> String {
        let m = self.s.memory().clone();
        let mut low = q.text.to_lowercase();
        if low.is_empty() {
            low = q.query.to_lowercase();
        }
        for w in [
            "doing",
            "just do",
            "last task",
            "last request",
            "last action",
            "last command",
            "last goal",
            "last question",
            "where was i",
        ] {
            if !low.contains(w) {
                continue;
            }
            let Some(el) = m.recent_element("last.task") else {
                return "No task is remembered yet.".to_string();
            };
            let mut summary = String::new();
            if let Some(v) = el.value.as_ref().and_then(|v| v.as_object())
                && let Some(s) = v.get("summary").and_then(|s| s.as_str())
            {
                summary = s.to_string();
            }
            if !summary.is_empty() {
                return format!("The last task was {:?} — {summary}.", el.text);
            }
            return format!("The last task was {}.", el.text);
        }
        let about = q.query.trim().to_string();
        if !about.is_empty() {
            if let Some(el) = m.recent_element("last.answer")
                && el.text.to_lowercase().contains(&about.to_lowercase())
            {
                return el.text;
            }
            let els = m.recall_elements(&about, 5);
            if els.is_empty() {
                return format!("I do not remember anything about {about}.");
            }
            return format!("I remember: {}.", summarize_elements(&els));
        }
        let mut els: Vec<SemanticElement> = Vec::new();
        for kind in [
            ELEM_INSTRUCTION,
            ELEM_PREFERENCE,
            ELEM_CONSTRAINT,
            ELEM_GOAL,
        ] {
            els.extend(m.elements_of_kind(kind));
        }
        els.sort_by(|a, b| {
            if a.importance != b.importance {
                b.importance
                    .partial_cmp(&a.importance)
                    .unwrap_or(std::cmp::Ordering::Equal)
            } else {
                b.last_seen.cmp(&a.last_seen)
            }
        });
        if els.is_empty() {
            if !m.short_term_goals().is_empty() {
                return goal_summary_text(Some(&m));
            }
            return "I do not remember anything yet.".to_string();
        }
        format!("I remember: {}.", summarize_elements(&els))
    }

    /// `showAnswer` shows where a thing is on the screen: a box is drawn
    /// around it and where it is is reported; when it cannot be seen, a
    /// message on the screen says so.
    pub fn show_answer(&mut self, ctx: &Ctx, res: &Resolution, q: &Question) -> String {
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        let about = match q.about.as_str() {
            "desktop.display-area" | "desktop" | "display" | "screen" => String::new(),
            other => other.to_string(),
        };
        let mut rect = Rect::default();
        let mut what = String::new();
        // A described look ("show me where you see the yellow circle"): the
        // look staircase finds the thing that looks as described, in the
        // context the request named (the page, the window, else the screen).
        if let Some(hints) = self.s.visual_hints()
            && !hints.colors.is_empty()
        {
            let (b, w) = self.look_on_screen(ctx, &obs, &hints);
            if !b.is_empty() {
                rect = b;
                what = w;
            }
        }
        // A word asked about ("freeBSD text"): the text is looked for on
        // screen.
        if rect.is_empty() && !q.query.is_empty() {
            let (b, w) = self.find_text_on_screen(ctx, &obs, &q.query);
            if !b.is_empty() {
                rect = b;
                what = w;
            }
        }
        // A thing asked about by name ("the terminal"): the concept is looked
        // for.
        if rect.is_empty() && !about.is_empty() {
            for inst in self.s.new_evaluator(&obs).evaluate(ctx, &about, 8) {
                if !inst.identified {
                    continue;
                }
                if rect.is_empty() || inst.posterior > 0.5 {
                    rect = inst.rect;
                    what = inst.concept_name.clone();
                }
                break;
            }
        }
        if rect.is_empty() {
            let mut miss = q.query.trim().to_string();
            if miss.is_empty() {
                miss = q.text.clone();
            }
            return format!("I cannot see {miss} on the screen, so I cannot show you where it is.");
        }
        let screen = obs_rect_size(self);
        let mut parts: Vec<&str> = Vec::new();
        for side in ["left", "right", "top", "bottom"] {
            if in_screen_region(rect, side, screen) {
                parts.push(match side {
                    "left" => "left half",
                    "right" => "right half",
                    "top" => "upper half",
                    _ => "lower half",
                });
            }
        }
        let mut boxed = "";
        if show_box(ctx, rect, SHOW_BOX_SECONDS).is_ok() {
            boxed = " (a box marks it on the screen)";
        }
        let mut where_ = parts.join(", ");
        if !where_.is_empty() {
            where_ = format!(", {where_}");
        }
        let name = if what.is_empty() {
            "thing".to_string()
        } else {
            what
        };
        let _ = res;
        format!(
            "I see it here: {} — the {name} at ({},{})–({},{}){where_}{boxed}.",
            q.query.trim(),
            rect.x0,
            rect.y0,
            rect.x1,
            rect.y1
        )
    }
}

/// `SHOW_BOX_SECONDS` is how long the highlight box stays on the screen.
pub const SHOW_BOX_SECONDS: i32 = 6;

/// `showQuestion` recognises a request to show where something is on the
/// screen ("show me where you see freeBSD text on the screen", "point out the
/// terminal on the screen"): the question's Query is the thing to find (a word
/// read off the screen, or a concept found elsewhere in the request).
pub fn show_question(low: &str, concept_id: &str) -> Option<Question> {
    let m = re_show_prefix().captures(low)?;
    if !RE_SHOW_WHERE.is_match(low) && !RE_SHOW_SCREEN.is_match(low) {
        return None;
    }
    let rest = m[1].trim().to_lowercase();
    let mut words: Vec<String> = Vec::new();
    let mut kind_words: Vec<String> = Vec::new();
    for w in rest.split_whitespace() {
        let w = w.trim_matches(|c| matches!(c, '?' | ',' | '.' | ';' | ':' | '!' | '"' | '\''));
        if w.is_empty() || show_stop_word(w) {
            continue;
        }
        if show_kind_word(w) {
            kind_words.push(w.to_string());
            continue;
        }
        words.push(w.to_string());
    }
    let mut q = Question {
        kind: "show".into(),
        about: concept_id.into(),
        query: words.join(" "),
        text: low.to_string(),
        ..Default::default()
    };
    if !kind_words.is_empty() {
        q.about = String::new();
    }
    if q.query.is_empty() {
        return None;
    }
    Some(q)
}

/// `splitWords` splits a reading into its words (letters and digits only).
pub fn split_words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit()))
        .filter(|w| !w.is_empty())
        .map(|w| w.to_string())
        .collect()
}

/// `textWordMatches` reports whether a word read off the screen is the one
/// asked for, allowing for the letter reader's misreads ("FreeB5D", "frecbsd").
pub fn text_word_matches(w: &str, q: &str) -> bool {
    if w.is_empty() || q.is_empty() {
        return false;
    }
    if w == q {
        return true;
    }
    if q.len() >= 4 && (w.starts_with(q) || q.starts_with(w)) {
        return true;
    }
    if w.len() < 3 || q.len() < 4 {
        return false;
    }
    if (w.len() as i32 - q.len() as i32).abs() > 2 {
        return false;
    }
    let max_d = if q.len() >= 7 { 2 } else { 1 };
    edit_distance(w, q) <= max_d
}

impl Runner {
    /// `lookOnScreen` runs the described-look prober over the context the
    /// request named (the page a browser shows, the window named or the whole
    /// screen) and returns the region that fits the description best.
    pub fn look_on_screen(
        &self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        hints: &VisualHints,
    ) -> (Rect, String) {
        if hints.colors.is_empty() {
            return (Rect::default(), String::new());
        }
        let px = Pixels::new(obs.clone(), "pixel.look");
        let area = look_area(
            ctx,
            obs,
            Scope {
                space: Some(self.s.clone()),
                ..Default::default()
            },
        );
        let boxes = find_looks(ctx, &px, area, hints);
        let Some(b) = boxes.first() else {
            return (Rect::default(), String::new());
        };
        (b.rect, describe_look(Some(hints)))
    }

    /// `findTextOnScreen` looks for a word on the screen among the labels read
    /// off it: the page shown in the browser first, then the rest of the
    /// screen, top to bottom. A word matches when the reading has it (allowing
    /// for the letter reader's misreads). It returns the box of the word's
    /// label and what was read there.
    pub fn find_text_on_screen(
        &mut self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        query: &str,
    ) -> (Rect, String) {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return (Rect::default(), String::new());
        }
        let vocab = self.s.words();
        let px = Pixels::new(obs.clone(), "qa");
        // The page shown in the browser, when one is: its content is what the
        // person looks at.
        let mut page = Rect::default();
        for e in obs.evidence("web.page") {
            if e.rect.is_empty() {
                continue;
            }
            if page.is_empty() {
                page = e.rect;
            } else {
                page = union_rect(page, e.rect);
            }
        }
        // The page's own elements were read where they are (a navigation item
        // on a coloured bar, a button): a word among them is shown without
        // reading the screen again — the page pass reads rows the labels here
        // cannot see.
        if !page.is_empty() {
            if let Err(e) = self.s.ensure_evidence(ctx, obs, "web.page.link", 0)
                && ctx.err().is_some()
            {
                let _ = e;
                return (Rect::default(), String::new());
            }
            for cid in ["web.page.link", "web.page.button", "web.page.text-block"] {
                for e in obs.evidence(cid) {
                    if e.rect.is_empty() || !page.contains_rect(&e.rect.pad(-1)) {
                        continue;
                    }
                    let text = format!("{} {}", e.detail_string("text"), e.detail_string("word"));
                    for w in split_words(&text) {
                        if text_word_matches(&w, &q) {
                            return (
                                e.rect.pad(4).clamp(obs.w, obs.h),
                                format!("{:?}", e.detail_string("text")),
                            );
                        }
                    }
                }
            }
        }
        let mut labels: Vec<Arc<Evidence>> = obs.evidence("desktop.label");
        let in_page = |l: &Evidence| -> bool {
            if page.is_empty() {
                return false;
            }
            let (cx, cy) = l.rect.center();
            page.contains_point(cx, cy)
        };
        labels.sort_by(|a, b| {
            let (aa, bb) = (in_page(a), in_page(b));
            if aa != bb {
                return if aa {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Greater
                };
            }
            a.rect.y0.cmp(&b.rect.y0)
        });
        let read_budget = 10;
        let mut read = 0;
        let started = std::time::Instant::now();
        for l in &labels {
            if ctx.err().is_some() {
                break;
            }
            // A label is expensive to read: the first rows are looked at, a
            // band across the whole screen (a page row merged into one label)
            // is not read (it is no single word), and the look stops after a
            // few seconds rather than read the whole screen.
            if l.rect.w() < 14 || l.rect.h() < 7 || l.rect.h() > 60 || l.rect.w() > 700 {
                continue;
            }
            if started.elapsed() > Duration::from_secs(8) {
                break;
            }
            let glyphs = l.detail_float("glyphs");
            if glyphs >= 0.0 && glyphs < 3.0 {
                continue;
            }
            if !in_page(l) && !page.is_empty() && read >= read_budget / 2 {
                break; // the page was looked at first; the rest of the screen only when nothing was read there
            }
            if read >= read_budget {
                break;
            }
            read += 1;
            for sp in read_ink_spans(obs, &px, l.rect, &vocab) {
                for w in split_words(&sp.text) {
                    if text_word_matches(&w, &q) {
                        let b = sp.rect.pad(4).clamp(obs.w, obs.h);
                        return (b, format!("{:?}", sp.text));
                    }
                }
            }
        }
        (Rect::default(), String::new())
    }
}

static RE_FOLDER_WHAT_IN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bwhat(?:'s|\s+is|\s+are)?\s+(?:the\s+|all\s+)?(?:files?|folders?|directories|contents?|items?|entries)?\s*(?:are\s+)?(?:in|inside)\s+")
        .expect("static regex")
});
static RE_FOLDER_WHICH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^\s*(?:what|which)\b.*\b(?:files?|folders?|directories|contents?|items?|entries)\b",
    )
    .expect("static regex")
});

/// `folderListQuestion` recognises a question about what a folder holds.
pub fn folder_list_question(text: &str) -> Option<Question> {
    let t = text.trim().to_lowercase();
    if t.is_empty() {
        return None;
    }
    if !t.starts_with("what") && !t.starts_with("which") {
        return None;
    }
    if !RE_FOLDER_WHAT_IN.is_match(&t) && !RE_FOLDER_WHICH.is_match(&t) {
        return None;
    }
    let mut p = literal_path(text);
    if p.is_empty() {
        p = extract_path(text);
    }
    let about_folder = t.contains("folder")
        || t.contains("directory")
        || t.contains("subfolder")
        || t.contains("downloads")
        || t.contains("documents")
        || t.contains("desktop")
        || t.contains("home")
        || !p.is_empty()
        || t.contains("what's in")
        || t.contains("what is in")
        || t.contains("what are in");
    if !about_folder {
        return None;
    }
    Some(Question {
        kind: "files".into(),
        about: "folder".into(),
        text: text.trim().to_string(),
        query: p,
        ..Default::default()
    })
}

/// `fileAskQuestion` recognises a request to read a file's contents: "show me
/// the contents of /root/greeting.txt", "what's in /root/a.txt", "read the
/// file notes.txt", "cat /root/a.txt", "what does the file say?". The path (or
/// name) the request names is the question's query; a question that names no
/// file ("what does the file say?") is about the file named or opened last.
pub fn file_ask_question(text: &str) -> Option<Question> {
    let t = text.trim().to_lowercase();
    if t.is_empty() {
        return None;
    }
    // A command about a folder ("show me the contents of the Downloads
    // folder") is not a file read: the folder's contents are listed, the file
    // listing's own way. A path that is a folder on disk ("what is in
    // /root/docs?") is the same.
    if t.contains("folder") || t.contains("directory") {
        return None;
    }
    let lit = literal_path(text);
    if !lit.is_empty() {
        if path_looks_like_dir(&lit) {
            return None;
        }
        if std::fs::metadata(expand_path(&lit))
            .map(|m| m.is_dir())
            .unwrap_or(false)
        {
            return None;
        }
    }
    if !(RE_SHOW_CONTENTS.is_match(&t)
        || RE_WHATS_IN.is_match(&t)
        || RE_FILE_SAYS.is_match(&t)
        || RE_READ_FILE.is_match(&t))
    {
        return None;
    }
    let mut q = Question {
        kind: "file".into(),
        about: "file".into(),
        text: text.trim().to_string(),
        ..Default::default()
    };
    if !lit.is_empty() {
        q.query = lit;
    } else {
        let p = extract_path(text);
        if !p.is_empty() {
            q.query = p;
        } else {
            let name = file_name_in(text);
            if !name.is_empty() {
                q.query = name;
            }
        }
    }
    Some(q)
}

/// `normalizeClockText` puts back the zero the letter reader takes for two
/// strokes "()" in the panel clock's small text ("2():36" is 20:36,
/// "2()26-12-31" is 2026-12-31).
pub fn normalize_clock_text(t: &str) -> String {
    t.replace("()", "0")
}

/// `clockValue` finds a time of day in a reading. The letter reader may take a
/// colon for a dot, a space or a letter, and drop a leading zero: "13:33",
/// "9 05", "13.33" are all times.
pub fn clock_value(text: &str) -> String {
    let t = normalize_clock_text(&text.to_lowercase());
    // A zero read as the letter "o"/"O" ("2O:36") is a zero in a time.
    let t = t.replace('O', "0").replace('o', "0");
    let Some(m) = RE_CLOCK_PATTERN.captures(&t) else {
        return String::new();
    };
    let h = m[1].trim_start_matches('0');
    let h = if h.is_empty() { "0" } else { h };
    format!("{h}:{}", &m[2])
}

/// `programTitle` names a window's program from its title (the part before
/// " - ").
pub fn program_title(title: &str) -> String {
    if let Some(i) = title.find(" - ")
        && i > 0
    {
        return title[i + 3..].to_string();
    }
    title.to_string()
}

/// The understanding_test.go case of the file-contents answer.
#[cfg(test)]
mod understanding_qa_tests {
    use super::*;
    use std::time::Duration;

    /// The answer holds the file's contents and names the file; a bare name is
    /// looked for in the folder shown; a missing file is said not to be there;
    /// "what does the file say?" reads the file named last.
    ///
    /// Go: `TestFileContentsAnswer` (understanding_test.go).
    #[test]
    fn file_contents_answer_reads_the_file() {
        let dir = std::env::temp_dir().join(format!("th-qa-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("greeting.txt");
        std::fs::write(&path, "hello world\n").expect("write");
        let ps = path.to_string_lossy().into_owned();
        let s = Space::new_space_with(None, "", Config::default(), false).expect("space");
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: format!("show me the contents of {ps}"),
            no_sentinel: true,
            ..Default::default()
        });
        let q = Question {
            kind: "file".into(),
            about: "file".into(),
            query: ps.clone(),
            ..Default::default()
        };
        let got = r.file_contents_answer(&Ctx::background(), &q);
        assert!(
            got.contains("hello world"),
            "answer = {got:?}, want it to hold the file's contents"
        );
        assert!(got.contains(&ps), "answer = {got:?}, want the file named");
        // A bare name is looked for in the folder shown / the terminal's folder /
        // home.
        s.memory().set_fact(
            "fm.folder",
            "folder",
            Value::String(dir.to_string_lossy().into_owned()),
            0.9,
            "action",
            Duration::from_secs(3600),
        );
        let q = Question {
            kind: "file".into(),
            about: "file".into(),
            query: "greeting.txt".into(),
            ..Default::default()
        };
        let got = r.file_contents_answer(&Ctx::background(), &q);
        assert!(
            got.contains("hello world"),
            "bare-name answer = {got:?}, want the file read from the folder shown"
        );
        // A file that is not there is said so, not answered with an inventory.
        let missing = dir.join("nope.txt").to_string_lossy().into_owned();
        let q = Question {
            kind: "file".into(),
            about: "file".into(),
            query: missing,
            ..Default::default()
        };
        let got = r.file_contents_answer(&Ctx::background(), &q);
        assert!(
            got.contains("not there"),
            "missing-file answer = {got:?}, want it to say the file is not there"
        );
        // "what does the file say?": the file named last (a remembered path).
        s.memory().remember_element(SemanticElement {
            kind: ELEM_VALUE.into(),
            text: ps.clone(),
            importance: 0.7,
            tier: TIER_SHORT.into(),
            ..Default::default()
        });
        let q = Question {
            kind: "file".into(),
            about: "file".into(),
            ..Default::default()
        };
        let got = r.file_contents_answer(&Ctx::background(), &q);
        assert!(
            got.contains("hello world"),
            "recent-file answer = {got:?}, want the file named last"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("th-qa-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// A file's contents are read off disk and reported, a bare name is looked
    /// for in the folder shown, a missing file is said so, and "what does the
    /// file say?" is about the file named last (Go: TestFileContentsAnswer).
    #[test]
    fn file_contents_answer() {
        let dir = temp_dir("contents");
        let path = dir.join("greeting.txt");
        std::fs::write(&path, "hello world\n").expect("write");
        let path = path.to_string_lossy().to_string();
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: format!("show me the contents of {path}"),
            ..Default::default()
        });
        let ctx = Ctx::background();
        let q = |query: &str| Question {
            kind: "file".into(),
            about: "file".into(),
            query: query.into(),
            ..Default::default()
        };
        let got = r.file_contents_answer(&ctx, &q(&path));
        assert!(
            got.contains("hello world"),
            "answer = {got:?}, want the file's contents"
        );
        assert!(got.contains(&path), "answer = {got:?}, want the file named");
        // A bare name is looked for in the folder shown / the terminal's
        // folder / home.
        s.memory().set_fact(
            "fm.folder",
            "folder",
            Value::String(dir.to_string_lossy().to_string()),
            0.9,
            "action",
            Duration::from_secs(3600),
        );
        let got = r.file_contents_answer(&ctx, &q("greeting.txt"));
        assert!(
            got.contains("hello world"),
            "bare-name answer = {got:?}, want the file read from the folder shown"
        );
        // A file that is not there is said so, not answered with an inventory.
        let missing = dir.join("nope.txt").to_string_lossy().to_string();
        let got = r.file_contents_answer(&ctx, &q(&missing));
        assert!(
            got.contains("not there"),
            "missing-file answer = {got:?}, want it to say the file is not there"
        );
        // "what does the file say?": the file named last (a remembered path).
        s.memory().remember_element(SemanticElement {
            kind: ELEM_VALUE.into(),
            text: path.clone(),
            importance: 0.7,
            tier: TIER_SHORT.into(),
            ..Default::default()
        });
        let got = r.file_contents_answer(
            &ctx,
            &Question {
                kind: "file".into(),
                about: "file".into(),
                ..Default::default()
            },
        );
        assert!(
            got.contains("hello world"),
            "recent-file answer = {got:?}, want the file named last"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "#ffc0cb" is pink among the colours the space knows
    /// (Go: TestQuestionKindsForThingValues).
    #[test]
    fn color_name_for_hex_is_pink() {
        let s = new_test_space();
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "what color is the desktop background?".into(),
            ..Default::default()
        });
        assert_eq!(r.color_name_for_hex("#ffc0cb"), "pink");
        assert_eq!(r.color_name_for_hex("#ffc0c8"), "pink", "quantized pink");
    }

    /// The questions a request can be read as.
    #[test]
    fn parse_question_kinds() {
        let q = parse_question("what time is it?", "", "").expect("time question");
        assert_eq!((q.kind.as_str(), q.about.as_str()), ("time", ""));
        let q = parse_question("what day is it today?", "", "").expect("date question");
        assert_eq!(q.kind, "date");
        let q = parse_question("which window is active?", "app.firefox", "")
            .expect("active window question");
        assert_eq!(
            (q.kind.as_str(), q.about.as_str()),
            ("activewindow", "app.firefox")
        );
        let q = parse_question("is the terminal maximized?", "desktop.terminal", "")
            .expect("winstate question");
        assert_eq!(
            (q.kind.as_str(), q.query.as_str()),
            ("winstate", "maximized")
        );
        let q = parse_question("what is open?", "", "").expect("open windows question");
        assert_eq!((q.kind.as_str(), q.about.as_str()), ("count", C_WINDOW));
        let q = parse_question("how many tabs are open?", "app.firefox", "").expect("tab question");
        assert_eq!(q.kind, "tabs");
        let q = parse_question("which site am I on?", "", "").expect("site question");
        assert_eq!(
            (q.kind.as_str(), q.about.as_str()),
            ("site", "browser.url-bar")
        );
        let q = parse_question("is the file saved?", "desktop.editor", "").expect("saved question");
        assert_eq!(q.kind, "saved");
        let q = parse_question("what are my goals?", "", "").expect("goal question");
        assert_eq!(q.kind, "goal");
        let q = parse_question("show me where you see freeBSD text on the screen", "", "")
            .expect("show question");
        assert_eq!(q.kind, "show");
        let q = parse_question("what color is the desktop background?", "desktop", "")
            .expect("color question");
        assert_eq!(q.kind, "color");
        assert!(parse_question("open the terminal", "desktop.terminal", "").is_none());
        assert!(parse_question("do the same for firefox", "", "").is_none());
        // "do it again" repeats the previous task (followup.rs), not a question.
        for text in ["do it again", "again", "repeat", "once more", "do it again please"] {
            assert!(
                parse_question(text, "", "").is_none(),
                "{text:?} parsed as a question"
            );
            assert!(is_repeat_request(text), "{text:?} not a repeat request");
        }
        // A real "do you ..." question still asks.
        assert!(parse_question("do you see the terminal?", "", "").is_some());
    }

    /// A clock's date line is read as a date in words; a time reading as a
    /// time.
    #[test]
    fn date_line_and_clock_values() {
        assert_eq!(date_line_value("2026-12-31"), "Thu, 31 Dec 2026");
        assert_eq!(date_line_value("date 31 dec 2026"), "Thu, 31 Dec 2026");
        assert_eq!(date_line_value("2()26-12-31"), "Thu, 31 Dec 2026");
        assert_eq!(date_line_value("12/31/2026"), "Thu, 31 Dec 2026");
        assert_eq!(date_line_value("hello"), "");
        assert_eq!(clock_value("13:33"), "13:33");
        assert_eq!(clock_value("2():36"), "20:36");
        // Go's clockPattern requires a separator in [:.lI|;] (a bare space is
        // not one), so "9 05" reads no time — the same in Go.
        assert_eq!(clock_value("9 05"), "");
        assert_eq!(clock_value("13.33"), "13:33");
        assert_eq!(clock_value("2O:36"), "20:36");
        assert_eq!(clock_value("no time here"), "");
        // dateInWords lower-cases the text first and capitalises only the first
        // letter (Go's TestDateReadingHelpers expects the lower-case month).
        assert_eq!(
            date_in_words("Thursday 31 December 2026"),
            "Thursday 31 december 2026"
        );
        assert_eq!(date_in_words("Dec 31, 2026"), "31 dec 2026");
        assert_eq!(date_in_words("nothing"), "");
    }

    /// Window titles name their program; a word read off the screen matches
    /// the word asked for, allowing for the letter reader's misreads.
    #[test]
    fn titles_and_text_words() {
        assert_eq!(program_title("Terminal - bash"), "bash");
        assert_eq!(program_title("Terminal"), "Terminal");
        assert!(text_word_matches("window", "window"));
        assert!(text_word_matches("wind0w", "window"));
        assert!(!text_word_matches("window", "terminal"));
        assert_eq!(
            split_words("FreeBSD, text-1!"),
            vec!["freebsd", "text", "1"]
        );
    }
}

#[cfg(test)]
mod r3an_qa_tests {
    use super::*;

    /// "what files are in this folder?" is a question about a folder's
    /// listing, answered from disk; a command to list keeps its own way.
    ///
    /// Go: `TestR3anFolderListQuestion` (r3an_fixes_test.go).
    #[test]
    fn test_r3an_folder_list_question() {
        for text in [
            "what files are in this folder?",
            "what is in this folder?",
            "what's in /root/docs?",
            "which files are in /root/docs",
        ] {
            let q = parse_question(text, "", "");
            let Some(q) = q else {
                panic!("parseQuestion({text:?}) = nil, want a files question");
            };
            assert_eq!(q.kind, "files", "parseQuestion({text:?}) kind = {}, want a files question", q.kind);
            if text.contains("/root/docs") {
                assert_eq!(q.query, "/root/docs", "parseQuestion({text:?}).Query = {:?}, want /root/docs", q.query);
            }
        }
        if let Some(q) = parse_question("list the files in /root/docs", "", "") {
            assert_ne!(q.kind, "files", "a list command was read as a question: {q:?}");
        }
        match parse_question("what does the file say?", "", "") {
            Some(q) if q.kind == "file" => {}
            other => panic!("what does the file say? = {other:?}, want a file read"),
        }
    }
}

#[cfg(test)]
mod r4h_qa_tests {
    use super::*;
    use crate::test_support::*;

    /// The panel clock's two lines read with a misread zero.
    ///
    /// Go: `TestR4hClockAndDateMisreadZero` (r4h_fixes_test.go).
    #[test]
    fn test_r4h_clock_and_date_misread_zero() {
        for s in ["2():36", "2()26-12-31 / 2():36", "20:36", "2O:36"] {
            let got = clock_value(s);
            assert_eq!(got, "20:36", "clockValue({s:?}) = {got:?}, want 20:36");
        }
        for s in ["2()26-12-31", "2026-12-31", "2()26-12-31 / 2():36"] {
            let got = date_line_value(s);
            assert!(got.contains("31 Dec 2026"), "dateLineValue({s:?}) = {got:?}, want the date 31 Dec 2026");
        }
    }

    /// "what time is it?" reads the panel clock (not the system time): the
    /// clock's own prober is run for the frame even when the kept concepts
    /// did not include it.
    ///
    /// Go: `TestR4hPanelClockAnsweredFromThePanel` (r4h_fixes_test.go).
    #[test]
    fn test_r4h_panel_clock_answered_from_the_panel() {
        let Some(raw) = crash_page_test_font() else {
            eprintln!("skipping: no sans font installed to render the clock");
            return;
        };
        let mut img = new_synth_screen(1920, 1080).with_panel().with_applications_button().img;
        draw_test_line(&mut img, &raw, 14, "16:09", 1740, 5);
        let img = Arc::new(img);
        for req in ["what time is it?", "what does the clock show?"] {
            let s = new_test_space();
            let rep = FakeReporter::new();
            let act = FakeActuator::new();
            let mut r = Runner::new(RunnerDeps {
                space: Some(s.clone()),
                task_id: "r4h-clock".to_string(),
                request: req.to_string(),
                reporter: Some(rep.clone()),
                actuator: Some(act.clone()),
                no_sentinel: true,
                capture: Some(still_capture(img.clone())),
                poll_base: Duration::from_millis(1),
                poll_max: Duration::from_millis(5),
                retry_delay: Duration::from_millis(1),
                max_time: Duration::from_secs(20),
                ..Default::default()
            });
            let _ = r.run(&Ctx::background());
            assert!(
                !rep.detail().contains("could not be read"),
                "{req:?}: detail = {:?}: the panel clock was not read",
                rep.detail()
            );
            assert!(
                rep.detail().contains("panel clock shows") && rep.detail().contains("16:09"),
                "{req:?}: detail = {:?}, want the time read off the panel clock",
                rep.detail()
            );
        }
    }
}

#[cfg(test)]
mod r3ah_qa_tests {
    use super::*;

    /// Go `TestDateAndWorkspaceQuestions` (r3ah_fixes_test.go).
    #[test]
    fn date_and_workspace_questions() {
        let kinds: &[(&str, &str)] = &[
            ("what is the date?", "date"),
            ("what's the date today?", "date"),
            ("what day is it today?", "date"),
            ("which day is it?", "date"),
            ("what time is it?", "time"),
            ("what does the clock show?", "time"),
            ("what's the date and time?", "time"),
            ("which workspace am I on?", "workspace"),
            ("what workspace is this?", "workspace"),
            ("which desktop am I on?", "workspace"),
            ("what is the current workspace?", "workspace"),
        ];
        for (text, want) in kinds {
            let Some(q) = parse_question(text, "", "") else {
                panic!("parseQuestion({text:?}) = None");
            };
            assert_eq!(q.kind, *want, "parseQuestion({text:?}) = {}; want {want}", q.kind);
        }
        for text in ["switch to workspace 2", "move the calculator to workspace 2", "open the calculator"] {
            assert!(parse_question(text, "", "").is_none(), "parseQuestion({text:?}) = some; want no question");
        }
    }

    /// Go `TestDateReadingHelpers` (r3ah_fixes_test.go).
    #[test]
    fn date_reading_helpers() {
        let cases: &[(&str, &str)] = &[
            ("2026-12-31", "Thu, 31 Dec 2026"),
            ("31 Dec 2026", "Thu, 31 Dec 2026"),
            ("12/31/2026", "Thu, 31 Dec 2026"),
            ("date 2026-02-01", "Sun, 1 Feb 2026"),
            ("18:05", ""),
            ("hello", ""),
        ];
        for (input, want) in cases {
            assert_eq!(date_line_value(input), *want, "dateLineValue({input:?})");
        }
        let words: &[(&str, &str)] = &[
            ("Thursday 31 December 2026", "Thursday 31 december 2026"),
            ("Dec 31, 2026", "31 dec 2026"),
            ("December 2026", ""),
        ];
        for (input, want) in words {
            assert_eq!(date_in_words(input), *want, "dateInWords({input:?})");
        }
    }

    /// Go `TestWhatsOpenQuestion` (r5f_workday3_test.go): "what is open?" is
    /// the same question as "how many windows are open?" — a count question
    /// about desktop.window.
    #[test]
    fn whats_open_question() {
        for text in [
            "what is open?",
            "what's open?",
            "what windows are open?",
            "which windows are open?",
            "list the open windows",
            "what is running?",
            "what is open on the desktop?",
            "what is open right now?",
        ] {
            let q = parse_question(text, "", "");
            let ok = q
                .as_ref()
                .map(|q| q.kind == "count" && q.about == C_WINDOW)
                .unwrap_or(false);
            assert!(ok, "parseQuestion({text:?}) = {q:?}, want a count question about {C_WINDOW}");
        }
        // A question that names its own subject (tabs, files, a page, the
        // background) is not the open-windows question.
        for text in [
            "what files are open?",
            "which tab is open?",
            "what page is open?",
            "what is the desktop background?",
            "what is on the screen?",
            "what did you do?",
        ] {
            if let Some(q) = parse_question(text, "", "") {
                assert!(
                    !(q.kind == "count" && q.about == C_WINDOW),
                    "parseQuestion({text:?}) = {q:?}, must not be the open-windows question"
                );
            }
        }
    }
}

#[cfg(test)]
mod webpage_qa_tests {
    use super::*;

    /// Go `TestShowQuestionParse` (webpage_test.go).
    #[test]
    fn show_question_parse() {
        let q = parse_question("show me where you see freeBSD text on the screen", "", "");
        let q = q.unwrap_or_else(|| panic!("question = None, want a show question"));
        assert_eq!(q.kind, "show", "question = {q:?}, want a show question");
        assert_eq!(q.query, "freebsd", "query = {:?}, want freebsd", q.query);
        if let Some(q) = parse_question("show me the terminal", "", "") {
            panic!("'show me the terminal' became a question: {q:?}");
        }
        if let Some(q) = parse_question("show the file manager", "", "") {
            panic!("'show the file manager' became a question: {q:?}");
        }
        match parse_question("show me the contents of /root/a.txt", "", "") {
            Some(q) if q.kind == "file" => {}
            other => panic!("reading a file became {other:?}"),
        }
    }

    /// Go `TestTextWordMatches` (webpage_test.go): the word read off the
    /// screen is the one asked for, allowing for the letter reader's misreads.
    #[test]
    fn text_word_matches() {
        let cases: &[(&str, &str, bool)] = &[
            ("freebsd", "freebsd", true),
            ("freel3sd", "freebsd", true),
            ("freeb", "freebsd", true),
            ("terminal", "freebsd", false),
            ("fire", "freebsd", false),
        ];
        for (w, q, ok) in cases {
            assert_eq!(super::text_word_matches(w, q), *ok, "textWordMatches({w:?}, {q:?})");
        }
    }
}
