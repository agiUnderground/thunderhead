//! Port of `backend/internal/execution-engine/concept-space/v1/semantic.go`.
//!
//! The semantic reading of a message: what kind of message it is (a command,
//! a question, a goal, a preference, a constraint, feedback), the roles its
//! words play, what it refers to, what is worth remembering, and how the
//! message splits into clauses (the single splitter behind `Clauses` and the
//! frame).

use crate::*;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use serde_json::Value;

// Message kinds: what a message asks of the engine beyond the action/concept
// pair a command resolves to.
pub const SEM_COMMAND: &str = "command";
pub const SEM_QUESTION: &str = "question";
pub const SEM_GOAL: &str = "goal";
pub const SEM_PREFERENCE: &str = "preference";
pub const SEM_CONSTRAINT: &str = "constraint";
pub const SEM_REMEMBER: &str = "remember";
pub const SEM_FEEDBACK: &str = "feedback";
pub const SEM_FOLLOWUP: &str = "follow-up";
pub const SEM_CHAT: &str = "chat";

// Reference kinds: what a phrase that points at something else points with.
pub const REF_PRONOUN: &str = "pronoun";
pub const REF_DEM: &str = "demonstrative";
pub const REF_DEFINITE: &str = "definite";
pub const REF_ORDINAL: &str = "ordinal";
pub const REF_OTHER: &str = "other";
pub const REF_MEMORY: &str = "memory";
pub const REF_AGAIN: &str = "again";
pub const REF_SAME_FOR: &str = "same-for";
pub const REF_REPLACE: &str = "replacement";

// Token kinds.
pub const TOK_WORD: &str = "word";
pub const TOK_NUMBER: &str = "number";
pub const TOK_PATH: &str = "path";
pub const TOK_QUOTED: &str = "quoted";
pub const TOK_KEY: &str = "key";
/// a website address: kernel.org, https://example.com/path
pub const TOK_DOMAIN: &str = "domain";

// Semantic role names: what a part of a message is.
pub const ROLE_ACTION: &str = "action";
pub const ROLE_TARGET: &str = "target";
pub const ROLE_QUANTITY: &str = "quantity";
pub const ROLE_NAME: &str = "name";
pub const ROLE_PATH: &str = "path";
pub const ROLE_QUERY: &str = "query";
pub const ROLE_TEXT: &str = "text";
pub const ROLE_KEY: &str = "key";
pub const ROLE_LOCATION: &str = "location";
pub const ROLE_DESTINATION: &str = "destination";
pub const ROLE_ATTRIBUTE: &str = "attribute";
pub const ROLE_VALUE: &str = "value";
pub const ROLE_SOURCE: &str = "source";
pub const ROLE_INSTRUMENT: &str = "instrument";
pub const ROLE_TIME: &str = "time";
pub const ROLE_MANNER: &str = "manner";
pub const ROLE_CONDITION: &str = "condition";
pub const ROLE_REFERENCE: &str = "reference";
pub const ROLE_GOAL: &str = "goal";
pub const ROLE_PREFERENCE: &str = "preference";
pub const ROLE_CONSTRAINT: &str = "constraint";
pub const ROLE_REMEMBER: &str = "remember";
pub const ROLE_FEEDBACK: &str = "feedback";
pub const ROLE_QUESTION: &str = "question";
pub const ROLE_VISUAL: &str = "visual";

/// SemToken is one word of a message with its place in the text and its
/// lemma: paths and quoted literals stay whole, key combinations stay one
/// token, numbers are marked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SemToken {
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lemma: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub index: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub start: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub end: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub negated: bool,
}

fn is_zero(v: &usize) -> bool {
    *v == 0
}

/// SemanticIntent is the action and the target a clause asks for.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SemanticIntent {
    #[serde(rename = "actionId", default, skip_serializing_if = "String::is_empty")]
    pub action_id: String,
    #[serde(rename = "actionName", default, skip_serializing_if = "String::is_empty")]
    pub action_name: String,
    #[serde(rename = "conceptId", default, skip_serializing_if = "String::is_empty")]
    pub concept_id: String,
    #[serde(rename = "conceptName", default, skip_serializing_if = "String::is_empty")]
    pub concept_name: String,
    #[serde(rename = "actOn", default, skip_serializing_if = "String::is_empty")]
    pub act_on: String,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub params: HashMap<String, Value>,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub confidence: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub negated: bool,
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

/// SemanticClause is one clause of a message: the connective that joined it
/// to the clause before, what kind of statement it is, and what it resolves
/// to.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SemanticClause {
    pub index: usize,
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub connector: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub negated: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conditional: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<Arc<SemanticIntent>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<Box<Question>>,
}

/// SemanticRoles are the parts the words of a message play: what is acted
/// on, with what, where from and where to, how many, what value, when and
/// under what condition.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SemanticRoles {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub action: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub quantity: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub query: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub location: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub destination: String,
    /// a website address named by the message (kernel.org)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub domain: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub attribute: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub instrument: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub time: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub manner: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub condition: String,
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

/// SemReference is a phrase that points at something: a pronoun, a
/// demonstrative, an ordinal, "the other one", "the folder I created",
/// "again", or "do the same for X".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SemReference {
    pub text: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub start: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub end: i64,
    #[serde(rename = "conceptId", default, skip_serializing_if = "String::is_empty")]
    pub concept_id: String,
    /// 1 = first, -1 = last, 0 = next
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub ordinal: i64,
    /// "left", "created", "opened", ...
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// the phrase after "do the same for ..."
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
}

/// GoalMention is a goal the message states: "my goal is ...", "I want to
/// ...", "remember to ...", "every day ...".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GoalMention {
    pub text: String,
    /// long-term | short-term
    pub kind: String,
    /// now | later | recurring
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub horizon: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recurring: bool,
    /// declared as a goal, not a request to do it now
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stated: bool,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub priority: f64,
    pub span: [i64; 2],
}

/// PreferenceMention is a preference the message states: what the user
/// likes, prefers, avoids, or wants as the default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PreferenceMention {
    pub text: String,
    /// prefer | like | dislike | default | always
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub alternative: String,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub strength: f64,
}

/// ConstraintMention is a prohibition or a limit the message states: "never
/// close the terminal", "close all windows without closing the terminal".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ConstraintMention {
    pub text: String,
    /// prohibition | without
    pub kind: String,
    #[serde(rename = "actionId", default, skip_serializing_if = "String::is_empty")]
    pub action_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub action: String,
    #[serde(rename = "conceptId", default, skip_serializing_if = "String::is_empty")]
    pub concept_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub object: String,
    /// permanent: never / from now on
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strict: bool,
}

/// RememberMention is an explicit request to keep something in memory.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RememberMention {
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub permanent: bool,
    /// "remember to ..." names a goal, not a fact
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub goal: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forgetting: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
}

/// FeedbackMention is the user's judgement of what was just done.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FeedbackMention {
    pub text: String,
    /// wrong | right | stop
    pub verdict: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub correction: String,
    /// the message is feedback, not a new command
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strong: bool,
}

/// SemElement is one element of a message worth remembering, with the
/// importance it carries: 0 = noise, 1 = the user insisted.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SemElement {
    pub role: String,
    pub text: String,
    #[serde(rename = "conceptId", default, skip_serializing_if = "String::is_empty")]
    pub concept_id: String,
    pub importance: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub durable: bool,
}

/// SemanticContext is what a message is connected to besides its own words:
/// the thing that is open now and that the message continues in — an
/// already open browser for "go to kernel.org and download latest LTS
/// kernel".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SemanticContext {
    #[serde(rename = "conceptId", default, skip_serializing_if = "String::is_empty")]
    pub concept_id: String,
    #[serde(rename = "conceptName", default, skip_serializing_if = "String::is_empty")]
    pub concept_name: String,
    #[serde(rename = "onScreen", default, skip_serializing_if = "std::ops::Not::not")]
    pub on_screen: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

/// SemanticFrame is the semantic reading of a message: the kind of message
/// it is, the action and target each clause asks for, the roles its words
/// play, what it refers to, the goals, preferences, constraints and feedback
/// it states, the elements of it worth remembering, and how important it is.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SemanticFrame {
    pub text: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<Arc<SemanticIntent>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clauses: Vec<SemanticClause>,
    #[serde(default)]
    pub roles: SemanticRoles,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<SemReference>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub goals: Vec<GoalMention>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preferences: Vec<PreferenceMention>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<ConstraintMention>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remember: Option<Box<RememberMention>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<Box<FeedbackMention>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<Box<Question>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Box<SemanticContext>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elements: Vec<SemElement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<Box<VisualHints>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub negations: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub importance: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub confidence: f64,
}


/// ParseSemantics reads a message into its semantic frame. It resolves the
/// message and each of its clauses with the same local resolver the runner
/// uses, so the frame agrees with what the engine will do.
pub fn parse_semantics(g: &Graph, text: &str) -> SemanticFrame {
    let text = text.trim();
    let res = if text.is_empty() {
        None
    } else {
        resolve_local_ctx(g, &conditional_action_text(g, text), &ResolveContext::default())
    };
    parse_semantic_frame(g, text, res.as_ref(), true)
}

/// semanticsForResolution builds the frame of a request that has just been
/// resolved. It never resolves the clauses again, so `resolve_local_ctx`
/// stays linear whatever the message says.
pub fn semantics_for_resolution(g: &Graph, text: &str, res: &Resolution) -> SemanticFrame {
    parse_semantic_frame(g, text.trim(), Some(res), false)
}

fn parse_semantic_frame(g: &Graph, text: &str, res: Option<&Resolution>, resolve_clauses: bool) -> SemanticFrame {
    let mut f = SemanticFrame { text: text.to_string(), kind: SEM_CHAT.to_string(), ..Default::default() };
    if text.is_empty() {
        return f;
    }
    f.negations = negations_of(text);
    f.question = parse_question(text, "", "");
    f.remember = parse_remember(text).map(Box::new);
    f.feedback = parse_feedback(text).map(Box::new);
    f.goals = parse_goal_mentions(text);
    f.preferences = parse_preference_mentions(text);
    f.visual = parse_visual_hints(text).map(Box::new);
    f.constraints = parse_constraint_mentions(g, text, resolve_clauses);
    f.refs = parse_references(g, text);
    let tokens = sem_tokens(g, text);
    f.roles = semantic_roles(g, text, &tokens, res);

    // Clauses: the tasks and statements the message is made of, each
    // classified on its own.
    for (i, sg) in clause_segments(text).into_iter().enumerate() {
        let mut sc = SemanticClause { index: i, text: sg.text.clone(), connector: sg.connector.clone(), ..Default::default() };
        sc.negated = clause_negated_start(&sg.text);
        sc.conditional = clause_conditional(&sg.text) || conditional_clause(&sg.text);
        let explicit = explicit_clause_kind(&sg.text);
        if i == 0 && res.is_some() && !conditional_clause(&sg.text) {
            sc.intent = res.map(intent_of_arc);
            sc.question = res.and_then(|r| r.question.clone());
        }
        if resolve_clauses && sc.intent.is_none() && explicit.is_empty() {
            let rc = ResolveContext { whole: text.to_string(), ..Default::default() };
            if let Some(cr) = resolve_local_ctx(g, &conditional_action_text(g, &sg.text), &rc) {
                sc.intent = Some(intent_of_arc(&cr));
                sc.question = cr.question.clone();
            }
        }
        if sc.question.is_none() && (explicit == SEM_QUESTION || (i == 0 && f.question.is_some())) {
            sc.question = parse_question(&sg.text, "", "");
        }
        sc.kind = if !explicit.is_empty() {
            explicit
        } else if sc.question.is_some() {
            SEM_QUESTION.to_string()
        } else if sc.intent.is_some() && !sc.negated {
            SEM_COMMAND.to_string()
        } else if !leading_action_word(&sg.text).is_empty() && !sc.negated {
            // "type ls": a command whose target is only the context of the
            // task ("open a terminal, type ls").
            SEM_COMMAND.to_string()
        } else if sc.negated {
            SEM_CONSTRAINT.to_string()
        } else if !parse_goal_mentions(&sg.text).is_empty() {
            SEM_GOAL.to_string()
        } else if !parse_references(g, &sg.text).is_empty() {
            SEM_FOLLOWUP.to_string()
        } else {
            SEM_CHAT.to_string()
        };
        f.clauses.push(sc);
    }
    if let Some(res) = res {
        f.intent = Some(intent_of_arc(res));
        if let Some(q) = &res.question {
            f.question = Some(q.clone());
        }
    } else if !f.clauses.is_empty() {
        f.intent = f.clauses[0].intent.clone();
        if f.question.is_none() {
            f.question = f.clauses[0].question.clone();
        }
    }
    if f.intent.is_some() && !f.clauses.is_empty() && f.clauses[0].intent.is_none() && !f.clauses[0].negated {
        f.clauses[0].intent = f.intent.clone();
    }
    f.kind = classify_frame(&f);
    f.elements = semantic_elements(g, &f);
    f.importance = frame_importance(&f);
    f.confidence = match res {
        Some(r) => r.confidence,
        None => match f.kind.as_str() {
            SEM_QUESTION | SEM_GOAL | SEM_REMEMBER | SEM_PREFERENCE | SEM_CONSTRAINT => 0.75,
            SEM_FEEDBACK => 0.8,
            _ => 0.5,
        },
    };
    f
}

/// intentOf copies the action and target of a resolution into the semantic
/// frame (the parameters are copied so a later change cannot leak).
pub fn intent_of(res: &Resolution) -> SemanticIntent {
    SemanticIntent {
        action_id: res.action_id.clone(),
        action_name: res.action_name.clone(),
        concept_id: res.concept_id.clone(),
        concept_name: res.concept_name.clone(),
        act_on: res.act_on.clone(),
        params: if res.params.is_empty() { HashMap::new() } else { res.params.clone() },
        confidence: res.confidence,
        negated: false,
    }
}

fn intent_of_arc(res: &Resolution) -> Arc<SemanticIntent> {
    Arc::new(intent_of(res))
}

