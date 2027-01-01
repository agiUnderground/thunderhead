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
        return Some(q);
    }
    // What a folder holds ("what files are in this folder?", "what is in the
    // Downloads folder?", "which files are in /root/docs?"): answered by
    // listing the folder on disk.
    if let Some(q) = folder_list_question(text) {
        return Some(q);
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
        if tab_question(&mut tq, &t) {
            return Some(Box::new(tq));
        }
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
        let act = self.deps.actuator.clone().expect("actuator checked above");
        let words = text.split_whitespace().count() as i32;
        let seconds = say_duration(words);
        let (w, h) = measure_message(text, SAY_FONT_PX);
        let (x, y) = self.quiet_spot(w, h);
        if let Err(e) = act.say(ctx, text, seconds, x, y) {
            logf(format!("answer box: {e}"));
            return String::new();
        }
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
                "a question ({} {}): look for the answer",
                q.kind,
                q.about.as_str()
            ),
        );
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
                    "the question is understood ({} {}) but the concept space knows no way to find the answer yet",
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
            if self.deps.actuator.is_none() && self.raw.is_none() {
                return String::new();
            }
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
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.click(ctx, cx, cy);
            }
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
                    if let Some(act) = self.deps.actuator.clone() {
                        let _ = act.tap_key(ctx, "esc", None); // close the popup
                    }
                    sleep_ctx(ctx, Duration::from_millis(300));
                    return format!("The clock shows {v} (read from its popup).");
                }
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.tap_key(ctx, "esc", None);
                }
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
