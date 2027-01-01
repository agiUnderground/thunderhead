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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
    pub question: Option<Arc<Question>>,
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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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
    pub question: Option<Arc<Question>>,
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
        literals.push(Span { start: m.start(), end: m.end() });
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