/// classifyFrame names the message: a question asks, a command requests an
/// action, a goal/preference/constraint states something to keep, a remember
/// asks to store something, feedback judges the last task.
pub fn classify_frame(f: &SemanticFrame) -> String {
    if let Some(fb) = &f.feedback
        && fb.strong
    {
        return SEM_FEEDBACK.to_string();
    }
    if let Some(rm) = &f.remember {
        if rm.goal {
            return SEM_GOAL.to_string();
        }
        if f.intent.is_none() || rm.explicit {
            return SEM_REMEMBER.to_string();
        }
    }
    if f.question.is_some() {
        return SEM_QUESTION.to_string();
    }
    // A stated goal ("my goal is ...", "I want to organize ...", "later I
    // need to ...", "every morning ...") is something to keep, not a command
    // to do now, whatever words the resolver matched in it.
    if goal_statement(f) {
        return SEM_GOAL.to_string();
    }
    // A message whose first clause states something to keep (a preference, a
    // constraint, a goal, an explicit remember) is that, even where the words
    // also resolve to some action.
    if let Some(first) = f.clauses.first() {
        if matches!(first.kind.as_str(), SEM_FEEDBACK | SEM_REMEMBER | SEM_PREFERENCE | SEM_CONSTRAINT | SEM_GOAL | SEM_QUESTION | SEM_COMMAND) {
            return first.kind.clone();
        }
    }
    if f.intent.is_some() && !clause_negated_start(&f.text) {
        return SEM_COMMAND.to_string();
    }
    if !f.constraints.is_empty() {
        return SEM_CONSTRAINT.to_string();
    }
    if !f.preferences.is_empty() {
        return SEM_PREFERENCE.to_string();
    }
    if !f.goals.is_empty() {
        return SEM_GOAL.to_string();
    }
    if !f.refs.is_empty() {
        return SEM_FOLLOWUP.to_string();
    }
    SEM_CHAT.to_string()
}

/// explicitClauseKind classifies a clause that must not be resolved into a
/// desktop action whatever its words match: feedback, a remember request, a
/// question, a prohibition, an explicitly declared goal, a preference.
pub fn explicit_clause_kind(text: &str) -> String {
    if let Some(fb) = parse_feedback(text)
        && fb.strong
    {
        return SEM_FEEDBACK.to_string();
    }
    if let Some(rm) = parse_remember(text) {
        return if rm.goal { SEM_GOAL.to_string() } else { SEM_REMEMBER.to_string() };
    }
    if parse_question(text, "", "").is_some() {
        return SEM_QUESTION.to_string();
    }
    if clause_negated_start(text) {
        return SEM_CONSTRAINT.to_string();
    }
    for gm in parse_goal_mentions(text) {
        if goal_mention_is_statement(&gm) {
            return SEM_GOAL.to_string();
        }
    }
    if !parse_preference_mentions(text).is_empty() {
        return SEM_PREFERENCE.to_string();
    }
    String::new()
}

/// goalStatement reports whether the message states a goal to keep rather
/// than a command to do now.
pub fn goal_statement(f: &SemanticFrame) -> bool {
    f.goals.iter().any(goal_mention_is_statement)
}

/// goalMentionIsStatement reports whether a goal mention is a statement, not
/// an immediate request: an explicit goal ("my goal is ..."), a later or
/// recurring one, or a wish whose verb is not something the engine can do.
pub fn goal_mention_is_statement(gm: &GoalMention) -> bool {
    if gm.stated || gm.recurring || gm.horizon == "later" || gm.horizon == "recurring" {
        return true;
    }
    gm.kind == GOAL_SHORT_TERM && leading_action_word(&gm.text).is_empty()
}

// ---- tokenization --------------------------------------------------------------
//
/// cstart is where a whole match begins (Go's `m[0]`).
fn cstart(m: &regex::Captures) -> usize {
    m.get(0).map_or(0, |g| g.start())
}

/// cend is where a whole match ends (Go's `m[1]`).
fn cend(m: &regex::Captures) -> usize {
    m.get(0).map_or(0, |g| g.end())
}

/// A byte span of a string (start, end).
#[derive(Clone, Copy, Debug)]
struct Span {
    start: usize,
    end: usize,
}

/// semTokens splits a message into words while keeping paths, quoted literals
/// and key combinations whole, and records where each token sits in the text.
pub fn sem_tokens(g: &Graph, text: &str) -> Vec<SemToken> {
    let lower = text.to_lowercase();
    let vocab = vocabulary(g);
    let mut literals: Vec<Span> = Vec::new();
    let mut lits: Vec<SemToken> = Vec::new();
    // Quoted text: the content (without the quotes) is one token.
    for m in QUOTED.captures_iter(&lower) {
        let g1 = m.get(1).map(|g| (g.start(), g.end()));
        let g2 = m.get(2).map(|g| (g.start(), g.end()));
        let Some((s, e)) = g1.filter(|(s, e)| e > s).or_else(|| g2.filter(|(s, e)| e > s)) else {
            continue;
        };
        literals.push(Span { start: cstart(&m), end: cend(&m) });
        lits.push(SemToken { text: text.get(s..e).unwrap_or_default().to_string(), start: s, end: e, kind: TOK_QUOTED.to_string(), ..Default::default() });
    }
    // Explicit paths ("in /tmp", "in Documents") are one token.
    for m in RE_EXPLICIT_PATH.captures_iter(text) {
        let Some((s, e)) = m.get(1).map(|g| (g.start(), g.end())) else {
            continue;
        };
        if e <= s {
            continue;
        }
        literals.push(Span { start: s, end: e });
        lits.push(SemToken { text: text[s..e].to_string(), start: s, end: e, kind: TOK_PATH.to_string(), ..Default::default() });
    }
    // A website address ("kernel.org", "https://example.com/x",
    // "http://127.0.0.1:8001/") is one token: the words (and numbers) its
    // address is made of are not words of the sentence.
    for re in [&*RE_SITE_IP, &*RE_SITE_HOST_PORT, &*RE_SITE_DOMAIN] {
        for loc in re.find_iter(text) {
            let raw = &text[loc.start()..loc.end()];
            if site_domain_in(raw).is_none() {
                continue;
            }
            let covered = literals.iter().any(|l| loc.start() < l.end && loc.end() > l.start);
            if covered {
                continue;
            }
            literals.push(Span { start: loc.start(), end: loc.end() });
            lits.push(SemToken { text: raw.to_string(), start: loc.start(), end: loc.end(), kind: TOK_DOMAIN.to_string(), ..Default::default() });
        }
    }
    let inside = |s: usize, e: usize| literals.iter().any(|l| s < l.end && e > l.start);
    let mut all: Vec<SemToken> = Vec::new();
    for loc in WORD_SPLIT.find_iter(&lower) {
        if inside(loc.start(), loc.end()) {
            continue;
        }
        let raw = &lower[loc.start()..loc.end()];
        let mut tok = SemToken { text: text.get(loc.start()..loc.end()).unwrap_or_default().to_string(), start: loc.start(), end: loc.end(), kind: TOK_WORD.to_string(), ..Default::default() };
        if tok.text.is_empty() {
            tok.text = raw.to_string();
        }
        let kn = key_name(raw);
        if raw.contains('+') || kn.is_some_and(is_modifier_key) || kn.is_some() {
            if normalize_key(raw).is_some() {
                tok.kind = TOK_KEY.to_string();
            }
        }
        if pixel_count(raw).is_some() {
            tok.kind = TOK_NUMBER.to_string();
        }
        if tok.kind == TOK_WORD {
            tok.lemma = lemmatize(raw, &vocab);
        }
        if tok.lemma.is_empty() {
            tok.lemma = raw.to_string();
        }
        all.push(tok);
    }
    all.extend(lits);
    all.sort_by(|a, b| a.start.cmp(&b.start).then(a.end.cmp(&b.end)));
    // Give each token its index; mark tokens under a negation.
    for (i, t) in all.iter_mut().enumerate() {
        t.index = i;
    }
    // Mark the tokens of a leading negation ("don't close the terminal") and
    // the verb right after any negation word.
    if RE_NEG_START.is_match(&lower) {
        for (i, t) in all.iter_mut().enumerate() {
            if i <= 2 {
                t.negated = true;
            }
        }
    }
    for i in 0..all.len() {
        let w = all[i].text.to_lowercase();
        if matches!(w.as_str(), "not" | "never" | "don't" | "dont" | "without" | "no") {
            for j in i + 1..all.len() {
                if j <= i + 3 {
                    all[j].negated = true;
                }
            }
        }
    }
    all
}

// ---- negations and conditions --------------------------------------------------

static RE_NEGATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:do\s+not|don'?t|never|must\s+not|mustn'?t|should\s+not|shouldn'?t|cannot|can'?t|could\s+not|won'?t|will\s+not)\s+([a-z0-9']+(?:\s+[a-z0-9']+){0,4})").expect("static regex")
});
static RE_NEG_START: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:no,?\s*)?(?:please\s+)?(?:never|do\s+not|don'?t|must\s+not|mustn'?t|should\s+not|shouldn'?t|cannot|can'?t|you\s+(?:must\s+not|shouldn'?t|can'?t|don'?t))\b")
        .expect("static regex")
});
static RE_COND_START: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:if|when|whenever|unless|while|as\s+soon\s+as)\b\s*(.+)$").expect("static regex"));

/// negationsOf lists the phrases a message negates ("don't close the
/// terminal" → "close the terminal").
pub fn negations_of(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for m in RE_NEGATION.captures_iter(text) {
        let p = m.get(1).map_or("", |g| g.as_str()).trim().to_lowercase();
        let p = p.trim_end_matches(['.', ',', ';', ':', '!', '?']);
        if !p.is_empty() {
            out.push(p.to_string());
        }
    }
    out
}

/// clauseNegatedStart reports whether a clause opens with a prohibition
/// ("don't close the terminal", "never install edge"): such a clause states a
/// limit, it is not a request to act.
pub fn clause_negated_start(text: &str) -> bool {
    RE_NEG_START.is_match(text.trim())
}

/// clauseConditional reports whether a clause is a condition ("if the
/// terminal is open ...").
pub fn clause_conditional(text: &str) -> bool {
    RE_COND_START.is_match(text.trim())
}

// ---- goals, preferences, constraints, remember, feedback -----------------------

static RE_GOAL_EXPLICIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:my|our|the|main|primary|big|long[- ]term|short[- ]term)\s+(?:(?:long|short)[- ]term\s+)?goals?\s+(?:is|are|:)\s*(.+)$").expect("static regex")
});
static RE_REMEMBER_TO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:please\s+)?(?:remember|don'?t\s+forget|do\s+not\s+forget|make\s+sure|be\s+sure)\s+to\s+(.+)$").expect("static regex")
});
static RE_REMIND_ME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:please\s+)?remind\s+me\s+to\s+(.+)$").expect("static regex"));
static RE_LATER_GOAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:later|afterwards|after\s+that|someday|eventually|tomorrow|in\s+the\s+future|soon|next\s+week|when\s+i\s+have\s+time)\b[^.;]*?\b(?:i\s+(?:want|need|have|will|plan|would\s+like|'d\s+like)|i'll|i\s+will)\s+(?:to\s+)?(.+)$")
        .expect("static regex")
});
static RE_WANT_GOAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:i\s+(?:really\s+)?(?:want|need|have|plan|intend|hope|wish|would\s+like|'d\s+like|am\s+trying|'m\s+trying|am\s+going|'m\s+going)\s+to|i\s+must|i\s+should|i\s+will|i'll|i\s+have\s+to)\s+(.+)$")
        .expect("static regex")
});
static RE_RECURRING_GOAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:from\s+now\s+on|every\s+time|each\s+time|every\s+(?:day|morning|evening|night|week|month|year|hour|monday|tuesday|wednesday|thursday|friday|saturday|sunday)|daily|weekly|monthly|regularly)\b[,:]?\s*(?:i\s+(?:want|need|will|plan)|i'll|i\s+will|please\s+)?(?:to\s+)?(.+)$")
        .expect("static regex")
});

/// parseGoalMentions reads the goals a message states: explicit goal
/// statements, "I want/need/plan to ...", "remember to ...", "later I ...",
/// and recurring wishes ("every day ...", "from now on ...").
pub fn parse_goal_mentions(text: &str) -> Vec<GoalMention> {
    let t = text.trim();
    if t.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<GoalMention> = Vec::new();
    let low_text = t.to_lowercase();
    if let Some(m) = RE_GOAL_EXPLICIT.captures(t) {
        let (m0, m2, m3) = (cstart(&m), m.get(1).map_or(0, |g| g.start()), m.get(1).map_or(0, |g| g.end()));
        let kind = if t[m0..m2].to_lowercase().contains("short") { GOAL_SHORT_TERM } else { GOAL_LONG_TERM };
        let horizon = if low_text.contains("now") || low_text.contains("today") { "now" } else { "later" };
        let phrase = &t[m2..m3];
        add_goal_mention(&mut out, phrase, kind, horizon, has_frequency_cue(phrase), true, 0.75, Some((m2, m3)));
    }
    if let Some(m) = RE_RECURRING_GOAL.captures(t) {
        let (m2, m3) = (m.get(1).map_or(0, |g| g.start()), m.get(1).map_or(0, |g| g.end()));
        add_goal_mention(&mut out, &t[m2..m3], GOAL_LONG_TERM, "recurring", true, false, 0.65, Some((m2, m3)));
    }
    if let Some(m) = RE_LATER_GOAL.captures(t) {
        let (m2, m3) = (m.get(1).map_or(0, |g| g.start()), m.get(1).map_or(0, |g| g.end()));
        add_goal_mention(&mut out, &t[m2..m3], GOAL_SHORT_TERM, "later", false, false, 0.55, Some((m2, m3)));
    }
    if let Some(m) = RE_REMEMBER_TO.captures(t) {
        let m0 = cstart(&m);
        let (m2, m3) = (m.get(1).map_or(0, |g| g.start()), m.get(1).map_or(0, |g| g.end()));
        let phrase = &t[m2..m3];
        let (kind, horizon, recurring) = if has_frequency_cue(phrase) || has_frequency_cue(&t[..m0]) { (GOAL_LONG_TERM, "recurring", true) } else { (GOAL_SHORT_TERM, "later", false) };
        add_goal_mention(&mut out, phrase, kind, horizon, recurring, false, 0.7, Some((m2, m3)));
    }
    if let Some(m) = RE_REMIND_ME.captures(t) {
        let (m2, m3) = (m.get(1).map_or(0, |g| g.start()), m.get(1).map_or(0, |g| g.end()));
        let phrase = &t[m2..m3];
        let (kind, horizon, recurring) = if has_frequency_cue(phrase) { (GOAL_LONG_TERM, "recurring", true) } else { (GOAL_SHORT_TERM, "later", false) };
        add_goal_mention(&mut out, phrase, kind, horizon, recurring, false, 0.65, Some((m2, m3)));
    }
    if let Some(m) = RE_WANT_GOAL.captures(t) {
        let (m2, m3) = (m.get(1).map_or(0, |g| g.start()), m.get(1).map_or(0, |g| g.end()));
        let phrase = &t[m2..m3];
        let (kind, horizon, recurring) = if has_frequency_cue(&format!("{} {}", &t[..m2], phrase)) {
            (GOAL_LONG_TERM, "recurring", true)
        } else if has_future_cue(&format!("{} {}", &t[..m2], phrase)) {
            (GOAL_SHORT_TERM, "later", false)
        } else {
            (GOAL_SHORT_TERM, "now", false)
        };
        let prio = if has_urgency_cue(t) { 0.8 } else { 0.55 };
        // "I want to open firefox" is a request; "I want to organize my
        // files" is a wish whose verb the engine does not know: the latter
        // is a goal statement, not a command to map to something else.
        let stated = leading_action_word(phrase).is_empty();
        add_goal_mention(&mut out, phrase, kind, horizon, recurring, stated, prio, Some((m2, m3)));
    }
    // A plain frequency statement ("open the calendar every morning") is a
    // recurring goal as well.
    if out.is_empty() && has_frequency_cue(t) && has_action_word(t) && let Some(m) = RE_RECURRING_GOAL.captures(t) {
        let (m2, m3) = (m.get(1).map_or(0, |g| g.start()), m.get(1).map_or(0, |g| g.end()));
        add_goal_mention(&mut out, &t[m2..m3], GOAL_LONG_TERM, "recurring", true, false, 0.6, Some((m2, m3)));
    }
    out
}

