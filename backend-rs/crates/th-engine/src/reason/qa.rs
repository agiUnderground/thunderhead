//! Port of `backend/internal/execution-engine/concept-space/v1/qa.go` — PARTIAL.
//!
//! So far only the `Question` type and the show-prefix regex are ported (the
//! pieces every other module needs for its types). The question parser
//! (`parse_question`, `file_ask_question`, `show_question`, `tab_question`,
//! `window_question`, `open_windows_question`, `memory_question`,
//! `folder_list_question`) and the answer builders (`Runner::answer`,
//! `fact_answer`, `read_clock`, `read_date`, `count_answer`, `exists_answer`,
//! `where_answer`, `window_state_answer`, `active_window_answer`,
//! `workspace_answer`, `what_answer`, `files_in_folder_answer`,
//! `file_contents_answer`, `thing_value_answer`, `color_answer`,
//! `changes_answer`, `goal_answer`, `memory_answer`, `show_answer`,
//! `look_on_screen`, `find_text_on_screen`, `text_word_matches`,
//! `Runner::quiet_spot`, `say`, `Speaker`/`HostActuator::Say`/`Read`) are
//! still to be ported from qa.go (lines 99–2226).

use crate::*;

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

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
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)^\s*(?:please\s+)?(?:show(?:\s+me)?|point(?:\s+out|\s+to)?|highlight|mark|indicate|draw\s+(?:a\s+)?box(?:\s+around)?|circle|outline)\s+(.*)$")
            .expect("valid regex")
    })
}