/// add_goal_mention adds a goal mention, trimming its phrase and collapsing
/// repeated mentions of the same phrase onto one (the stronger reading wins).
fn add_goal_mention(out: &mut Vec<GoalMention>, phrase: &str, kind: &str, horizon: &str, recurring: bool, stated: bool, priority: f64, m: Option<(usize, usize)>) {
    let phrase = clean_goal_phrase(phrase);
    if phrase.is_empty() {
        return;
    }
    let span = m.map(|(a, b)| [a as i64, b as i64]).unwrap_or([0, 0]);
    // Repeated mentions of the same phrase collapse to one.
    let low = phrase.to_lowercase();
    for o in out.iter_mut() {
        if o.text.to_lowercase() == low {
            if o.kind == GOAL_LONG_TERM || kind == GOAL_LONG_TERM {
                o.kind = GOAL_LONG_TERM.to_string();
            }
            if priority > o.priority {
                o.priority = priority;
            }
            o.recurring = o.recurring || recurring;
            o.stated = o.stated || stated;
            return;
        }
    }
    out.push(GoalMention { text: phrase, kind: kind.to_string(), horizon: horizon.to_string(), recurring, stated, priority, span });
}

/// cleanGoalPhrase trims a goal phrase: leading "to", trailing punctuation.
pub fn clean_goal_phrase(p: &str) -> String {
    let mut p = p.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
    let mut low = p.to_lowercase();
    for lead in ["to ", "that ", "this "] {
        if low.starts_with(lead) {
            p = p[lead.len()..].trim().to_string();
            low = p.to_lowercase();
        }
    }
    p.trim().trim_end_matches(['.', ',', ';', ':', '!', '?']).to_string()
}

static RE_FREQUENCY_CUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:every\s+(?:day|morning|evening|night|week|month|year|hour|monday|tuesday|wednesday|thursday|friday|saturday|sunday|weekday|weekend)|each\s+(?:day|morning|evening|night|week|month|monday|tuesday|wednesday|thursday|friday|saturday|sunday)|daily|weekly|monthly|regularly|from\s+now\s+on|every\s+time|each\s+time)\b")
        .expect("static regex")
});

/// hasFrequencyCue reports whether a text says how often something is to
/// happen ("every day", "from now on").
pub fn has_frequency_cue(text: &str) -> bool {
    RE_FREQUENCY_CUE.is_match(text)
}

/// hasFutureCue reports whether a text defers something to later ("later",
/// "tomorrow", "next week").
pub fn has_future_cue(text: &str) -> bool {
    let low = text.to_lowercase();
    ["later", "someday", "eventually", "tomorrow", "in the future", "next week", "soon", "when i have time", "afterwards", "after that"]
        .iter()
        .any(|w| low.contains(w))
}

/// hasUrgencyCue reports whether a text insists on now ("urgent", "asap",
/// "right now").
pub fn has_urgency_cue(text: &str) -> bool {
    let low = format!(" {} ", text.to_lowercase());
    [" urgent ", " asap ", " immediately ", " critical ", " important ", " must ", " right now ", " first thing "]
        .iter()
        .any(|w| low.contains(w))
}

/// hasActionWord reports whether a text carries a word that names a goal
/// the engine knows.
pub fn has_action_word(text: &str) -> bool {
    let actions = action_words();
    for w in WORD_SPLIT.find_iter(&text.to_lowercase()) {
        let w = w.as_str();
        if actions.contains(w) || actions.contains(&lemmatize(w, actions)) {
            return true;
        }
    }
    false
}

static RE_PREF_PREFER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:i|we)\s+(?:would\s+)?(?:prefer|favor|favour|would\s+rather|'d\s+rather)\s+(?:to\s+)?(.+?)(?:\s+(?:over|instead\s+of|rather\s+than)\s+(.+))?$").expect("static regex")
});
static RE_PREF_LIKE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:i|we)\s+(?:really\s+)?(?:like|love)\s+(.+)$").expect("static regex"));
static RE_PREF_DISLIKE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:i|we)\s+(?:really\s+)?(?:don'?t\s+like|do\s+not\s+like|dislike|hate|avoid)\s+(.+)$").expect("static regex"));
static RE_PREF_DEFAULT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:use|open|choose|default\s+to|set)\s+(.+?)\s+(?:by\s+default|as\s+(?:the\s+)?default)\b").expect("static regex")
});
static RE_PREF_ALWAYS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:always|from\s+now\s+on,?\s*(?:please\s+)?(?:use|open|choose|prefer)|please\s+always\s+use)\s+(.+?)(?:\s+(?:instead|by\s+default))?$").expect("static regex")
});

fn add_preference_mention(out: &mut Vec<PreferenceMention>, kind: &str, value: &str, alt: &str, strength: f64, full: &str) {
    let value = value.trim().trim_end_matches(['.', ',', ';', ':', '!', '?']).trim_matches(|c| c == '"' || c == '\'').trim().to_string();
    if value.is_empty() {
        return;
    }
    if out.iter().any(|p| equal_fold(&p.value, &value) && p.kind == kind) {
        return;
    }
    out.push(PreferenceMention { text: full.to_string(), kind: kind.to_string(), value, alternative: alt.trim().to_string(), strength });
}

/// parsePreferenceMentions reads the preferences a message states.
pub fn parse_preference_mentions(text: &str) -> Vec<PreferenceMention> {
    let t = text.trim();
    if t.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let g = |m: &regex::Captures, i: usize| m.get(i).map_or(String::new(), |g| g.as_str().to_string());
    if let Some(m) = RE_PREF_DISLIKE.captures(t) {
        add_preference_mention(&mut out, "dislike", &g(&m, 1), "", 0.7, &m[0]);
    } else if let Some(m) = RE_PREF_PREFER.captures(t) {
        add_preference_mention(&mut out, "prefer", &g(&m, 1), &g(&m, 2), 0.65, &m[0]);
    }
    if let Some(m) = RE_PREF_DEFAULT.captures(t) {
        add_preference_mention(&mut out, "default", &g(&m, 1), "", 0.9, &m[0]);
    }
    if let Some(m) = RE_PREF_ALWAYS.captures(t) {
        add_preference_mention(&mut out, "always", &g(&m, 1), "", 0.9, &m[0]);
    }
    if out.is_empty() && let Some(m) = RE_PREF_LIKE.captures(t) {
        add_preference_mention(&mut out, "like", &g(&m, 1), "", 0.5, &m[0]);
    }
    out
}

static RE_PROHIBIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:no,?\s*)?(?:please\s+)?(?:never|do\s+not|don'?t|must\s+not|mustn'?t|should\s+not|shouldn'?t|cannot|can'?t|you\s+(?:must\s+not|shouldn'?t|can'?t|don'?t))\s+(.+)$")
        .expect("static regex")
});
pub static RE_WITHOUT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bwithout\s+(?:ever\s+)?((?:closing|opening|deleting|removing|touching|changing|moving|stopping|installing|uninstalling|killing|restarting)\b.*)$")
        .expect("static regex")
});

/// gerundAction maps a gerund ("closing") onto the action verb it names.
fn gerund_action(word: &str) -> Option<&'static str> {
    Some(match word {
        "closing" => "close",
        "opening" => "open",
        "deleting" => "delete",
        "removing" => "remove",
        "touching" => "touch",
        "changing" => "change",
        "moving" => "move",
        "stopping" => "stop",
        "installing" => "install",
        "uninstalling" => "uninstall",
        "killing" => "kill",
        "restarting" => "restart",
        _ => return None,
    })
}

/// parseConstraintMentions reads prohibitions ("never close the terminal",
/// "don't touch my files") and limits ("close all windows without closing the
/// terminal"). When `resolve` is true the constrained action and object are
/// resolved with the local resolver, so the constraint can be matched against
/// a request later.
pub fn parse_constraint_mentions(g: &Graph, text: &str, resolve: bool) -> Vec<ConstraintMention> {
    let t = text.trim();
    if t.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<ConstraintMention> = Vec::new();
    if let Some(m) = RE_PROHIBIT.captures(t) {
        let rest = m.get(1).map_or("", |g| g.as_str()).trim();
        if !rest.is_empty() {
            let mut cm = ConstraintMention { text: t.to_string(), kind: "prohibition".to_string(), object: rest.to_string(), ..Default::default() };
            let low = t.to_lowercase();
            if t[..m.get(1).map_or(0, |g| g.start())].to_lowercase().contains("never") || low.contains("from now on") || low.contains("always") {
                cm.strict = true;
            }
            if resolve && let Some(res) = resolve_local_ctx(g, rest, &ResolveContext::default()) {
                cm.action_id = res.action_id.clone();
                cm.action = res.action_name.clone();
                cm.concept_id = res.concept_id.clone();
                if !res.concept_name.is_empty() {
                    cm.object = res.concept_name.clone();
                }
            }
            out.push(cm);
        }
    }
    if let Some(m) = RE_WITHOUT.captures(t) {
        let mut phrase = m.get(1).map_or("", |g| g.as_str()).trim().to_string();
        let fields: Vec<&str> = phrase.split_whitespace().collect();
        if let Some((first, tail)) = fields.split_first() {
            let rest = tail.join(" ");
            if let Some(mapped) = gerund_action(&first.to_lowercase()) {
                phrase = format!("{mapped} {}", rest.trim()).trim().to_string();
            }
        }
        if !phrase.is_empty() {
            let mut cm = ConstraintMention { text: t.to_string(), kind: "without".to_string(), object: phrase.clone(), ..Default::default() };
            if resolve && let Some(res) = resolve_local_ctx(g, &phrase, &ResolveContext::default()) {
                cm.action_id = res.action_id.clone();
                cm.action = res.action_name.clone();
                cm.concept_id = res.concept_id.clone();
                if !res.concept_name.is_empty() {
                    cm.object = res.concept_name.clone();
                }
            }
            // Avoid a duplicate when the prohibition already captured it.
            let dup = out.iter().any(|c| !c.action_id.is_empty() && c.action_id == cm.action_id && c.concept_id == cm.concept_id);
            if !dup {
                out.push(cm);
            }
        }
    }
    out
}

static RE_REMEMBER_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:please\s+|hey\s+)?(?:remember|keep\s+in\s+mind|note\s+that|note|memori[sz]e|store)\b[\s,:]*(?:that\s+|this\s+|this:\s*)?(.+)$")
        .expect("static regex")
});
static RE_REMEMBER_GOAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:please\s+)?(?:remember|don'?t\s+forget|do\s+not\s+forget|make\s+sure|be\s+sure)\s+to\s+(.+)$").expect("static regex")
});
static RE_REMIND_TEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:please\s+)?remind\s+me\s+(?:to|that|about|of)\s+(.+)$").expect("static regex"));
static RE_FORGET_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:please\s+)?forget\s+(?:that\s+|about\s+|what\s+i\s+said\s+about\s+)?(.+)$").expect("static regex")
});

/// parseRemember reads an explicit request to keep something in memory (or
/// to forget it).
pub fn parse_remember(text: &str) -> Option<RememberMention> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(m) = RE_REMEMBER_GOAL.captures(t) {
        return Some(RememberMention {
            text: t.to_string(),
            value: clean_goal_phrase(m.get(1).map_or("", |g| g.as_str())),
            permanent: true,
            goal: true,
            explicit: true,
            ..Default::default()
        });
    }
    if let Some(m) = RE_REMIND_TEXT.captures(t) {
        let v = m.get(1).map_or("", |g| g.as_str()).trim().to_string();
        let low = t.to_lowercase();
        let mut goal = low.starts_with("remind me to ") || low.starts_with("remind me that i need to") || low.starts_with("remind me to");
        if !goal && v.to_lowercase().starts_with("i ") {
            goal = false;
        }
        if goal {
            return Some(RememberMention { text: t.to_string(), value: clean_goal_phrase(&v), permanent: true, goal: true, explicit: true, ..Default::default() });
        }
        return Some(RememberMention { text: t.to_string(), value: v, permanent: true, explicit: true, ..Default::default() });
    }
    if let Some(m) = RE_FORGET_TEXT.captures(t) {
        let low = t.to_lowercase();
        if !low.starts_with("forget") && !low.contains(" forget ") {
            return None;
        }
        return Some(RememberMention { text: t.to_string(), value: m.get(1).map_or("", |g| g.as_str()).trim().to_string(), forgetting: true, explicit: true, ..Default::default() });
    }
    if let Some(m) = RE_REMEMBER_TEXT.captures(t) {
        let v = m.get(1).map_or("", |g| g.as_str()).trim().to_string();
        let low = t.to_lowercase();
        let perm = !low.contains("for now") && !low.contains("temporarily") && !low.contains("for this session") && !low.contains("just for now");
        return Some(RememberMention { text: t.to_string(), value: v, permanent: perm, explicit: true, ..Default::default() });
    }
    None
}

static RE_FB_STOP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:stop(?:\s+it)?|cancel|abort|halt|freeze|hold\s+on|forget\s+it|never\s*mind)\b[\s,;:!.-]*$").expect("static regex"));
static RE_FB_RIGHT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:yes|yeah|yep|correct|right|good|great|perfect|thanks|thank\s+you|well\s+done|nice|excellent|that'?s\s+(?:right|correct)|exactly|that'?s\s+it)\b[\s,;:!.-]*$")
        .expect("static regex")
});
static RE_FB_WRONG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:no|nope|wrong|incorrect|that'?s\s+wrong|that\s+is\s+wrong|that\s+was\s+wrong|that\s+was\s+not\s+right|that'?s\s+not\s+right|that\s+is\s+not\s+right|not\s+that|you\s+(?:did|closed|opened|clicked|moved|deleted|chose|selected)\s+the\s+wrong|you\s+were\s+wrong|wrong\s+one)\b[\s,;:!.-]*(.*)$")
        .expect("static regex")
});

/// parseFeedback reads the user's judgement of what was just done, and the
/// correction they give with it ("no, the left one").
pub fn parse_feedback(text: &str) -> Option<FeedbackMention> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    if RE_FB_STOP.is_match(t) {
        return Some(FeedbackMention { text: t.to_string(), verdict: "stop".to_string(), strong: true, ..Default::default() });
    }
    if RE_FB_RIGHT.is_match(t) {
        return Some(FeedbackMention { text: t.to_string(), verdict: "right".to_string(), strong: true, ..Default::default() });
    }
    if let Some(m) = RE_FB_WRONG.captures(t) {
        let corr = m.get(1).map_or("", |g| g.as_str()).trim().to_string();
        // "no, open firefox" names a new command; "no, the left one" is a
        // correction only.
        let strong = corr.is_empty() || leading_action_word(&corr).is_empty();
        return Some(FeedbackMention { text: t.to_string(), verdict: "wrong".to_string(), correction: corr, strong, ..Default::default() });
    }
    None
}

// ---- references -----------------------------------------------------------------

/// reRefOtherSingular matches a singular noun after "the other" ("the other
/// window"): it names one instance, not "all other windows".
pub static RE_REF_OTHER_SINGULAR: LazyLock<Regex> =
       LazyLock::new(|| Regex::new(r"(?i)\bthe\s+other\s+(one|window|file|folder|tab|program|app|dialog|icon|button|menu|document)\b").expect("static regex"));
static RE_REF_OTHER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bthe\s+other\s+(one|window|file|folder|tab|program|app|dialog|icon|button|menu|document)?\b").expect("static regex"));
static RE_REF_ORDINAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bthe\s+(first|second|third|fourth|fifth|last|next|previous)\s+(one|window|file|folder|tab|program|app|dialog|icon|button|menu|document)?\b").expect("static regex"));
static RE_REF_MEMORY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:the\s+)?(window|file|folder|directory|program|app|dialog|tab|icon|button|menu|document)\s+(?:that\s+)?(?:i|you|we)\s+(?:just\s+)?(created|opened|found|closed|minimized|maximized|moved|typed|searched|used|named|called|selected)\b")
        .expect("static regex")
});
static RE_REF_DEFINITE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bthe\s+one\s+(?:on|at|in)\s+the\s+(left|right|top|bottom|middle|center|upper|lower)\b").expect("static regex"));
static RE_REF_SAME_FOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:do|apply|make|run|repeat)\s+the\s+same\s+(?:for|with|to|on)\s+(.+)$").expect("static regex"));
static RE_REF_PRONOUN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(it|its|them|they|that|this|those|these|one|ones|him|her)\b").expect("static regex"));
static RE_REF_AGAIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:again|once\s+more|repeat|the\s+same)\b").expect("static regex"));
static RE_REF_REPLACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\binstead\b").expect("static regex"));

/// ordinalWords maps an ordinal word onto its number (1 = first, -1 = last,
/// 0 = next).
fn ordinal_word(w: &str) -> i64 {
    match w {
        "first" => 1,
        "second" => 2,
        "third" => 3,
        "fourth" => 4,
        "fifth" => 5,
        "last" => -1,
        "next" => 0,
        "previous" => -2,
        _ => 0,
    }
}

/// occupied reports whether a byte span overlaps a reference already found.
fn ref_occupied(refs: &[SemReference], tokens: &[SemToken], s: usize, e: usize) -> bool {
    for r in refs {
        let (rs, re) = ref_byte_span(tokens, r.start, r.end);
        if s < re && e > rs {
            return true;
        }
    }
    false
}

/// addRef appends a reference for a byte span unless it overlaps one found
/// already; `mod` fills in what the reference points at.
fn add_ref(refs: &mut Vec<SemReference>, tokens: &[SemToken], kind: &str, span_text: &str, s: usize, e: usize, f: impl FnOnce(&mut SemReference)) {
    if e <= s || ref_occupied(refs, tokens, s, e) {
        return;
    }
    let (ts, te) = token_range(tokens, s, e);
    let mut r = SemReference { text: span_text.trim().to_string(), kind: kind.to_string(), start: ts as i64, end: te as i64, ..Default::default() };
    f(&mut r);
    refs.push(r);
}

/// parseReferences finds the phrases of a message that point at something:
/// pronouns and demonstratives, ordinals ("the second one"), "the other one",
/// "the folder I created", "the one on the left", "again", "do the same for X".
pub fn parse_references(g: &Graph, text: &str) -> Vec<SemReference> {
    let t = text.trim();
    if t.is_empty() {
        return Vec::new();
    }
    let tokens = sem_tokens(g, t);
    let mut refs: Vec<SemReference> = Vec::new();
    for m in RE_REF_OTHER.captures_iter(t) {
        let (s, e) = (cstart(&m), cend(&m));
        let g1 = m.get(1).map(|g| (g.start(), g.end()));
        let span_text = &t[s..e];
        add_ref(&mut refs, &tokens, REF_OTHER, span_text, s, e, |r| {
            if let Some((a, b)) = g1.filter(|(a, b)| b > a) {
                r.concept_id = concept_for_noun(g, &t[a..b]);
                r.hint = t[a..b].to_lowercase();
            }
        });
    }
    for m in RE_REF_ORDINAL.captures_iter(t) {
        let word = m.get(1).map_or("", |g| g.as_str()).to_lowercase();
        let g2 = m.get(2).map(|g| (g.start(), g.end()));
        if g2.is_none_or(|(a, b)| b <= a) {
            // "the second floor" is an ordinal place, not "the second one":
            // without "one"/"window" the next word says whether it refers.
            let rest = t[cend(&m)..].trim_start_matches([' ', ',', '.', ';', ':', '!', '?']).to_lowercase();
            if !rest.is_empty() {
                let next = rest.split_whitespace().next().unwrap_or("");
                if !next.is_empty() && !matches!(next, "is" | "are" | "was" | "were" | "please" | "now" | "then") {
                    continue;
                }
            }
        }
        let (s, e) = (cstart(&m), cend(&m));
        let span_text = &t[s..e];
        add_ref(&mut refs, &tokens, REF_ORDINAL, span_text, s, e, |r| {
            r.ordinal = ordinal_word(&word);
            if let Some((a, b)) = g2.filter(|(a, b)| b > a) {
                r.concept_id = concept_for_noun(g, &t[a..b]);
                r.hint = t[a..b].to_lowercase();
            }
        });
    }
    for m in RE_REF_MEMORY.captures_iter(t) {
        let noun = m.get(1).map_or("", |g| g.as_str()).to_lowercase();
        let verb = m.get(2).map_or("", |g| g.as_str()).to_lowercase();
        let (s, e) = (cstart(&m), cend(&m));
        let span_text = &t[s..e];
        add_ref(&mut refs, &tokens, REF_MEMORY, span_text, s, e, |r| {
            r.concept_id = concept_for_noun(g, &noun);
            r.hint = verb.clone();
        });
    }
    for m in RE_REF_DEFINITE.captures_iter(t) {
        let side = m.get(1).map_or("", |g| g.as_str()).to_lowercase();
        let (s, e) = (cstart(&m), cend(&m));
        let span_text = &t[s..e];
        add_ref(&mut refs, &tokens, REF_DEFINITE, span_text, s, e, |r| r.hint = side.clone());
    }
    for m in RE_REF_SAME_FOR.captures_iter(t) {
        let target = m.get(1).map_or("", |g| g.as_str()).trim().to_string();
        let (s, e) = (cstart(&m), cend(&m));
        let span_text = &t[s..e];
        add_ref(&mut refs, &tokens, REF_SAME_FOR, span_text, s, e, |r| r.target = target.clone());
    }
    for m in RE_REF_AGAIN.find_iter(t) {
        add_ref(&mut refs, &tokens, REF_AGAIN, &t[m.start()..m.end()], m.start(), m.end(), |_| {});
    }
    for m in RE_REF_REPLACE.find_iter(t) {
        add_ref(&mut refs, &tokens, REF_REPLACE, &t[m.start()..m.end()], m.start(), m.end(), |_| {});
    }
    // Pronouns and demonstratives. "this window" is a demonstrative naming the
    // window; "it" alone is a pronoun whose antecedent is outside the message.
    // "that" after remember/say/know is a conjunction, not a reference.
    static COMPLEMENTIZERS: &[&str] = &["remember", "note", "know", "think", "say", "tell", "mean", "means", "sure", "forget", "believe", "hope", "understand", "check"];
    for m in RE_REF_PRONOUN.captures_iter(t) {
        let (s, e) = (cstart(&m), cend(&m));
        if ref_occupied(&refs, &tokens, s, e) {
            continue;
        }
        let word = m.get(1).map_or("", |g| g.as_str()).to_lowercase();
        let (ti, te) = token_range(&tokens, s, e);
        let prev = if ti > 0 && ti - 1 < tokens.len() { tokens[ti - 1].lemma.to_lowercase() } else { String::new() };
        if (word == "that" || word == "this") && COMPLEMENTIZERS.contains(&prev.as_str()) {
            continue;
        }
        // Followed by a known noun: "this window", "that folder".
        let mut concept_id = String::new();
        if te < tokens.len() {
            let next = tokens[te].text.as_str();
            concept_id = concept_for_noun(g, next);
            if concept_id.is_empty() && te + 1 < tokens.len() {
                concept_id = concept_for_noun(g, &format!("{} {}", next, tokens[te + 1].text));
            }
        }
        let kind = if concept_id.is_empty() { REF_PRONOUN } else { REF_DEM };
        let span_text = &t[s..e];
        add_ref(&mut refs, &tokens, kind, span_text, s, e, |r| {
            r.concept_id = concept_id.clone();
            r.hint = word.clone();
        });
    }
    refs.sort_by(|a, b| {
        let (si, _) = ref_byte_span(&tokens, a.start, a.end);
        let (sj, _) = ref_byte_span(&tokens, b.start, b.end);
        si.cmp(&sj)
    });
    refs
}

/// tokenRange maps a byte span onto the index range of the tokens it covers.
fn token_range(tokens: &[SemToken], start: usize, end: usize) -> (usize, usize) {
    let mut s: Option<usize> = None;
    let mut e = 0usize;
    for tok in tokens {
        if tok.end > start && tok.start < end {
            if s.is_none() {
                s = Some(tok.index);
            }
            e = tok.index + 1;
        }
    }
    match s {
        None => (0, 0),
        Some(s) => (s, e),
    }
}

/// refByteSpan maps a reference's token range back onto its byte span.
fn ref_byte_span(tokens: &[SemToken], start: i64, end: i64) -> (usize, usize) {
    if start < 0 || start as usize >= tokens.len() {
        return (0, 0);
    }
    let s = tokens[start as usize].start;
    let mut end = end;
    if end <= start || end as usize > tokens.len() {
        end = start + 1;
    }
    (s, tokens[(end - 1) as usize].end)
}

/// conceptForNoun returns the taskable concept named by a noun phrase
/// ("window", "folder", "file") — the concept a reference points at when it
/// names its kind.
pub fn concept_for_noun(g: &Graph, phrase: &str) -> String {
    let phrase = phrase.trim().to_lowercase();
    if phrase.is_empty() {
        return String::new();
    }
    let idx = alias_index(g);
    if let Some(id) = idx.get(&phrase) && let Some(c) = g.get(id) && (c.taskable || c.is_object()) {
        return id.clone();
    }
    // The alias map may name a hub that is not an object (or a concept added
    // later): look for a taskable concept with this exact name.
    for c in g.concepts() {
        if equal_fold(&c.name, &phrase) && (c.taskable || c.is_object()) {
            return c.id.clone();
        }
    }
    String::new()
}

// ---- roles ---------------------------------------------------------------------

static RE_LITERAL_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:in|inside|under|at|on)\s+(?:the\s+)?((?:~/?|\.{1,2}/|/)[^\s,;]+)").expect("static regex"));
static RE_ROLE_SOURCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bfrom\s+((?:the\s+|a\s+|an\s+)?[a-z0-9_./-]+(?:\s+[a-z0-9_./-]+){0,2})").expect("static regex"));
static RE_ROLE_WITH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:with|using)\s+((?:the\s+|a\s+|an\s+)?[a-z0-9_./-]+(?:\s+[a-z0-9_./-]+){0,2})").expect("static regex"));
static RE_ROLE_TIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(in\s+\d+\s+(?:seconds?|minutes?|hours?|days?)|tomorrow(?:\s+(?:morning|afternoon|evening))?|today|tonight|later|now|every\s+(?:day|morning|evening|week|month|hour|monday|tuesday|wednesday|thursday|friday|saturday|sunday)|on\s+(?:monday|tuesday|wednesday|thursday|friday|saturday|sunday)|after\s+\w+|before\s+\w+)\b")
        .expect("static regex")
});

static MANNER_WORDS: &[&str] = &["quickly", "slowly", "carefully", "gently", "directly", "immediately", "automatically", "visibly", "quietly", "safely", "properly", "fully", "completely", "partially"];

/// paramI64 reads an integer parameter (0 when absent or not a number).
pub fn param_i64(params: &HashMap<String, Value>, key: &str) -> i64 {
    params.get(key).and_then(|v| v.as_i64()).unwrap_or(0)
}

/// semanticRoles reads the roles the words of a message play. What the
/// resolver extracted into parameters is used as is, so the roles and the
/// execution agree; what the resolver did not extract is read from the text.
pub fn semantic_roles(_g: &Graph, text: &str, tokens: &[SemToken], res: Option<&Resolution>) -> SemanticRoles {
    let mut r = SemanticRoles::default();
    let mut params: HashMap<String, Value> = HashMap::new();
    if let Some(res) = res {
        r.action = res.action_name.clone();
        r.target = res.concept_name.clone();
        if !res.concept_name.is_empty() && res.concept_name != res.action_name {
            r.targets.push(res.concept_name.clone());
        }
        params = res.params.clone();
    }
    if r.action.is_empty() {
        let w = first_action_word(text);
        if !w.is_empty() {
            r.action = w;
        }
    }
    let name = str_param(&params, "name");
    if !name.is_empty() {
        r.name = name;
    } else if res.is_some_and(|res| res.action_id == "act.create") {
        r.name = extract_create_name(text);
    }
    let path = str_param(&params, "path");
    if !path.is_empty() {
        r.path = path;
    } else if res.is_some_and(|res| res.action_id == "act.create" || res.action_id == "act.find" || res.action_id == "act.search") {
        r.path = extract_path(text);
    } else {
        // Only a literal path ("in /tmp", "under ~/notes") is a path role:
        // "on the file system icon" names a thing, not a place on disk.
        r.path = literal_path_in(text);
    }
    let query = str_param(&params, "query");
    if !query.is_empty() {
        r.query = query;
    } else if res.is_some_and(|res| res.action_id == "act.find" || res.action_id == "act.search") {
        r.query = extract_search_query(text);
    }
    let typed = str_param(&params, "text");
    if !typed.is_empty() {
        r.text = typed;
    } else {
        let q = quoted_text(text);
        if !q.is_empty() {
            r.text = q;
        }
    }
    let key = str_param(&params, "key");
    if !key.is_empty() {
        r.key = key.clone();
        let mods: Vec<&str> = params
            .get("mods")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect())
            .unwrap_or_default();
        if !mods.is_empty() {
            r.key = format!("{}+{}", mods.join("+"), key);
        }
    }
    let where_ = str_param(&params, "where");
    if !where_.is_empty() {
        r.location = where_;
    } else {
        let w = location_of(&tokenize(text));
        if !w.is_empty() {
            r.location = w;
        }
    }
    let domain = str_param(&params, "domain");
    if !domain.is_empty() {
        r.domain = domain;
    } else if let Some((d, _)) = site_domain_in(text) {
        r.domain = d;
    }
    let property = str_param(&params, "property");
    if !property.is_empty() {
        r.attribute = property;
    }
    let value = str_param(&params, "value");
    if !value.is_empty() {
        r.value = value;
    }
    let n = int_param(&params, "count");
    if n > 0 {
        r.quantity = i64::from(n);
    } else if res.is_some_and(|res| res.action_id == "act.close" || res.action_id == "act.minimize" || res.action_id == "act.open") {
        r.quantity = extract_count(&tokenize(text)) as i64;
    }
    let corner = str_param(&params, "corner");
    if !corner.is_empty() {
        r.destination = corner;
    } else {
        let c = corner_in_text(text);
        if !c.is_empty() {
            r.destination = c;
        } else if let Some(side) = towards_side(text) {
            r.destination = side;
        } else {
            let dx = param_i64(&params, "dx");
            if dx > 0 {
                r.destination = "right".to_string();
            } else if dx < 0 {
                r.destination = "left".to_string();
            }
            let dy = param_i64(&params, "dy");
            if dy > 0 {
                r.destination = "down".to_string();
            } else if dy < 0 {
                r.destination = "up".to_string();
            }
        }
    }
    // A place phrase the request names ("create a folder called work in your
    // home folder", "save the file to Documents") is the destination when
    // something is put there — not only a corner of the screen.
    if r.destination.is_empty() && !r.path.is_empty() && let Some(res) = res {
        if matches!(res.action_id.as_str(), "act.create" | "act.move" | "act.copy" | "act.save" | "act.save-as" | "act.rename" | "act.download" | "act.extract") {
            r.destination = r.path.clone();
        }
    }
    if let Some(m) = RE_ROLE_SOURCE.captures(text) {
        r.source = clean_role_phrase(m.get(1).map_or("", |g| g.as_str()));
    }
    if let Some(m) = RE_ROLE_WITH.captures(text) {
        let inst = clean_role_phrase(m.get(1).map_or("", |g| g.as_str()));
        let low = inst.to_lowercase();
        if low != "name" && low != "the name" && low != "the help" && low != "help" {
            r.instrument = inst;
        }
    }
    if let Some(m) = RE_ROLE_TIME.captures(text) {
        r.time = m.get(1).map_or("", |g| g.as_str()).trim().to_lowercase();
    }
    'manner: for w in MANNER_WORDS {
        for tok in tokens {
            if tok.lemma.eq_ignore_ascii_case(w) {
                r.manner = w.to_string();
                break 'manner;
            }
        }
    }
    if let Some(m) = RE_COND_START.captures(text) {
        r.condition = m.get(1).map_or("", |g| g.as_str()).trim().to_string();
    }
    if !r.targets.is_empty() {
        r.targets = uniq(&r.targets);
    }
    r
}

/// cleanRolePhrase trims a role phrase: trailing punctuation, a leading
/// article, and everything from the first stop word on.
pub fn clean_role_phrase(p: &str) -> String {
    let p = p.trim().trim_end_matches(['.', ',', ';', ':', '!', '?']);
    let fields: Vec<&str> = p.split_whitespace().collect();
    if fields.is_empty() {
        return String::new();
    }
    let stop = ["and", "then", "to", "in", "on", "at", "with", "from", "by", "for", "of", "or", "but", "into", "onto"];
    let mut out = Vec::new();
    for (i, f) in fields.iter().enumerate() {
        let lf = f.to_lowercase();
        if i == 0 && (lf == "the" || lf == "a" || lf == "an") {
            continue;
        }
        if stop.contains(&lf.as_str()) {
            break;
        }
        out.push(*f);
    }
    out.join(" ")
}

/// leadingActionWord returns the first content word of a phrase when it is
/// an action the engine knows ("open" in "open firefox"); "" when the phrase
/// opens with something else ("organize" in "organize my files", "the left
/// one"). Action aliases contain many side and object words ("left",
/// "files"), which say nothing about whether a phrase is a command.
pub fn leading_action_word(text: &str) -> String {
    let fillers = ["please", "can", "could", "would", "you", "i", "we", "me", "us", "it", "just", "now", "then", "also", "and", "to", "the", "a", "an", "this", "that", "my", "our", "your", "some", "any"];
    let non_verb = [
        "left", "right", "top", "bottom", "up", "down", "center", "middle", "side", "edge", "corner", "first", "second", "third", "fourth", "fifth", "last", "next", "previous", "one", "ones", "other",
        "same", "more", "less", "another", "new", "old", "all", "both", "each", "every", "them", "those", "these", "him", "her", "its",
    ];
    let actions = action_words();
    for w in WORD_SPLIT.find_iter(&text.to_lowercase()) {
        let w = w.as_str();
        if fillers.contains(&w) {
            continue;
        }
        if non_verb.contains(&w) {
            return String::new();
        }
        if actions.contains(w) {
            return w.to_string();
        }
        let lw = lemmatize(w, actions);
        if actions.contains(&lw) {
            return lw;
        }
        return String::new();
    }
    String::new()
}

/// firstActionWord returns the first word of a text that names an action the
/// engine knows (its lemma when the word is inflected).
pub fn first_action_word(text: &str) -> String {
    let actions = action_words();
    for w in WORD_SPLIT.find_iter(&text.to_lowercase()) {
        let w = w.as_str();
        if actions.contains(w) {
            return w.to_string();
        }
        let lw = lemmatize(w, actions);
        if actions.contains(&lw) && lw != w {
            return lw;
        }
    }
    String::new()
}

// ---- elements and importance ---------------------------------------------------

fn add_sem_element(out: &mut Vec<SemElement>, role: &str, text: &str, concept_id: &str, base: f64, durable: bool, whole: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let mut imp = importance_of(role, text, whole, base);
    if durable {
        imp = imp.max(0.7);
    }
    for o in out.iter_mut() {
        if o.role == role && equal_fold(&o.text, text) {
            if imp > o.importance {
                o.importance = imp;
            }
            o.durable = o.durable || durable;
            return;
        }
    }
    out.push(SemElement { role: role.to_string(), text: text.to_string(), concept_id: concept_id.to_string(), importance: round(imp, 3.0), durable });
}

/// semanticElements lists the elements of a message worth remembering, each
/// with its importance: what the user named (names, paths, queries, text,
/// values), what the message asks to keep (goals, preferences, constraints,
/// remembered facts), what was resolved (target, action), and what it refers
/// to.
pub fn semantic_elements(g: &Graph, f: &SemanticFrame) -> Vec<SemElement> {
    let mut out: Vec<SemElement> = Vec::new();
    // The resolved target and action are elements of a command (or of a
    // question about a thing); in a statement to keep ("I prefer Firefox",
    // "never install edge") the resolver's match is incidental and must not
    // be remembered as what the message was about.
    if let Some(intent) = &f.intent
        && matches!(f.kind.as_str(), SEM_COMMAND | SEM_FOLLOWUP | SEM_QUESTION)
    {
        if !intent.concept_id.is_empty()
            && let Some(c) = g.get(&intent.concept_id)
            && c.taskable
            && c.id != "display"
            && c.id != "desktop"
            && c.id != "screen"
        {
            add_sem_element(&mut out, ROLE_TARGET, &c.name, &c.id, 0.45, false, &f.text);
        }
        if !intent.action_id.is_empty() && !intent.action_name.is_empty() {
            add_sem_element(&mut out, ROLE_ACTION, &intent.action_name, &intent.action_id, 0.3, false, &f.text);
        }
    }
    let r = &f.roles;
    add_sem_element(&mut out, ROLE_NAME, &r.name, &r.target, 0.7, true, &f.text);
    add_sem_element(&mut out, ROLE_PATH, &r.path, "", 0.7, true, &f.text);
    add_sem_element(&mut out, ROLE_QUERY, &r.query, "", 0.7, true, &f.text);
    add_sem_element(&mut out, ROLE_TEXT, &r.text, "", 0.65, true, &f.text);
    add_sem_element(&mut out, ROLE_VALUE, &r.value, "", 0.55, true, &f.text);
    add_sem_element(&mut out, ROLE_ATTRIBUTE, &r.attribute, "", 0.4, false, &f.text);
    if r.quantity > 0 {
        add_sem_element(&mut out, ROLE_QUANTITY, &r.quantity.to_string(), &r.target, 0.4, false, &f.text);
    }
    add_sem_element(&mut out, ROLE_KEY, &r.key, "", 0.5, false, &f.text);
    add_sem_element(&mut out, ROLE_LOCATION, &r.location, "", 0.4, false, &f.text);
    add_sem_element(&mut out, ROLE_DESTINATION, &r.destination, "", 0.4, false, &f.text);
    add_sem_element(&mut out, ROLE_SOURCE, &r.source, "", 0.35, false, &f.text);
    add_sem_element(&mut out, ROLE_INSTRUMENT, &r.instrument, "", 0.35, false, &f.text);
    add_sem_element(&mut out, ROLE_TIME, &r.time, "", 0.45, false, &f.text);
    add_sem_element(&mut out, ROLE_MANNER, &r.manner, "", 0.25, false, &f.text);
    add_sem_element(&mut out, ROLE_CONDITION, &r.condition, "", 0.55, false, &f.text);
    for rf in &f.refs {
        add_sem_element(&mut out, ROLE_REFERENCE, &rf.text, &rf.concept_id, 0.4, false, &f.text);
    }
    for gm in &f.goals {
        add_sem_element(&mut out, ROLE_GOAL, &gm.text, "", 0.8, gm.kind == GOAL_LONG_TERM || gm.recurring, &f.text);
    }
    for pm in &f.preferences {
        add_sem_element(&mut out, ROLE_PREFERENCE, &pm.text, "", 0.8, true, &f.text);
    }
    for cm in &f.constraints {
        add_sem_element(&mut out, ROLE_CONSTRAINT, &cm.text, &cm.concept_id, 0.85, true, &f.text);
    }
    if let Some(rm) = &f.remember && !rm.value.is_empty() {
        add_sem_element(&mut out, ROLE_REMEMBER, &rm.value, "", 0.9, rm.permanent, &f.text);
    }
    if let Some(fb) = &f.feedback {
        add_sem_element(&mut out, ROLE_FEEDBACK, &fb.text, "", 0.55, false, &f.text);
    }
    if let Some(q) = &f.question && !q.about.is_empty() {
        add_sem_element(&mut out, ROLE_QUESTION, &f.text, &q.about, 0.4, false, &f.text);
    }
    if let Some(v) = &f.visual
        && !v.is_empty()
    {
        add_sem_element(&mut out, ROLE_VISUAL, &v.summary(), &f.intent_concept_id(), 0.55, false, &f.text);
    }
    out.sort_by(|a, b| b.importance.partial_cmp(&a.importance).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.role.cmp(&b.role)));
    out
}

/// importanceOf grades how much an element of a message is worth remembering.
/// A plain command word is low; what the user insists on, names literally,
/// states as a goal, preference or constraint, or asks to be remembered is
/// high.
pub fn importance_of(role: &str, text: &str, whole: &str, base: f64) -> f64 {
    let mut imp = base;
    let low = whole.to_lowercase();
    // Explicit cues: the user tells the engine this matters.
    if ["remember", "don't forget", "do not forget", "keep in mind", "important", "note that", "make sure"].iter().any(|w| low.contains(w)) {
        imp += 0.15;
    }
    let spaced = format!(" {low} ");
    if ["urgent", "asap", "immediately", "critical", "must ", "right now", "first thing"].iter().any(|w| spaced.contains(w)) {
        imp += 0.1;
    }
    // Durable cues: a preference, constraint or recurring goal.
    if ["always", "never", "from now on", "every day", "every time", "daily", "weekly", "prefer", "default", "my goal", "i want", "i need"].iter().any(|w| low.contains(w)) {
        imp += 0.08;
    }
    // The role itself speaks: a literal the user named is more important than
    // an action word.
    match role {
        ROLE_NAME | ROLE_PATH | ROLE_QUERY | ROLE_TEXT => imp += 0.1,
        ROLE_GOAL | ROLE_PREFERENCE | ROLE_CONSTRAINT | ROLE_REMEMBER => imp += 0.05,
        ROLE_FEEDBACK | ROLE_QUESTION => imp += 0.03,
        ROLE_ACTION => imp -= 0.05,
        _ => {}
    }
    // Specificity: several content words, or a quoted literal.
    let mut content = 0;
    for w in WORD_SPLIT.find_iter(&text.to_lowercase()) {
        if !is_stop_word(w.as_str()) {
            content += 1;
        }
    }
    if content >= 3 {
        imp += 0.05;
    }
    if content >= 6 {
        imp += 0.05;
    }
    if text.contains('/') || (text.contains('.') && !text.ends_with('.')) {
        imp += 0.05;
    }
    imp.clamp(0.0, 1.0)
}

/// frameImportance is the importance of the message: the most important
/// element it carries, or the weight of what kind of message it is.
pub fn frame_importance(f: &SemanticFrame) -> f64 {
    let best = f.elements.iter().map(|el| el.importance).fold(0.0f64, f64::max);
    if best > 0.0 {
        return round(best, 3.0);
    }
    match f.kind.as_str() {
        SEM_GOAL | SEM_PREFERENCE | SEM_CONSTRAINT | SEM_REMEMBER => 0.7,
        SEM_FEEDBACK => 0.5,
        SEM_QUESTION | SEM_COMMAND => 0.45,
        SEM_FOLLOWUP => 0.4,
        _ => 0.1,
    }
}

/// cornerInText finds a corner named in the raw text ("top-left", "top left",
/// "bottom right corner"): Tokenize turns the hyphen into a negation word, so
/// the corner has to be read before tokenization.
pub fn corner_in_text(text: &str) -> String {
    let low = text.to_lowercase();
    for (corner, forms) in CORNER_FORMS {
        for f in *forms {
            if format!(" {low} ").contains(&format!(" {f} ")) || low.contains(f) {
                return corner.to_string();
            }
        }
    }
    String::new()
}

impl SemanticFrame {
    /// IntentConceptID returns the concept the frame's intent is about (""
    /// when there is none).
    pub fn intent_concept_id(&self) -> String {
        let Some(intent) = &self.intent else {
            return String::new();
        };
        if !intent.act_on.is_empty() {
            return intent.act_on.clone();
        }
        intent.concept_id.clone()
    }
}

/// elementKind maps a semantic role to the kind of memory element it becomes.
pub fn element_kind(role: &str) -> &'static str {
    match role {
        ROLE_GOAL => ELEM_GOAL,
        ROLE_PREFERENCE => ELEM_PREFERENCE,
        ROLE_CONSTRAINT => ELEM_CONSTRAINT,
        ROLE_REMEMBER => ELEM_INSTRUCTION,
        ROLE_FEEDBACK => ELEM_FEEDBACK,
        ROLE_QUESTION => ELEM_QUESTION,
        ROLE_REFERENCE => ELEM_REFERENT,
        ROLE_NAME | ROLE_PATH | ROLE_QUERY | ROLE_TEXT | ROLE_VALUE => ELEM_VALUE,
        ROLE_VISUAL => ELEM_FACT,
        _ => ELEM_FACT,
    }
}

// ---- alias index for noun lookups ----------------------------------------------

/// An alias index cached for one graph: the concept count it was built at
/// and the alias → concept map.
struct AliasIndexEntry {
    count: usize,
    idx: Arc<HashMap<String, String>>,
}

static ALIAS_INDEX_CACHE: Mutex<Option<(HashMap<usize, AliasIndexEntry>, Vec<usize>)>> = Mutex::new(None);
const ALIAS_INDEX_MAX: usize = 8;

/// aliasIndex maps every alias (lower-case, normalized) of the graph to its
/// concept, built once per graph size. References name their noun in words
/// ("the other window"), so the lookup has to know what a word names.
pub fn alias_index(g: &Graph) -> Arc<HashMap<String, String>> {
    let n = g.concept_count();
    let key = g as *const Graph as usize;
    let mut guard = ALIAS_INDEX_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let (by_g, keys) = guard.get_or_insert_with(|| (HashMap::new(), Vec::new()));
    if let Some(e) = by_g.get(&key)
        && e.count == n
    {
        return e.idx.clone();
    }
    let mut idx: HashMap<String, String> = HashMap::with_capacity(n * 2);
    let mut assign = |key: &str, c: &Concept, strong: bool| {
        if key.is_empty() {
            return;
        }
        if let Some(prev) = idx.get(key) {
            if !strong {
                return;
            }
            if let Some(pc) = g.get(prev)
                && pc.taskable
                && !c.taskable
            {
                return;
            }
        }
        idx.insert(key.to_string(), c.id.clone());
    };
    for c in g.concepts() {
        assign(&c.name.to_lowercase(), &c, true);
        for a in &c.aliases {
            assign(&a.trim().to_lowercase(), &c, false);
        }
    }
    let idx = Arc::new(idx);
    if keys.len() >= ALIAS_INDEX_MAX {
        let old = keys[0];
        keys.remove(0);
        by_g.remove(&old);
    }
    by_g.insert(key, AliasIndexEntry { count: n, idx: idx.clone() });
    keys.push(key);
    idx
}

// ---- clauses -------------------------------------------------------------------

/// ClauseSegment is one clause of a request and the connective that joined it
/// to the clause before ("" for the first): "and", "then".
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClauseSegment {
    pub text: String,
    pub connector: String,
}

/// trimPlacementTail drops a trailing placement phrase ("side by side",
/// "left half", "right half", "top half", "bottom half") from a clause's
/// tokens: it says where a window goes, not what to do.
pub fn trim_placement_tail(mut toks: &[String]) -> &[String] {
    loop {
        let n = toks.len();
        if n >= 2 && toks[n - 1] == "side" && toks[n - 2] == "side" {
            toks = &toks[..n - 2];
            continue;
        }
        if n >= 2 && toks[n - 1] == "half" && matches!(toks[n - 2].as_str(), "left" | "right" | "top" | "bottom") {
            toks = &toks[..n - 2];
            continue;
        }
        return toks;
    }
}

/// clauseSegments splits a request into the tasks it names, in order, keeping
/// the connective that split them. It is the single splitter behind `Clauses`
/// and the semantic frame, so the clauses the engine executes are the
/// clauses the semantics describe.
static UI_ARROW_SPLIT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*(?:->|→|=>)\s*").expect("static regex"));
static UI_GT_SPLIT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+>\s+").expect("static regex"));
static RE_SHELL_CLAUSE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*(?:please\s+)?(?:run|execute|type|enter|echo|cat|ls|grep|find|curl|wget|mkdir|rm|cp|mv|chmod|touch|printf|write|append|save)\b")
        .expect("static regex")
});

/// saveCloseJoinRe matches a save/discard phrase joined to a close: the
/// request is one close whose answer to the "Save changes?" dialog is in it.
static SAVE_CLOSE_JOIN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:(?:discard|drop|throw away|revert)\s+(?:(?:the|my|its|these|all)\s+)?(?:changes?|edits?|text|work)|(?:save|store)(?:\s+(?:(?:the|my|its)\s+)?(?:file|document|changes?|it|them|everything))?)\s+(?:(?:and|then|before)\s+)?(?:(?:and|then)\s+)?(?:close|closing|quit|exit)\b")
        .expect("static regex")
});

/// startsShellVerb reports whether a clause opens with a shell command or a
/// program used as a verb ("ping 9.9.9.9", "grep asdf", "git status").
pub fn starts_shell_verb(text: &str) -> bool {
    if is_question_clause(text) {
        return false;
    }
    let f: Vec<&str> = text.trim().split_whitespace().collect();
    if f.is_empty() {
        return false;
    }
    is_shell_verb_program(&f[0].trim_matches(['"', '\'']).to_lowercase())
}

/// isQuestionClause reports whether a clause is a question sentence ("which
/// tab is active?", "which window is active?"): never a shell command, even
/// when it opens with a word that is also a program ("which").
pub fn is_question_clause(text: &str) -> bool {
    let t = text.trim();
    if t.ends_with('?') || re_question_start().is_match(t) {
        return true;
    }
    let low = t.to_lowercase();
    let f: Vec<&str> = low.split_whitespace().collect();
    if f.is_empty() {
        return true;
    }
    question_words().contains(&f[0].trim_matches(['"', ',', '.', '!']))
}

/// splitNavigationArrows turns a UI navigation arrow into the step join:
/// "applications menu -> settings", "applications menu → settings",
/// "applications menu > settings" are "open applications menu" then
/// "settings". A shell redirection ("echo hi > /root/x") is left alone.
pub fn split_navigation_arrows(text: &str) -> String {
    if RE_SHELL_CLAUSE.is_match(text) {
        return text.to_string();
    }
    let out = UI_ARROW_SPLIT_RE.replace_all(text, " then ").into_owned();
    if RE_SHELL_CLAUSE.is_match(&out) || out.contains(['|', '&', ';', '$', '`']) {
        return out;
    }
    let mut last = 0usize;
    let mut b = String::new();
    for loc in UI_GT_SPLIT_RE.find_iter(&out) {
        let next = loc.end();
        if next < out.len() && matches!(out.as_bytes()[next], b'>' | b'&' | b'|' | b'/' | b'~' | b'$') {
            continue;
        }
        b.push_str(&out[last..loc.start()]);
        b.push_str(" then ");
        last = loc.end();
    }
    if last == 0 {
        return out;
    }
    b.push_str(&out[last..]);
    b
}


/// CREATE_WITH_THING_RE matches "create/make ... with a file/folder ..." —
/// the "with a <file>" is a second thing to make inside the first, not part
/// of the first thing's name (BUG 3: "create a folder called alpha with a
/// file notes.txt in it" made one folder named "alpha with a file notes.txt
/// in it"). Group 1 is the first clause; the "with" that follows is the split.
static CREATE_WITH_THING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(\b(?:create|make|add)\b[^,;]*?)\s+\bwith\s+((?:a|an|the|one)?\s*(?:file|folder|directory|subfolder|subdirectory)\b)").expect("static regex")
});

/// The phrases kept whole when a request is split into clauses (the words
/// joined by "and" inside them are not two tasks).
const PROTECTED_PHRASES: [&str; 6] =
    ["drag and drop", "copy and paste", "cut and paste", "back and forth", "give and take", "find and replace"];

/// The case-insensitive literal matcher of a protected phrase, compiled once
/// per phrase (compiling it per call made splitting a request into clauses the
/// most expensive part of the semantic frame).
fn protected_re(p: &str) -> Arc<Regex> {
    static DEFAULTS: LazyLock<Vec<(String, Arc<Regex>)>> = LazyLock::new(|| {
        PROTECTED_PHRASES
            .iter()
            .map(|s| {
                (
                    (*s).to_string(),
                    Arc::new(Regex::new(&format!("(?i){}", regex::escape(s))).expect("quoted regex")),
                )
            })
            .collect()
    });
    static EXTRA: Mutex<Option<std::collections::HashMap<String, Arc<Regex>>>> = Mutex::new(None);
    for (s, re) in DEFAULTS.iter() {
        if s == p {
            return re.clone();
        }
    }
    let mut guard = EXTRA.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(std::collections::HashMap::new);
    map.entry(p.to_string())
        .or_insert_with(|| Arc::new(Regex::new(&format!("(?i){}", regex::escape(p))).expect("quoted regex")))
        .clone()
}

pub fn clause_segments(text: &str) -> Vec<ClauseSegment> {
    let text = split_navigation_arrows(text);
    let text = protect_key_joins(&text);
    let mut protected: Vec<String> = PROTECTED_PHRASES.iter().map(|s| s.to_string()).collect();
    // "discard the changes and close the editor", "save and close the editor",
    // "save the file then quit": the first part is the answer to the editor's
    // "Save changes?" dialog the close will raise — one close, not a step
    // that "discards" or "saves" on its own.
    for m in SAVE_CLOSE_JOIN_RE.find_iter(&text) {
        protected.push(m.as_str().to_string());
    }
    // Replace protected phrases case-insensitively while preserving original text.
    let mut work = text.clone();
    let mut orig_saved: Vec<String> = vec![String::new(); protected.len()];
    for (i, p) in protected.iter().enumerate() {
        let re = protected_re(p);
        if !re.is_match(&work) {
            continue;
        }
        let mut saved = String::new();
        work = re
            .replace_all(&work, |caps: &regex::Captures| {
                saved = caps.get(0).map_or(String::new(), |g| g.as_str().to_string());
                format!("\x00{i}\x00")
            })
            .into_owned();
        orig_saved[i] = saved;
    }
    // "create a folder called alpha with a file notes.txt in it": the "with
    // a file ... in it" names a second thing to make inside the first — two
    // steps ("create a folder called alpha", "create a file notes.txt in
    // it"), not one folder named with the whole phrase (BUG 3). The "with"
    // is turned into the conjunction the splitter cuts on.
    if CREATE_WITH_THING_RE.is_match(&work) {
        work = CREATE_WITH_THING_RE
            .replace_all(&work, |caps: &regex::Captures| {
                let head = caps.get(1).map_or("", |g| g.as_str()).trim();
                let tail = caps.get(2).map_or("", |g| g.as_str()).trim();
                format!("{head} and {tail}")
            })
            .into_owned();
    }
    // Two windows placed together are one task: "tile the terminal and the
    // file manager side by side", "move the calculator and the terminal to
    // the left half" — the "and" joins the two things placed, not two tasks.
    // The whole placement is kept as one piece so the splitter does not cut
    // it.
    let mut placements: Vec<String> = Vec::new();
    work = PLACEMENT_AND_RE
        .replace_all(&work, |caps: &regex::Captures| {
            placements.push(caps.get(0).map_or(String::new(), |g| g.as_str().to_string()));
            format!("\x00p{}\x00", placements.len() - 1)
        })
        .into_owned();
    let mut parts: Vec<String> = Vec::new();
    let mut seps: Vec<String> = Vec::new();
    let mut prev = 0usize;
    for loc in CLAUSE_SPLIT.find_iter(&work) {
        parts.push(work[prev..loc.start()].to_string());
        let conn = work[loc.start()..loc.end()].trim().to_lowercase();
        let conn = match conn.as_str() {
            ";" | "," => "then",
            "and then" | "and" => "and",
            _ => &conn,
        };
        seps.push(conn.to_string());
        prev = loc.end();
    }
    parts.push(work[prev..].to_string());
    for part in parts.iter_mut() {
        for (j, p) in protected.iter().enumerate() {
            let repl = if orig_saved[j].is_empty() { p.clone() } else { orig_saved[j].clone() };
            *part = part.replace(&format!("\x00{j}\x00"), &repl);
        }
        for (j, pl) in placements.iter().enumerate() {
            *part = part.replace(&format!("\x00p{j}\x00"), pl);
        }
        // A clause may still start with its conjunction ("then close it").
        *part = part.trim().trim_start_matches([' ', ',', ';']).trim().to_string();
        let mut lower = part.to_lowercase();
        for lead in ["then ", "and ", "afterwards ", "after that ", "also ", "next "] {
            if lower.starts_with(lead) {
                *part = part[lead.len()..].trim().to_string();
                lower = part.to_lowercase();
            }
        }
    }
    let mut out: Vec<ClauseSegment> = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        if p.trim().is_empty() {
            continue;
        }
        let mut conn = if i > 0 && i - 1 < seps.len() { seps[i - 1].clone() } else { String::new() };
        if !out.is_empty() && conn.is_empty() {
            conn = "and".to_string();
        }
        out.push(ClauseSegment { text: p.trim().to_string(), connector: conn });
    }
    // A condition ("if the terminal is open") and the step it guards ("close
    // it") are one clause: the condition is checked against the screen right
    // before the step is done, not run as a step of its own.
    if out.len() > 1 {
        let mut merged: Vec<ClauseSegment> = Vec::with_capacity(out.len());
        let mut i = 0;
        while i < out.len() {
            if i + 1 < out.len() && lone_condition(&out[i].text) {
                merged.push(ClauseSegment { text: format!("{}, {}", out[i].text, out[i + 1].text), connector: out[i].connector.clone() });
                i += 1;
            } else {
                merged.push(out[i].clone());
            }
            i += 1;
        }
        out = merged;
    }
    // "open a terminal and a text editor": an action that can be asked of
    // several things in turn carries onto each thing the later clauses name
    // — one step per thing ("open a terminal", "open a text editor"), never
    // one step with the first thing dropped. A later clause that names a
    // task of its own ("... and type ls"), states something to keep or
    // places the things ("... side by side") is left as it is.
    if out.len() > 1 {
        let first_verb = shared_action_verb(&out[0].text);
        for i in 1..out.len() {
            // A clause that names a program used as a verb ("open terminal
            // and ping 9.9.9.9") is a command of its own, not another thing
            // to open.
            if !bare_thing_clause(&out[i].text) || starts_shell_verb(&out[i].text) {
                continue;
            }
            // The verb the bare thing is the object of: the nearest clause
            // before it that opens with an action word — "open a terminal and
            // create a folder called alpha with a file notes.txt in it": the
            // file is created with the folder, not opened (the first clause's
            // verb only carries when no nearer clause names one).
            let mut verb = String::new();
            for j in (0..i).rev() {
                verb = shared_action_verb(&out[j].text);
                if !verb.is_empty() || !bare_thing_clause(&out[j].text) {
                    break;
                }
            }
            if verb.is_empty() {
                verb = first_verb.clone();
            }
            if !verb.is_empty() {
                out[i].text = format!("{verb} {}", out[i].text);
            }
        }
    }
    // A clause that only states where a window is to be placed ("move the
    // calculator to the right side, where entropy is low", "put it on the
    // left, where there is space") is a condition on the placement before it,
    // not a task of its own: it is joined to that placement.
    if out.len() > 1 {
        let mut merged: Vec<ClauseSegment> = Vec::with_capacity(out.len());
        for (i, seg) in out.iter().enumerate() {
            if i > 0 && free_place_clause(&seg.text) {
                let last = merged.last_mut().expect("i > 0 so merged is non-empty");
                last.text = format!("{}, {}", last.text.trim_end_matches([' ', ',', ';']), seg.text);
                continue;
            }
            merged.push(seg.clone());
        }
        out = merged;
    }
    // A trailing clause without any action word is not a task of its own
    // ("open terminal and type ls" is; "open terminal and firefox" is one
    // task naming two things — the last clause then belongs to the first).
    if out.len() > 1 {
        let last_text = out[out.len() - 1].text.clone();
        let last_tok = tokenize(&last_text);
        // A placement at the end ("side by side", "to the left half") is
        // where the things go, not a task of its own: "tile the terminal and
        // the file manager side by side" is one tiling of two windows.
        let last = trim_placement_tail(&last_tok);
        let has_goal = last.iter().any(|w| action_words().contains(w));
        if !has_goal {
            // A clause that states something to keep ("... and remember that
            // I prefer it") is a statement of its own, not a second object of
            // the first task ("open terminal and firefox").
            let is_calc = calc_expr(&last_text).is_some();
            if explicit_clause_kind(&last_text).is_empty() && parse_goal_mentions(&last_text).is_empty() && !is_calc && !starts_shell_verb(&last_text) {
                let texts: Vec<String> = out[..out.len() - 1].iter().map(|s| s.text.clone()).collect();
                let merged = format!("{} and {}", texts.join(" and "), last_text);
                out = vec![ClauseSegment { text: merged, connector: out[0].connector.clone() }];
            }
        }
    }
    // "press 4 + 4", "type 2 * 3 =": a sequence of keys pressed one after
    // the other, each its own step ("press 4", "press plus", "press 4").
    let mut expanded: Vec<ClauseSegment> = Vec::with_capacity(out.len());
    for c in out {
        if let Some(seq) = key_sequence(&c.text) {
            for (i, s) in seq.into_iter().enumerate() {
                let conn = if i > 0 { "then".to_string() } else { c.connector.clone() };
                expanded.push(ClauseSegment { text: s, connector: conn });
            }
            continue;
        }
        expanded.push(c);
    }
    expanded
}

/// sharedActionVerb returns the first clause's action word when it is an
/// action that can be asked of each of several things in turn ("open a
/// terminal and a text editor" opens both; "close the terminal and the file
/// manager" closes both).
pub fn shared_action_verb(text: &str) -> String {
    match leading_action_word(text).as_str() {
        "open" | "launch" | "start" | "close" | "minimize" | "create" | "make" => {
            leading_action_word(text)
        }
        _ => String::new(),
    }
}

/// clauseVerbs are the words a task clause opens with: an action concept's
/// own first word ("open", "close", "type") or a one-word action alias
/// ("press", "tap"). A noun inside a longer alias ("new file") is not a verb.
static CLAUSE_VERBS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    let mut v = HashSet::new();
    for c in seed_graph().concepts() {
        if c.kind != KIND_ACTION {
            continue;
        }
        let ws = tokenize(&c.name);
        if let Some(first) = ws.first() {
            v.insert(first.clone());
        }
        for a in &c.aliases {
            let ws = tokenize(a);
            if ws.len() == 1 && let Some(first) = ws.first() {
                v.insert(first.clone());
            }
        }
    }
    v
});

/// isClauseFiller reports whether a word is a filler a clause may open with
/// ("please", "can you", "the", ...).
pub fn is_clause_filler(w: &str) -> bool {
    matches!(w, "please" | "can" | "could" | "would" | "you" | "i" | "we" | "me" | "us" | "it" | "just" | "now" | "then" | "also" | "and" | "to" | "the" | "a" | "an" | "this" | "that" | "my" | "our" | "your" | "some" | "any")
}

/// bareThingClause reports whether a clause names only a thing: no action of
/// its own, no statement to keep, no calculation, and no placement phrase
/// ("side by side", "left half").
pub fn bare_thing_clause(text: &str) -> bool {
    if !explicit_clause_kind(text).is_empty() || !parse_goal_mentions(text).is_empty() {
        return false;
    }
    // A conditional clause ("if the terminal is open, close it") is a step of
    // its own, never a bare thing the first clause's verb carries onto.
    if split_conditional_clause(text).3 {
        return false;
    }
    if calc_expr(text).is_some() {
        return false;
    }
    let toks = tokenize(text);
    if toks.is_empty() {
        return false;
    }
    if trim_placement_tail(&toks).len() != toks.len() {
        return false;
    }
    let verbs = &*CLAUSE_VERBS;
    for w in WORD_SPLIT.find_iter(&text.to_lowercase()) {
        let w = w.as_str();
        if is_clause_filler(w) {
            continue;
        }
        if verbs.contains(w) || verbs.contains(&lemmatize(w, verbs)) {
            return false; // a step of its own ("type ls", "click save")
        }
        return true; // a thing named on its own ("a text editor", "firefox")
    }
    false
}

/// literalPathIn returns a path written out in the text ("/tmp", "~/notes").
pub fn literal_path_in(text: &str) -> String {
    if let Some(m) = RE_LITERAL_PATH.captures(text) {
        return m.get(1).map_or("", |g| g.as_str()).trim_end_matches(['.', ',', ';', ':', '!', '?']).to_string();
    }
    String::new()
}

// ---- Current context binding ---------------------------------------------------

/// frameWorksInBrowser reports whether a message works in a browser or on a
/// web page: it names a website address ("go to kernel.org") or resolves to a
/// web or browser concept (a page, a site, a tab, the browser itself).
pub fn frame_works_in_browser(f: &SemanticFrame) -> bool {
    if !f.roles.domain.is_empty() {
        return true;
    }
    let mut ids: Vec<String> = Vec::new();
    if let Some(intent) = &f.intent {
        ids.push(intent.concept_id.clone());
        ids.push(intent.act_on.clone());
    }
    for c in &f.clauses {
        if let Some(intent) = &c.intent {
            ids.push(intent.concept_id.clone());
            ids.push(intent.act_on.clone());
        }
    }
    for id in ids {
        if matches!(id.as_str(), "web.site" | "web.url" | "web.page" | "web-page" | "desktop.web-browser" | "browser.window" | "browser.tab" | "browser.viewport" | "browser.url-bar" | "desktop.address-bar") {
            return true;
        }
        if id.starts_with("browser.") || id.starts_with("web.") {
            return true;
        }
    }
    false
}

/// equal_fold reports whether two strings are equal under case folding (Go's
/// `strings.EqualFold`).
pub fn equal_fold(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Runner {
    /// browserContextOpen reports whether a browser is open now: a browser
    /// window in the window manager's list of the latest frame, identified on
    /// screen, or remembered as present in working memory.
    pub fn browser_context_open(&self) -> bool {
        if let Some(obs) = self.s.latest_frame() {
            for w in x11_windows_of(&obs) {
                if w.app() && !w.minimized && w.width > 0 && self.window_names_program(&w, "desktop.web-browser") {
                    return true;
                }
            }
        }
        if !self.ep_ref().on_screen.is_empty() {
            return self.on_screen("desktop.web-browser");
        }
        !self.s.memory().present("desktop.web-browser", self.s.graph()).is_empty()
    }

    /// bindSemanticContext connects a message that works in the browser to
    /// the browser that is open now: the message is directly connected to the
    /// current context (the open browser) — "go to kernel.org" with a browser
    /// open goes to the site in that browser — instead of being read as if a
    /// browser had to be started first.
    pub fn bind_semantic_context(&self, f: &mut SemanticFrame) {
        if f.context.is_some() || !frame_works_in_browser(f) {
            return;
        }
        if !self.browser_context_open() {
            return;
        }
        let mut name = "web browser".to_string();
        if let Some(c) = self.s.graph().get("desktop.web-browser")
            && !c.name.is_empty()
        {
            name = c.name.clone();
        }
        f.context = Some(Box::new(SemanticContext {
            concept_id: "desktop.web-browser".to_string(),
            concept_name: name.clone(),
            on_screen: true,
            note: format!("connected to the {name} open now: the request works in the current browser"),
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(g: &Graph, text: &str) -> SemanticFrame {
        parse_semantics(g, text)
    }

    #[test]
    fn semantic_command_roles() {
        let g = seed_graph();
        let intent_is = |f: &SemanticFrame, action: &str| f.intent.as_ref().is_some_and(|i| i.action_id == action);
        let cases: Vec<(&str, Box<dyn Fn(&SemanticFrame) -> bool>, &str)> = vec![
            ("create dir with name My_Project-1 in /tmp", Box::new(|f| intent_is(f, "act.create") && f.roles.name == "My_Project-1" && f.roles.path == "/tmp"), "create name+path"),
            ("create a folder called photos", Box::new(|f| intent_is(f, "act.create") && f.roles.name == "photos"), "create name"),
            ("close 3 windows", Box::new(|f| intent_is(f, "act.close") && f.roles.quantity == 3 && f.intent.as_ref().is_some_and(|i| i.concept_id == C_WINDOW)), "close count"),
            ("close two windows", Box::new(|f| f.roles.quantity == 2), "close two"),
            ("find config.json in file system", Box::new(|f| f.roles.query == "config.json" && f.roles.path == "/"), "find query+path"),
            ("search for notes.txt in Documents", Box::new(|f| f.roles.query == "notes.txt" && f.roles.path == "~/Documents"), "search query+path"),
            ("press ctrl+c", Box::new(|f| intent_is(f, "act.key") && f.roles.key == "ctrl+c"), "key combo"),
            ("type \"hello world\" in the terminal", Box::new(|f| intent_is(f, "act.type") && f.roles.text == "hello world"), "quoted text"),
            (
                "move the window to the top-left corner",
                Box::new(|f| intent_is(f, "act.move") && f.roles.destination == "top-left" && f.intent.as_ref().and_then(|i| i.params.get("corner")).and_then(|v| v.as_str()) == Some("top-left")),
                "hyphenated corner",
            ),
            ("change the background to orange", Box::new(|f| intent_is(f, "act.set") && f.roles.attribute == "color" && f.roles.value == "color.orange"), "property value"),
            ("launch nonexistentapp123", Box::new(|f| f.intent.is_some() && f.roles.name == "nonexistentapp123"), "unknown program"),
        ];
        for (text, want, name) in cases {
            let f = frame(&g, text);
            assert_eq!(f.kind, SEM_COMMAND, "{name}: {text:?} kind = {}, want command", f.kind);
            assert!(want(&f), "{name}: {text:?} frame = {:?} roles={:?}", f.intent, f.roles);
        }
    }

    #[test]
    fn semantic_kinds() {
        let g = seed_graph();
        let cases = [
            ("open terminal", SEM_COMMAND),
            ("what time is it?", SEM_QUESTION),
            ("my goal is to organize my files", SEM_GOAL),
            ("I want to organize my files", SEM_GOAL),
            ("later I need to update the system", SEM_GOAL),
            ("remember to back up my documents every Friday", SEM_GOAL),
            ("I prefer Firefox over Chrome", SEM_PREFERENCE),
            ("don't close the terminal", SEM_CONSTRAINT),
            ("never install edge", SEM_CONSTRAINT),
            ("remember that my printer is on the second floor", SEM_REMEMBER),
            ("that was wrong", SEM_FEEDBACK),
            ("no, the left one", SEM_FEEDBACK),
            ("perfect", SEM_FEEDBACK),
            ("what are my goals?", SEM_QUESTION),
            ("what did I ask you to remember?", SEM_QUESTION),
            ("what was I doing?", SEM_QUESTION),
            ("do the same for firefox", SEM_COMMAND),
            ("I want to open firefox", SEM_COMMAND),
            ("click on the file system icon, it looks like little blue rectangle", SEM_COMMAND),
        ];
        for (text, want) in cases {
            assert_eq!(frame(&g, text).kind, want, "{text:?} kind");
        }
    }

    #[test]
    fn semantic_goals_preferences_constraints() {
        let g = seed_graph();

        let f = frame(&g, "my goal is to organize my files");
        assert!(f.goals.len() == 1 && f.goals[0].kind == GOAL_LONG_TERM && f.goals[0].stated && f.goals[0].text.contains("organize"), "explicit long-term goal = {:?}", f.goals);
        let f = frame(&g, "I want to organize my files");
        assert!(f.goals.len() == 1 && f.goals[0].kind == GOAL_SHORT_TERM && f.goals[0].stated, "wish whose verb is unknown = {:?}", f.goals);
        let f = frame(&g, "I want to open firefox");
        assert!(f.goals.len() == 1 && !f.goals[0].stated && f.kind == SEM_COMMAND, "actionable wish = {:?} kind={}", f.goals, f.kind);
        let f = frame(&g, "remember to back up my documents every Friday");
        assert!(f.goals.len() == 1 && f.goals[0].kind == GOAL_LONG_TERM && f.goals[0].recurring, "recurring reminder = {:?}", f.goals);
        let f = frame(&g, "later I need to update the system");
        assert!(f.goals.len() == 1 && f.goals[0].kind == GOAL_SHORT_TERM && f.goals[0].horizon == "later", "later goal = {:?}", f.goals);
        let f = frame(&g, "I prefer Firefox over Chrome");
        assert!(f.preferences.len() == 1 && f.preferences[0].value == "Firefox" && f.preferences[0].alternative == "Chrome", "preference = {:?}", f.preferences);
        let f = frame(&g, "remember that my printer is on the second floor");
        assert!(f.remember.as_ref().is_some_and(|r| r.permanent && r.value.contains("printer")), "remember = {:?}", f.remember);

        let f = frame(&g, "don't close the terminal");
        assert!(
            f.constraints.len() == 1 && f.constraints[0].kind == "prohibition" && f.constraints[0].action_id == "act.close" && f.constraints[0].concept_id == "desktop.terminal" && !f.constraints[0].strict,
            "prohibition = {:?}",
            f.constraints
        );
        let f = frame(&g, "never install edge");
        assert!(f.constraints.len() == 1 && f.constraints[0].strict && f.constraints[0].action_id == "act.install", "strict prohibition = {:?}", f.constraints);
        let f = frame(&g, "close all windows without closing the terminal");
        assert!(f.kind == SEM_COMMAND && f.intent.as_ref().is_some_and(|i| i.action_id == "act.close-all"), "command with a limit: kind={} intent={:?}", f.kind, f.intent);
        assert!(
            f.constraints.len() == 1 && f.constraints[0].kind == "without" && f.constraints[0].action_id == "act.close" && f.constraints[0].concept_id == "desktop.terminal",
            "without constraint = {:?}",
            f.constraints
        );
    }

    #[test]
    fn semantic_references() {
        let g = seed_graph();
        let find = |f: &SemanticFrame, kind: &str| f.refs.iter().find(|r| r.kind == kind).cloned();
        let f = frame(&g, "close it");
        let r = find(&f, REF_PRONOUN).expect("pronoun ref");
        assert!(equal_fold(&r.text, "it"), "pronoun ref = {:?}", f.refs);
        let f = frame(&g, "close the other window");
        let r = find(&f, REF_OTHER).expect("other ref");
        assert!(r.concept_id == C_WINDOW && r.hint == "window", "other ref = {:?}", f.refs);
        assert!(f.intent.as_ref().is_some_and(|i| i.action_id == "act.close" && i.concept_id == C_WINDOW), "close the other window resolved as {:?}", f.intent);
        let f2 = frame(&g, "close other windows");
        assert!(f2.intent.as_ref().is_some_and(|i| i.action_id == "act.close-others"), "close other windows must stay close-others: {:?}", f2.intent);
        let f = frame(&g, "open the second one");
        let r = find(&f, REF_ORDINAL).expect("ordinal ref");
        assert!(r.ordinal == 2, "ordinal ref = {:?}", f.refs);
        let f = frame(&g, "close the folder I created");
        let r = find(&f, REF_MEMORY).expect("memory ref");
        assert!(r.hint == "created" && r.concept_id == "folder", "memory ref = {:?}", f.refs);
        let f = frame(&g, "maximize the one on the left");
        let r = find(&f, REF_DEFINITE).expect("definite ref");
        assert!(r.hint == "left", "definite ref = {:?}", f.refs);
        let f = frame(&g, "do the same for firefox");
        let r = find(&f, REF_SAME_FOR).expect("same-for ref");
        assert!(r.target == "firefox", "same-for ref = {:?}", f.refs);
        let f = frame(&g, "again");
        assert!(find(&f, REF_AGAIN).is_some(), "again ref = {:?}", f.refs);
        // "the second floor" is an ordinal place, not a reference to a thing.
        let f = frame(&g, "remember that my printer is on the second floor");
        assert!(find(&f, REF_ORDINAL).is_none(), "unexpected ordinal ref in {:?}: {:?}", f.text, f.refs);
    }

    #[test]
    fn semantic_importance() {
        let g = seed_graph();
        let plain = frame(&g, "close 3 windows");
        let remember = frame(&g, "remember that the backup password is in the blue notebook");
        let goal = frame(&g, "my goal is to organize my files");
        let pref = frame(&g, "I prefer Firefox over Chrome");
        assert!(plain.importance < remember.importance, "a plain command ({:.2}) must rank below a remembered fact ({:.2})", plain.importance, remember.importance);
        assert!(remember.importance >= 0.7 && goal.importance >= 0.7 && pref.importance >= 0.7, "kept things must rank high: remember={:.2} goal={:.2} pref={:.2}", remember.importance, goal.importance, pref.importance);
        // The literal name outranks the action word in the same command.
        let f = frame(&g, "create a folder named Project_Zeta");
        let mut name_imp = 0.0;
        let mut action_imp = 0.0;
        for el in &f.elements {
            if el.role == ROLE_NAME {
                name_imp = el.importance;
            }
            if el.role == ROLE_ACTION {
                action_imp = el.importance;
            }
        }
        assert!(name_imp > action_imp && name_imp >= 0.8, "name importance {:.2} must exceed action {:.2}", name_imp, action_imp);
    }

    #[test]
    fn semantic_tokens_case() {
        let g = seed_graph();
        let text = "type \"hello world\" in /tmp and press ctrl+shift+n 3 times";
        let toks = sem_tokens(&g, text);
        let mut kinds = HashMap::new();
        for tk in &toks {
            kinds.insert(tk.text.clone(), tk.kind.clone());
            assert!(tk.end > tk.start, "token {:?} has no span: {:?}", tk.text, tk);
        }
        for (text, kind) in [("hello world", TOK_QUOTED), ("/tmp", TOK_PATH), ("ctrl+shift+n", TOK_KEY), ("3", TOK_NUMBER)] {
            assert_eq!(kinds.get(text).map(String::as_str), Some(kind), "token {text:?} kind = {:?}, want {kind:?} (tokens {toks:?})", kinds.get(text));
        }
        let f = frame(&g, "type \"hello world\" in /tmp");
        assert!(f.roles.text == "hello world" && f.roles.path == "/tmp", "quoted text/path roles = {:?}", f.roles);
    }

    #[test]
    fn semantic_domain_roles() {
        let g = seed_graph();
        let f = frame(&g, "go to kernel.org and download latest LTS kernel");
        assert_eq!(f.roles.domain, "kernel.org", "roles.domain (roles={:?})", f.roles);
        let toks = sem_tokens(&g, "go to kernel.org and download latest LTS kernel");
        let found = toks.iter().any(|tok| tok.kind == TOK_DOMAIN && tok.text == "kernel.org");
        assert!(!toks.iter().any(|tok| tok.text == "org"), "the domain was split into words: {toks:?}");
        assert!(found, "no domain token in {toks:?}");
    }

    #[test]
    fn semantic_clauses() {
        let g = seed_graph();
        let f = frame(&g, "open terminal, then type ls and press enter");
        assert_eq!(f.clauses.len(), 3, "clauses = {:?}", f.clauses);
        for (i, c) in f.clauses.iter().enumerate() {
            assert_eq!(c.kind, SEM_COMMAND, "clause {i} {:?} kind = {}, want command", c.text, c.kind);
        }
        assert!(f.clauses[0].connector.is_empty() && f.clauses[2].connector == "and", "connectors = {:?} {:?} {:?}", f.clauses[0].connector, f.clauses[1].connector, f.clauses[2].connector);
        let f = frame(&g, "open firefox and remember that I prefer it");
        assert!(f.clauses.len() == 2 && f.clauses[0].kind == SEM_COMMAND && f.clauses[1].kind == SEM_REMEMBER, "mixed clauses = {:?}", f.clauses);
        assert_eq!(f.kind, SEM_COMMAND, "a command followed by a remember is a command");
    }

    #[test]
    fn resolution_carries_semantics() {
        let g = seed_graph();
        let res = resolve_local_ctx(&g, "click on the file system icon, it looks like little blue rectangle", &ResolveContext::default()).expect("resolution");
        let sem = res.semantics.as_deref().expect("resolution has no semantics");
        assert!(sem.kind == SEM_COMMAND, "semantics = {sem:?}");
        let v = sem.visual.as_deref().expect("visual hints");
        assert!(v.shapes.len() == 1 && v.shapes[0].shape == "rectangle" && v.colors.len() == 1 && v.colors[0].family == "blue" && v.sizes.len() == 1 && v.sizes[0].size == "small", "visual hints = {v:?}");
        assert!(v.approx && v.qualified, "a described look must be approximate (approx={} qualified={})", v.approx, v.qualified);
        let intent = sem.intent.as_ref().expect("intent");
        assert!(intent.action_id == "act.click" && intent.act_on == "desktop.fs-icon", "intent = {intent:?}");
        // The resolver attaches semantics on every path, including a plain one.
        let plain = resolve_local_ctx(&g, "close 3 windows", &ResolveContext::default()).expect("plain resolution");
        let sem = plain.semantics.as_deref().expect("plain resolution semantics");
        assert_eq!(sem.roles.quantity, 3, "plain resolution semantics = {sem:?}");
    }

    #[test]
    fn clauses_keep_conditions_whole() {
        let cases = [
            ("if the terminal is open, close it", vec!["if the terminal is open, close it"]),
            ("if no terminal is open, open one", vec!["if no terminal is open, open one"]),
            ("if the terminal is open then close it", vec!["if the terminal is open, close it"]),
            ("close the terminal if it is open", vec!["close the terminal if it is open"]),
            ("open a terminal, then if the terminal is open, close it", vec!["open a terminal", "if the terminal is open, close it"]),
            ("create a folder called work in /root, then create a file called notes.txt in it", vec!["create a folder called work in /root", "create a file called notes.txt in it"]),
        ];
        for (text, want) in cases {
            let got = clauses(text);
            assert_eq!(got, want, "{text:?}");
        }
    }

    // "then ..." and "also ..." lead-ins are not part of the step.
    #[test]
    fn followup_lead_ins_segmentation() {
        for text in ["then open a file manager", "also open a file manager", "next open a file manager"] {
            let got = clauses(text);
            assert!(got.len() == 1 && got[0] == "open a file manager", "Clauses({text:?}) = {got:?}, want one step 'open a file manager'");
        }
    }
}

/// The r4d fix tests that exercise the clause splitter (semantic.rs).
#[cfg(test)]
mod fix_tests {
    use super::*;

    /// A navigation arrow ("menu->settings", "menu → settings", "menu > settings",
    /// "menu then settings") splits a request into two clauses; a shell
    /// redirection is not navigation.
    ///
    /// Go: `TestR4dMenuArrowParsing` (r4d_fixes_test.go).
    #[test]
    fn r4d_menu_arrow_parsing() {
        for text in [
            "open applications menu->settings",
            "open applications menu -> settings",
            "open applications menu → settings",
            "open applications menu > settings",
            "open applications menu then settings",
        ] {
            let cl = clauses(text);
            assert!(
                cl.len() == 2 && cl[0] == "open applications menu" && cl[1] == "settings",
                "Clauses({text:?}) = {cl:?}, want [open applications menu, settings]"
            );
        }
        // A shell redirection is not navigation.
        let cl = clauses("run echo hi > /root/x");
        assert_eq!(cl.len(), 1, "Clauses(run echo hi > /root/x) = {cl:?}, want one clause");
        assert_eq!(
            split_navigation_arrows("echo hi > /root/x"),
            "echo hi > /root/x",
            "splitNavigationArrows redirected command"
        );
    }

    /// A conditional request's semantic frame reads the guarded step's action
    /// (not the condition's words) as the intent, and marks the clause
    /// conditional.
    ///
    /// Go: `TestConditionalSemanticsReadsTheGuardedStep` (compound_test.go).
    #[test]
    fn conditional_semantics_reads_the_guarded_step() {
        let g = seed_graph();
        for (text, action) in [
            ("if the terminal is open, close it", "act.close"),
            ("if no terminal is open, open one", "act.open"),
            ("close the terminal if it is open", "act.close"),
        ] {
            let f = parse_semantics(&g, text);
            let intent = f.intent.as_ref().unwrap_or_else(|| panic!("{text:?}: no intent, want action {action}"));
            assert_eq!(intent.action_id, action, "{text:?}: intent action");
            assert_eq!(f.clauses.len(), 1, "{text:?}: clauses");
            let ci = f.clauses[0]
                .intent
                .as_ref()
                .unwrap_or_else(|| panic!("{text:?}: no clause intent, want action {action}"));
            assert_eq!(ci.action_id, action, "{text:?}: clause intent action");
            assert_eq!(f.clauses[0].kind, SEM_COMMAND, "{text:?}: clause kind");
            assert!(f.clauses[0].conditional, "{text:?}: clause conditional");
        }
    }
}

/// The semantic_test.go cases not covered by the earlier port.
#[cfg(test)]
mod semantic_fix_tests {
    use super::*;

    /// Questions about goals, memory and the time are parsed as questions about
    /// those; a command is not a question; "what do you know about X" keeps X.
    ///
    /// Go: `TestSemanticQuestions` (semantic_test.go).
    #[test]
    fn test_semantic_questions() {
        let cases = [
            ("what are my goals?", "goal", ""),
            ("what's next?", "goal", "next"),
            ("what did I ask you to remember?", "memory", ""),
            ("what was I doing?", "memory", ""),
            ("what did I just do?", "memory", ""),
            ("what do you know about firefox?", "memory", "firefox"),
            ("what time is it?", "time", ""),
            ("how many windows are open?", "count", ""),
            ("do the same for firefox", "", ""), // a command, not a question
        ];
        for (text, kind, query) in cases {
            let q = parse_question(text, "", "");
            if kind.is_empty() {
                assert!(q.is_none(), "{text:?} parsed as question {q:?}, want none");
                continue;
            }
            let Some(q) = q else {
                panic!("{text:?} parsed as no question, want {kind}");
            };
            assert_eq!(q.kind, kind, "{text:?} kind");
            if !query.is_empty() {
                assert_eq!(q.query, query, "{text:?} query");
            }
        }
    }

    /// Semantic tokens: quoted text, a path, a key chord and a number keep their
    /// spans and kinds; the roles of a request carry the quoted text and the path.
    ///
    /// Go: `TestSemanticTokens` (semantic_test.go).
    #[test]
    fn test_semantic_tokens() {
        let g = seed_graph();
        let text = "type \"hello world\" in /tmp and press ctrl+shift+n 3 times";
        let toks = sem_tokens(&g, text);
        let mut kinds: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for tk in &toks {
            kinds.insert(tk.text.clone(), tk.kind.clone());
            assert!(tk.end > tk.start, "token {:?} has no span: {tk:?}", tk.text);
        }
        for (t, kind) in [
            ("hello world", TOK_QUOTED),
            ("/tmp", TOK_PATH),
            ("ctrl+shift+n", TOK_KEY),
            ("3", TOK_NUMBER),
        ] {
            assert_eq!(
                kinds.get(t).map(|s| s.as_str()),
                Some(kind),
                "token {t:?} kind (tokens {toks:?})"
            );
        }
        let f = parse_semantics(&g, "type \"hello world\" in /tmp");
        assert!(
            f.roles.text == "hello world" && f.roles.path == "/tmp",
            "quoted text/path roles = {:?}",
            (f.roles.text.clone(), f.roles.path.clone())
        );
    }
}
