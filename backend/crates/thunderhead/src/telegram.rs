//! The private Telegram bot: talk to Thunderhead from a Telegram chat.
//!
//! Long polling (no webhook): `getMe` at start, then `getUpdates(offset,
//! timeout=25)`. The bot answers a four-button menu (Home / Workspaces /
//! Inventory / Concepts) with inline keyboards, lists and creates workspaces,
//! binds the chat to a workspace session and sends every plain text message
//! there as a task through the same code path as `POST /llm-input`, shows
//! task statuses, captures screenshots on demand (X11 frame → PNG →
//! `sendPhoto`), lists inventory servers and creates / destroys disposable
//! containers, and summarises the concept space.
//!
//! Access is restricted to `telegram.allowedUserIds`; when that list is empty
//! the first `/start` binds the sender as the owner (persisted in the XDG
//! state dir as `telegram-owner`) and everybody else is refused politely.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use th_config::TelegramConfig;
use th_db::{InventoryServer, WorkspaceSession, WorkspaceWithState};

use crate::api;
use crate::buildinfo;
use crate::handlers::{cancel_task_by_id, submit_llm_input, LlmInputRequest};
use crate::respond::{json_ok, write_json_error};
use crate::state::AppState;

/// The Telegram Bot API base URL (`TELEGRAM_API_BASE` overrides it for tests
/// and local proxies).
pub const DEFAULT_API_BASE: &str = "https://api.telegram.org";
/// `getUpdates` long-poll timeout, in seconds.
pub const POLL_TIMEOUT_SECS: u32 = 25;
/// The file (under the XDG state dir) that persists the bound owner id.
pub const OWNER_FILE_NAME: &str = "telegram-owner";
/// Telegram's message size limit.
const MAX_MESSAGE_CHARS: usize = 4000;

// ---------------------------------------------------------------------------
// Telegram Bot API wire types
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Deserialize)]
pub struct TgUser {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub is_bot: bool,
    #[serde(default)]
    pub first_name: String,
    #[serde(default)]
    pub username: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct TgChat {
    #[serde(default)]
    pub id: i64,
    #[serde(rename = "type", default)]
    pub kind: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct TgMessage {
    #[serde(rename = "message_id", default)]
    pub message_id: i64,
    #[serde(default)]
    pub from: Option<TgUser>,
    #[serde(default)]
    pub chat: TgChat,
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct TgCallbackQuery {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub from: Option<TgUser>,
    #[serde(default)]
    pub message: Option<TgMessage>,
    #[serde(default)]
    pub data: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct TgUpdate {
    #[serde(rename = "update_id", default)]
    pub update_id: i64,
    #[serde(default)]
    pub message: Option<TgMessage>,
    #[serde(rename = "callback_query", default)]
    pub callback_query: Option<TgCallbackQuery>,
}

#[derive(Debug, Deserialize)]
struct ApiEnvelope<T> {
    #[serde(default)]
    ok: bool,
    result: Option<T>,
    #[serde(default)]
    description: String,
}

// ---------------------------------------------------------------------------
// The bot API client
// ---------------------------------------------------------------------------

/// A thin Telegram Bot API client (one bot token).
#[derive(Clone)]
pub struct BotApi {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl BotApi {
    /// Build a client for `token` talking to `base` (`DEFAULT_API_BASE` or a
    /// local test server).
    pub fn new(token: impl Into<String>, base: impl Into<String>) -> BotApi {
        BotApi {
            http: reqwest::Client::builder()
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            base: base.into().trim_end_matches('/').to_string(),
            token: token.into(),
        }
    }

    /// The URL of one Bot API method: `<base>/bot<token>/<method>`.
    pub fn method_url(&self, method: &str) -> String {
        format!("{}/bot{}/{}", self.base, self.token, method)
    }

    async fn read_response<T: DeserializeOwned>(
        method: &str,
        resp: reqwest::Response,
    ) -> anyhow::Result<T> {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let env: ApiEnvelope<T> = serde_json::from_str(&text).map_err(|e| {
            anyhow::anyhow!(
                "{method}: HTTP {status}, invalid response: {e}: {}",
                short(&text, 200)
            )
        })?;
        if !env.ok {
            anyhow::bail!("{method}: {} (HTTP {status})", env.description);
        }
        env.result
            .ok_or_else(|| anyhow::anyhow!("{method}: missing result (HTTP {status})"))
    }

    /// `getMe`: the bot's own user (username, id).
    pub async fn get_me(&self) -> anyhow::Result<TgUser> {
        let resp = self
            .http
            .get(self.method_url("getMe"))
            .timeout(Duration::from_secs(15))
            .send()
            .await?;
        Self::read_response("getMe", resp).await
    }

    /// `getUpdates`: long-poll the updates after `offset` for up to
    /// `timeout_secs` seconds. Only messages and button presses are asked
    /// for.
    pub async fn get_updates(
        &self,
        offset: i64,
        timeout_secs: u32,
    ) -> anyhow::Result<Vec<TgUpdate>> {
        // `allowed_updates` is a JSON array, percent-encoded by hand (only
        // the fixed list below is ever sent).
        let url = format!(
            "{}?offset={offset}&timeout={timeout_secs}&allowed_updates=%5B%22message%22%2C%22callback_query%22%5D",
            self.method_url("getUpdates")
        );
        let resp = self
            .http
            .get(url)
            .timeout(Duration::from_secs(timeout_secs as u64 + 15))
            .send()
            .await?;
        Self::read_response("getUpdates", resp).await
    }

    /// `sendMessage`: send `text` with an optional inline keyboard; returns
    /// the new message id.
    pub async fn send_message(
        &self,
        chat_id: i64,
        text: &str,
        keyboard: Option<&Value>,
    ) -> anyhow::Result<i64> {
        let mut body = json!({ "chat_id": chat_id, "text": clamp_message(text) });
        if let Some(kb) = keyboard {
            body["reply_markup"] = kb.clone();
        }
        let resp = self
            .http
            .post(self.method_url("sendMessage"))
            .json(&body)
            .timeout(Duration::from_secs(15))
            .send()
            .await?;
        let msg: TgMessage = Self::read_response("sendMessage", resp).await?;
        Ok(msg.message_id)
    }

    /// `editMessageText`: replace the text and keyboard of a message (the
    /// usual navigation for button presses).
    pub async fn edit_message_text(
        &self,
        chat_id: i64,
        message_id: i64,
        text: &str,
        keyboard: Option<&Value>,
    ) -> anyhow::Result<()> {
        let mut body =
            json!({ "chat_id": chat_id, "message_id": message_id, "text": clamp_message(text) });
        if let Some(kb) = keyboard {
            body["reply_markup"] = kb.clone();
        }
        let resp = self
            .http
            .post(self.method_url("editMessageText"))
            .json(&body)
            .timeout(Duration::from_secs(15))
            .send()
            .await?;
        let _: Value = Self::read_response("editMessageText", resp).await?;
        Ok(())
    }

    /// `answerCallbackQuery`: stop the button spinner (and show an optional
    /// toast).
    pub async fn answer_callback_query(
        &self,
        callback_query_id: &str,
        text: &str,
    ) -> anyhow::Result<()> {
        let body = json!({ "callback_query_id": callback_query_id, "text": text });
        let resp = self
            .http
            .post(self.method_url("answerCallbackQuery"))
            .json(&body)
            .timeout(Duration::from_secs(15))
            .send()
            .await?;
        let _: Value = Self::read_response("answerCallbackQuery", resp).await?;
        Ok(())
    }

    /// `sendPhoto`: upload `png` as a multipart `photo` field.
    pub async fn send_photo(
        &self,
        chat_id: i64,
        png: &[u8],
        caption: &str,
    ) -> anyhow::Result<()> {
        let boundary = "----thunderheadTelegramBoundary7MA4YWxkTrZu0gW";
        let body = send_photo_multipart(boundary, chat_id, caption, png);
        let resp = self
            .http
            .post(self.method_url("sendPhoto"))
            .header(
                reqwest::header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .timeout(Duration::from_secs(30))
            .send()
            .await?;
        let _: Value = Self::read_response("sendPhoto", resp).await?;
        Ok(())
    }
}

/// The multipart/form-data body of `sendPhoto`: `chat_id`, the PNG as the
/// `photo` field and an optional `caption`.
pub fn send_photo_multipart(
    boundary: &str,
    chat_id: i64,
    caption: &str,
    png: &[u8],
) -> Vec<u8> {
    let mut body = Vec::with_capacity(png.len() + 512);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"chat_id\"\r\n\r\n{chat_id}\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"screenshot.png\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(png);
    body.extend_from_slice(b"\r\n");
    if !caption.is_empty() {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"caption\"\r\n\r\n{caption}\r\n"
            )
            .as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

// ---------------------------------------------------------------------------
// Menu model: callback data, chat state, keyboards (pure, unit-tested)
// ---------------------------------------------------------------------------

/// The action behind an inline keyboard button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Callback {
    /// The four-button main menu (`/start`).
    Menu,
    /// The Home summary.
    Home,
    /// The workspaces list.
    Workspaces,
    /// Create a new workspace (the bot asks for its name next).
    NewWorkspace,
    /// Open a workspace (`id`).
    Workspace(String),
    /// Open (and bind the chat to) a session of a workspace.
    Session { workspace: String, session: String },
    /// Create a new session in a workspace (the bot asks for its address).
    NewSession(String),
    /// Screenshot from a bound session.
    Screenshot { workspace: String, session: String },
    /// Screenshot from the workspace view.
    ScreenshotWorkspace(String),
    /// Cancel the running/queued task of a session.
    Cancel { workspace: String, session: String },
    /// Cancel the running/queued task of any session in a workspace.
    CancelWorkspace(String),
    /// The inventory list.
    Inventory,
    /// Create a disposable container.
    NewDisposable,
    /// Destroy a disposable container (`id`).
    DestroyDisposable(String),
    /// The concept-space summary.
    Concepts,
}

/// Encode a callback as Telegram `callback_data` (at most 64 bytes).
pub fn callback_data(cb: &Callback) -> String {
    match cb {
        Callback::Menu => "menu".to_string(),
        Callback::Home => "home".to_string(),
        Callback::Workspaces => "ws".to_string(),
        Callback::NewWorkspace => "wsnew".to_string(),
        Callback::Workspace(id) => format!("ws:{id}"),
        Callback::Session { workspace, session } => format!("sess:{workspace}:{session}"),
        Callback::NewSession(ws) => format!("sessnew:{ws}"),
        Callback::Screenshot { workspace, session } => format!("shot:{workspace}:{session}"),
        Callback::ScreenshotWorkspace(ws) => format!("shotws:{ws}"),
        Callback::Cancel { workspace, session } => format!("cancel:{workspace}:{session}"),
        Callback::CancelWorkspace(ws) => format!("cancelws:{ws}"),
        Callback::Inventory => "inv".to_string(),
        Callback::NewDisposable => "invnew".to_string(),
        Callback::DestroyDisposable(id) => format!("invdel:{id}"),
        Callback::Concepts => "concepts".to_string(),
    }
}

fn split_pair(rest: &str) -> Option<(&str, &str)> {
    let (a, b) = rest.split_once(':')?;
    (!a.is_empty() && !b.is_empty()).then_some((a, b))
}

/// Parse Telegram `callback_data` back into a [`Callback`].
pub fn parse_callback(data: &str) -> Option<Callback> {
    match data {
        "menu" => return Some(Callback::Menu),
        "home" => return Some(Callback::Home),
        "ws" => return Some(Callback::Workspaces),
        "wsnew" => return Some(Callback::NewWorkspace),
        "inv" => return Some(Callback::Inventory),
        "invnew" => return Some(Callback::NewDisposable),
        "concepts" => return Some(Callback::Concepts),
        _ => {}
    }
    if let Some(id) = data.strip_prefix("ws:") {
        return (!id.is_empty()).then(|| Callback::Workspace(id.to_string()));
    }
    if let Some(rest) = data.strip_prefix("sessnew:") {
        return (!rest.is_empty()).then(|| Callback::NewSession(rest.to_string()));
    }
    if let Some(rest) = data.strip_prefix("shotws:") {
        return (!rest.is_empty()).then(|| Callback::ScreenshotWorkspace(rest.to_string()));
    }
    if let Some(rest) = data.strip_prefix("cancelws:") {
        return (!rest.is_empty()).then(|| Callback::CancelWorkspace(rest.to_string()));
    }
    if let Some(rest) = data.strip_prefix("invdel:") {
        return (!rest.is_empty()).then(|| Callback::DestroyDisposable(rest.to_string()));
    }
    if let Some(rest) = data.strip_prefix("sess:") {
        return split_pair(rest).map(|(workspace, session)| Callback::Session {
            workspace: workspace.to_string(),
            session: session.to_string(),
        });
    }
    if let Some(rest) = data.strip_prefix("shot:") {
        return split_pair(rest).map(|(workspace, session)| Callback::Screenshot {
            workspace: workspace.to_string(),
            session: session.to_string(),
        });
    }
    if let Some(rest) = data.strip_prefix("cancel:") {
        return split_pair(rest).map(|(workspace, session)| Callback::Cancel {
            workspace: workspace.to_string(),
            session: session.to_string(),
        });
    }
    None
}

/// Which screen the chat is looking at (Home is the default state).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Home,
    Workspaces,
    Workspace { workspace_id: String },
    Session { workspace_id: String, session_id: String },
    Inventory,
    Concepts,
}

/// A text prompt the bot is waiting for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Awaiting {
    /// The next message is the name of a new workspace.
    WorkspaceName,
    /// The next message is the address of a new session in this workspace.
    SessionAddress { workspace_id: String },
}

/// The per-chat navigation state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatState {
    pub view: View,
    pub awaiting: Option<Awaiting>,
}

/// The chat state after tapping a menu button (`next_state` is pure so the
/// transitions can be unit-tested). Every button press clears a pending text
/// prompt.
pub fn next_state(state: &ChatState, cb: &Callback) -> ChatState {
    let view = match cb {
        Callback::Menu | Callback::Home => View::Home,
        Callback::Workspaces => View::Workspaces,
        Callback::NewWorkspace => View::Workspaces,
        Callback::Workspace(id) => View::Workspace { workspace_id: id.clone() },
        Callback::Session { workspace, session } => View::Session {
            workspace_id: workspace.clone(),
            session_id: session.clone(),
        },
        Callback::NewSession(_) => state.view.clone(),
        Callback::Inventory
        | Callback::NewDisposable
        | Callback::DestroyDisposable(_) => View::Inventory,
        Callback::Concepts => View::Concepts,
        // Action buttons keep the current screen.
        Callback::Screenshot { .. }
        | Callback::ScreenshotWorkspace(_)
        | Callback::Cancel { .. }
        | Callback::CancelWorkspace(_) => state.view.clone(),
    };
    let awaiting = match cb {
        Callback::NewWorkspace => Some(Awaiting::WorkspaceName),
        Callback::NewSession(ws) => Some(Awaiting::SessionAddress { workspace_id: ws.clone() }),
        _ => None,
    };
    ChatState { view, awaiting }
}

fn button(text: &str, cb: &Callback) -> Value {
    json!({ "text": short(text, 60), "callback_data": callback_data(cb) })
}

fn keyboard(rows: Vec<Vec<Value>>) -> Value {
    json!({ "inline_keyboard": rows })
}

fn back_keyboard(cb: Callback) -> Value {
    keyboard(vec![vec![button("⬅ Back", &cb)]])
}

/// The `/start` menu: `[Home] [Workspaces]` / `[Inventory] [Concepts]`.
pub fn menu_keyboard() -> Value {
    keyboard(vec![
        vec![button("🏠 Home", &Callback::Home), button("🗂 Workspaces", &Callback::Workspaces)],
        vec![button("📦 Inventory", &Callback::Inventory), button("🧠 Concepts", &Callback::Concepts)],
    ])
}

/// The Home keyboard: `Back` to the main menu.
pub fn home_keyboard() -> Value {
    back_keyboard(Callback::Menu)
}

/// The workspaces list: one button per workspace (name + session count),
/// `New workspace`, `Back`.
pub fn workspaces_keyboard(workspaces: &[WorkspaceWithState]) -> Value {
    let mut rows: Vec<Vec<Value>> = Vec::new();
    for ws in workspaces {
        rows.push(vec![button(
            &format!("{} ({} session{})", ws.name, ws.sessions.len(), plural(ws.sessions.len())),
            &Callback::Workspace(ws.id.clone()),
        )]);
    }
    rows.push(vec![button("➕ New workspace", &Callback::NewWorkspace)]);
    rows.push(vec![button("⬅ Back", &Callback::Menu)]);
    keyboard(rows)
}

/// The workspace view: one button per session, then `Tasks`, `Screenshot`,
/// `New session`, `Cancel running task`, `Back`.
pub fn workspace_keyboard(ws: &WorkspaceWithState) -> Value {
    let mut rows: Vec<Vec<Value>> = Vec::new();
    for s in &ws.sessions {
        rows.push(vec![button(
            &format!("💬 {}", session_label(s)),
            &Callback::Session { workspace: ws.id.clone(), session: s.id.clone() },
        )]);
    }
    rows.push(vec![
        button("📋 Tasks", &Callback::Workspace(ws.id.clone())),
        button("📸 Screenshot", &Callback::ScreenshotWorkspace(ws.id.clone())),
    ]);
    rows.push(vec![
        button("➕ New session", &Callback::NewSession(ws.id.clone())),
        button("⏹ Cancel running task", &Callback::CancelWorkspace(ws.id.clone())),
    ]);
    rows.push(vec![button("⬅ Back", &Callback::Workspaces)]);
    keyboard(rows)
}

/// The session view: `Status`, `Screenshot`, `Cancel`, `Back`.
pub fn session_keyboard(workspace_id: &str, session_id: &str) -> Value {
    let workspace = workspace_id.to_string();
    let session = session_id.to_string();
    keyboard(vec![
        vec![
            button(
                "📋 Status",
                &Callback::Session { workspace: workspace.clone(), session: session.clone() },
            ),
            button(
                "📸 Screenshot",
                &Callback::Screenshot { workspace: workspace.clone(), session: session.clone() },
            ),
        ],
        vec![
            button(
                "⏹ Cancel",
                &Callback::Cancel { workspace: workspace.clone(), session: session.clone() },
            ),
            button("⬅ Back", &Callback::Workspace(workspace)),
        ],
    ])
}

/// The inventory view: `New disposable`, one `Destroy` per disposable, `Back`.
pub fn inventory_keyboard(servers: &[InventoryServer]) -> Value {
    let mut rows: Vec<Vec<Value>> = Vec::new();
    rows.push(vec![button("➕ Disposable container", &Callback::NewDisposable)]);
    for s in servers.iter().filter(|s| s.is_disposable) {
        rows.push(vec![button(
            &format!("🗑 Destroy {}", s.name),
            &Callback::DestroyDisposable(s.id.clone()),
        )]);
    }
    rows.push(vec![button("⬅ Back", &Callback::Menu)]);
    keyboard(rows)
}

/// The concept-space view: `Refresh`, `Back`.
pub fn concepts_keyboard() -> Value {
    keyboard(vec![
        vec![button("🔄 Refresh", &Callback::Concepts)],
        vec![button("⬅ Back", &Callback::Menu)],
    ])
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Truncate `text` to at most `max` characters, appending an ellipsis.
pub fn short(text: &str, max: usize) -> String {
    let t = text.trim();
    if t.chars().count() <= max {
        return t.to_string();
    }
    let keep = max.saturating_sub(1);
    format!("{}…", t.chars().take(keep).collect::<String>())
}

fn clamp_message(text: &str) -> String {
    if text.chars().count() <= MAX_MESSAGE_CHARS {
        text.to_string()
    } else {
        format!("{}…", text.chars().take(MAX_MESSAGE_CHARS - 1).collect::<String>())
    }
}

/// Telegram caps a photo caption at 1024 characters.
const MAX_CAPTION_CHARS: usize = 900;

/// The caption of the screenshot sent when a task queued from this chat
/// reaches a terminal status: the outcome (✅ completed / ❌ failed / ⏹
/// canceled), the task id, the prompt (short) and the engine's detail
/// (short) when there is one.
pub fn task_result_caption(task_id: &str, status: &str, message: &str, detail: &str) -> String {
    let outcome = match status {
        th_task::STATUS_COMPLETED => "✅ completed",
        th_task::STATUS_BROKEN => "❌ failed",
        th_task::STATUS_CANCELED => "⏹ canceled",
        other => other,
    };
    let mut caption = format!("{outcome} · {task_id}\n{}", short(message, 120));
    let detail = detail.trim();
    if !detail.is_empty() {
        caption.push('\n');
        caption.push_str(&short(&detail.replace('\n', " "), 300));
    }
    clamp_caption(&caption)
}

fn clamp_caption(text: &str) -> String {
    if text.chars().count() <= MAX_CAPTION_CHARS {
        text.to_string()
    } else {
        format!("{}…", text.chars().take(MAX_CAPTION_CHARS - 1).collect::<String>())
    }
}

fn session_label(s: &WorkspaceSession) -> String {
    if s.name.trim().is_empty() {
        format!("Session: {}", s.ip)
    } else {
        s.name.clone()
    }
}

/// The command name of a message (`/status@ThunderheadBot` → `status`).
pub fn command_name(text: &str) -> Option<String> {
    let rest = text.trim().strip_prefix('/')?;
    let name = rest.split_whitespace().next().unwrap_or("");
    let name = name.split('@').next().unwrap_or("");
    if name.is_empty() {
        None
    } else {
        Some(name.to_ascii_lowercase())
    }
}

// ---------------------------------------------------------------------------
// Message formatting (pure, unit-tested)
// ---------------------------------------------------------------------------

/// The figures on the Home screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HomeStats {
    pub workspaces: usize,
    pub sessions: usize,
    pub running_tasks: usize,
    pub concepts: usize,
    pub version: String,
}

/// One task as shown in a status list (merged DB + live state).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskRow {
    pub id: String,
    pub status: String,
    pub message: String,
    pub detail: String,
    pub session_id: String,
}

/// The concept-space summary for the Concepts screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConceptSummary {
    pub concepts: usize,
    pub edges: usize,
    pub episodes: Vec<String>,
}

/// The welcome text shown with the main menu.
pub fn format_welcome() -> String {
    "👋 Thunderhead\n\nPrivate control bot. Pick a section below:".to_string()
}

/// The `/help` text.
pub fn format_help() -> String {
    "Thunderhead bot — commands:\n\
     /start — main menu\n\
     /home — home summary\n\
     /workspaces — workspaces list\n\
     /inventory — inventory servers\n\
     /concepts — concept space summary\n\
     /status — tasks of the bound session\n\
     /screenshot — current screen as a photo\n\n\
     Tap a workspace, then a session, to bind this chat to it: every plain text message you send is then queued as a task for that session."
        .to_string()
}

/// The Home summary: workspace / session / running task / concept counts and
/// the version.
pub fn format_home(stats: &HomeStats) -> String {
    format!(
        "🏠 Home\n\n\
         Workspaces: {}\n\
         Sessions: {}\n\
         Running tasks: {}\n\
         Concepts: {}\n\
         Version: {}",
        stats.workspaces,
        stats.sessions,
        stats.running_tasks,
        stats.concepts,
        if stats.version.is_empty() { "unknown" } else { &stats.version }
    )
}

/// The workspaces list text.
pub fn format_workspaces(workspaces: &[WorkspaceWithState]) -> String {
    let mut out = String::from("🗂 Workspaces\n\n");
    if workspaces.is_empty() {
        out.push_str("No workspaces yet. Create one below.");
        return out;
    }
    for ws in workspaces {
        out.push_str(&format!(
            "• {} — {} session{}, {} task{}{}\n",
            short(&ws.name, 40),
            ws.sessions.len(),
            plural(ws.sessions.len()),
            ws.tasks.len(),
            plural(ws.tasks.len()),
            if ws.is_default { " (default)" } else { "" }
        ));
    }
    out.push_str("\nPick a workspace or create a new one.");
    out
}

/// One task line: `id [status] message — detail`.
pub fn format_task_line(t: &TaskRow) -> String {
    let mut line = format!("{} [{}] {}", t.id, t.status, short(&t.message, 80));
    if !t.detail.is_empty() {
        line.push_str(&format!(" — {}", short(&t.detail, 100)));
    }
    line
}

/// The `Tasks:` block of a workspace or session view (newest last, the last
/// 10 shown).
pub fn format_tasks_block(tasks: &[TaskRow]) -> String {
    let mut out = String::from("Tasks:\n");
    if tasks.is_empty() {
        out.push_str("(none yet)\n");
        return out;
    }
    let skip = tasks.len().saturating_sub(10);
    if skip > 0 {
        out.push_str(&format!("… {} older task{}\n", skip, plural(skip)));
    }
    for t in &tasks[skip..] {
        out.push_str(&format_task_line(t));
        out.push('\n');
    }
    out
}

/// The workspace view: its sessions and its tasks with status.
pub fn format_workspace(ws: &WorkspaceWithState, tasks: &[TaskRow]) -> String {
    let mut out = format!("🗂 {}\n\n", ws.name);
    if ws.sessions.is_empty() {
        out.push_str("Sessions: none yet — use ➕ New session.\n");
    } else {
        out.push_str("Sessions:\n");
        for s in &ws.sessions {
            out.push_str(&format!("• {} ({})\n", short(&session_label(s), 48), s.ip));
        }
    }
    out.push('\n');
    out.push_str(&format_tasks_block(tasks));
    out.push_str("\nPick a session to send it tasks.");
    out
}

/// The session view: the bound session, its tasks and how to give it one.
pub fn format_session(workspace_name: &str, session: &WorkspaceSession, tasks: &[TaskRow]) -> String {
    format!(
        "💬 {}\nWorkspace: {} · IP: {}\n\nSend a message to give this session a task.\n\n{}",
        session_label(session),
        workspace_name,
        session.ip,
        format_tasks_block(tasks)
    )
}

/// The inventory list: name, IP, disposable/static, desktop.
pub fn format_inventory(servers: &[InventoryServer]) -> String {
    let mut out = String::from("📦 Inventory\n\n");
    if servers.is_empty() {
        out.push_str("No servers in the inventory.\n");
    } else {
        for s in servers {
            let kind = if s.is_disposable {
                if s.desktop.is_empty() {
                    "disposable".to_string()
                } else {
                    format!("disposable, {}", s.desktop)
                }
            } else {
                "static".to_string()
            };
            out.push_str(&format!("• {} — {} ({})\n", short(&s.name, 40), s.ip, kind));
        }
    }
    out.push_str("\nDisposable containers are temporary: destroying the entry destroys the container.");
    out
}

/// The concept-space summary: concept/edge counts and recent episodes.
pub fn format_concepts(summary: &ConceptSummary) -> String {
    let mut out = format!(
        "🧠 Concepts\n\nConcepts: {}\nEdges: {}",
        summary.concepts, summary.edges
    );
    if !summary.episodes.is_empty() {
        out.push_str("\n\nRecent episodes:\n");
        for e in &summary.episodes {
            out.push_str(&format!("• {e}\n"));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Access control and owner binding (pure + a tiny state file)
// ---------------------------------------------------------------------------

/// What a Telegram sender may do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    /// The sender is the owner (or on the allow list).
    Allowed { owner_id: i64 },
    /// The allow list is empty and no owner is bound yet: `/start` from this
    /// sender binds them as the owner.
    BindOwner { owner_id: i64 },
    /// Refused.
    Denied,
}

/// The access rule: `allowedUserIds` from config when non-empty, else the
/// persisted owner; with neither, the first `/start` binds the owner.
pub fn check_access(user_id: i64, allowed: &[i64], owner_id: Option<i64>) -> Access {
    if !allowed.is_empty() {
        if allowed.contains(&user_id) {
            return Access::Allowed { owner_id: allowed[0] };
        }
        return Access::Denied;
    }
    match owner_id {
        Some(o) if o == user_id => Access::Allowed { owner_id: o },
        Some(_) => Access::Denied,
        None => Access::BindOwner { owner_id: user_id },
    }
}

/// The full access decision for one message: [`check_access`] plus the rule
/// that only `/start` claims an unbound bot (any other message from an
/// unknown sender is refused, so a random message can never bind).
pub fn access_decision(
    user_id: i64,
    is_start: bool,
    allowed: &[i64],
    owner_id: Option<i64>,
) -> Access {
    match check_access(user_id, allowed, owner_id) {
        Access::BindOwner { .. } if !is_start => Access::Denied,
        other => other,
    }
}

/// The path of the file that persists the bound Telegram owner id.
pub fn owner_file_path(state_dir: impl AsRef<Path>) -> PathBuf {
    state_dir.as_ref().join(OWNER_FILE_NAME)
}

/// Read the persisted owner id (`None` when missing or unreadable).
pub fn load_owner(path: &Path) -> Option<i64> {
    std::fs::read_to_string(path).ok()?.trim().parse::<i64>().ok()
}

/// Persist the owner id.
pub fn save_owner(path: &Path, id: i64) -> std::io::Result<()> {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, format!("{id}\n"))
}

// ---------------------------------------------------------------------------
// Process-wide bot status (read by GET /api/integrations/telegram)
// ---------------------------------------------------------------------------

/// The live bot state: whether polling is up, the bot's username and the
/// bound owner.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct BotStatus {
    pub running: bool,
    pub username: String,
    #[serde(rename = "ownerId")]
    pub owner_id: Option<i64>,
}

static STATUS: LazyLock<RwLock<BotStatus>> = LazyLock::new(|| RwLock::new(BotStatus::default()));

/// The current bot status.
pub fn status() -> BotStatus {
    STATUS.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn update_status(f: impl FnOnce(&mut BotStatus)) {
    let mut st = STATUS.write().unwrap_or_else(|e| e.into_inner());
    f(&mut st);
}

fn set_running(running: bool, username: &str) {
    update_status(|st| {
        st.running = running;
        if !username.is_empty() {
            st.username = username.to_string();
        }
    });
}

fn set_status_owner(owner_id: Option<i64>) {
    update_status(|st| st.owner_id = owner_id);
}

/// The Telegram integration status JSON (the settings UI + Integrations tab).
pub fn integration_status_json() -> Value {
    let cfg = th_config::get_telegram_config();
    let st = status();
    let owner_id = st.owner_id.or_else(|| cfg.allowed_user_ids.first().copied());
    json!({
        "configured": cfg.enabled && !cfg.token.trim().is_empty(),
        "enabled": cfg.enabled,
        "running": st.running,
        "username": st.username,
        "ownerId": owner_id,
        "userId": cfg.user_id,
        "tokenSet": !cfg.token.trim().is_empty(),
        "tokenHint": th_config::telegram_token_hint(),
        "tokenFromEnv": th_config::telegram_token_from_env(),
    })
}

/// `GET/POST /api/integrations/telegram`: the bot integration status, and
/// (POST) its settings: `{token?, enabled?, userId?}`. The token is written
/// into `config.json` (encrypted at rest) and the bot restarts with it (the
/// supervisor in [`spawn_if_enabled`] picks the change up within a second).
pub async fn telegram_integration_handler(method: Method, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(resp) = api::require_auth(&headers) {
        return resp;
    }
    match method {
        Method::GET => json_ok(&integration_status_json()),
        Method::POST => {
            let v: Value = body
                .is_empty()
                .then(|| json!({}))
                .unwrap_or_else(|| serde_json::from_slice(&body).unwrap_or(json!({})));
            let token = v.get("token").and_then(Value::as_str);
            let enabled = v.get("enabled").and_then(Value::as_bool);
            let user_id = v.get("userId").and_then(Value::as_str);
            let res = (|| -> Result<(), th_config::ConfigError> {
                if let Some(tok) = token {
                    th_config::set_telegram_token(tok, enabled)?;
                } else if let Some(on) = enabled {
                    th_config::set_telegram_enabled(on)?;
                }
                if let Some(uid) = user_id {
                    th_config::set_telegram_user_id(uid)?;
                }
                Ok(())
            })();
            match res {
                Ok(()) => {
                    if let Some(tok) = token
                        && tok.trim().is_empty()
                    {
                        // A cleared token takes the status down at once.
                        set_running(false, "");
                    }
                    json_ok(&integration_status_json())
                }
                Err(e) => write_json_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    &format!("could not save the Telegram settings: {e}"),
                ),
            }
        }
        _ => write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
    }
}

// ---------------------------------------------------------------------------
// The bot
// ---------------------------------------------------------------------------

/// The bot: the Telegram API client plus the per-chat navigation state.
/// Cheap to clone (the API client and the per-chat state are shared) so a
/// task watcher can keep a handle after the update handler returns.
#[derive(Clone)]
pub struct Bot {
    api: BotApi,
    config: TelegramConfig,
    owner_path: PathBuf,
    owner_id: Arc<Mutex<Option<i64>>>,
    chats: Arc<Mutex<HashMap<i64, ChatState>>>,
    app: Arc<AppState>,
}

impl Bot {
    /// Build the bot using the XDG state dir for the owner file.
    pub fn new(app: Arc<AppState>, config: TelegramConfig, api: BotApi) -> Bot {
        Bot::with_owner_path(app, config, api, owner_file_path(th_config::get_state_dir()))
    }

    /// Build the bot with an explicit owner-file path (tests).
    pub fn with_owner_path(
        app: Arc<AppState>,
        config: TelegramConfig,
        api: BotApi,
        owner_path: PathBuf,
    ) -> Bot {
        let owner_id = if config.allowed_user_ids.is_empty() {
            load_owner(&owner_path)
        } else {
            None
        };
        let effective = owner_id.or_else(|| config.allowed_user_ids.first().copied());
        set_status_owner(effective);
        Bot {
            api,
            config,
            owner_path,
            owner_id: Arc::new(Mutex::new(owner_id)),
            chats: Arc::new(Mutex::new(HashMap::new())),
            app,
        }
    }

    /// The bound owner id (persisted, or the first allowed user).
    pub fn owner(&self) -> Option<i64> {
        let owner = *self.owner_id.lock().unwrap_or_else(|e| e.into_inner());
        owner.or_else(|| self.config.allowed_user_ids.first().copied())
    }

    fn chat_state(&self, chat_id: i64) -> ChatState {
        self.chats
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&chat_id)
            .cloned()
            .unwrap_or_default()
    }

    fn set_chat_state(&self, chat_id: i64, state: ChatState) {
        self.chats.lock().unwrap_or_else(|e| e.into_inner()).insert(chat_id, state);
    }

    fn set_view(&self, chat_id: i64, view: View) {
        let mut chats = self.chats.lock().unwrap_or_else(|e| e.into_inner());
        let state = chats.entry(chat_id).or_default();
        state.view = view;
        state.awaiting = None;
    }

    fn view(&self, chat_id: i64) -> View {
        let chats = self.chats.lock().unwrap_or_else(|e| e.into_inner());
        chats.get(&chat_id).map(|st| st.view.clone()).unwrap_or_default()
    }

    fn clear_awaiting(&self, chat_id: i64) {
        let mut chats = self.chats.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(state) = chats.get_mut(&chat_id) {
            state.awaiting = None;
        }
    }

    /// Check whether `user_id` may use the bot. The first `/start` binds the
    /// sender as the owner when `allowedUserIds` is empty; without `/start`
    /// nothing binds.
    fn authorize(&self, user_id: i64, is_start: bool) -> Access {
        match access_decision(user_id, is_start, &self.config.allowed_user_ids, self.owner()) {
            Access::BindOwner { owner_id } => match save_owner(&self.owner_path, owner_id) {
                Ok(()) => {
                    *self.owner_id.lock().unwrap_or_else(|e| e.into_inner()) = Some(owner_id);
                    set_status_owner(Some(owner_id));
                    Access::Allowed { owner_id }
                }
                Err(e) => {
                    eprintln!(
                        "telegram: could not persist the owner id to {}: {e}",
                        self.owner_path.display()
                    );
                    Access::Denied
                }
            },
            other => other,
        }
    }

    /// The Thunderhead account the bot acts as: the account saved in the
    /// settings (`telegram.userId`); otherwise the account that last logged in
    /// to the UI (the person using Thunderhead); else the first registered
    /// user.
    fn owner_user(&self) -> Option<th_db::User> {
        let id = self.config.user_id.trim();
        if !id.is_empty()
            && let Ok(Some(u)) = th_db::get_user_by_id(id)
        {
            return Some(u);
        }
        if let Ok(Some(u)) = th_db::latest_login_user() {
            return Some(u);
        }
        th_db::first_user().ok().flatten()
    }

    // -- transport helpers ---------------------------------------------------

    async fn send_text(&self, chat_id: i64, text: &str) {
        if let Err(e) = self.api.send_message(chat_id, text, None).await {
            eprintln!("telegram: sendMessage failed: {e}");
        }
    }

    /// Show a view: edit the message a button was pressed on when there is
    /// one (falling back to a new message), else send a new message.
    async fn show(&self, chat_id: i64, message_id: Option<i64>, text: &str, kb: Value) {
        if let Some(mid) = message_id {
            match self.api.edit_message_text(chat_id, mid, text, Some(&kb)).await {
                Ok(()) => return,
                Err(e) => {
                    if e.to_string().contains("message is not modified") {
                        return;
                    }
                    eprintln!("telegram: editMessageText failed ({e}); sending a new message");
                }
            }
        }
        if let Err(e) = self.api.send_message(chat_id, text, Some(&kb)).await {
            eprintln!("telegram: sendMessage failed: {e}");
        }
    }

    async fn deny(&self, chat_id: i64, is_start: bool) {
        let msg = if !self.config.allowed_user_ids.is_empty() {
            "🔒 This bot is private. Your Telegram user id is not on its allow list."
        } else if self.owner().is_some() {
            "🔒 This bot is private. It is already bound to its owner."
        } else {
            let _ = is_start;
            "🔒 This bot is private. Send /start to claim it as its owner."
        };
        self.send_text(chat_id, msg).await;
    }

    // -- views ---------------------------------------------------------------

    async fn show_menu(&self, chat_id: i64, message_id: Option<i64>) {
        self.show(chat_id, message_id, &format_welcome(), menu_keyboard()).await;
    }

    async fn show_home(&self, chat_id: i64, message_id: Option<i64>, note: &str) {
        let workspaces = self.workspaces();
        let stats = HomeStats {
            workspaces: workspaces.len(),
            sessions: workspaces.iter().map(|w| w.sessions.len()).sum(),
            running_tasks: running_task_count(),
            concepts: concept_count(),
            version: format!("v{}", buildinfo::VERSION),
        };
        let mut text = String::new();
        if !note.is_empty() {
            text.push_str(note);
            text.push_str("\n\n");
        }
        text.push_str(&format_home(&stats));
        self.show(chat_id, message_id, &text, home_keyboard()).await;
    }

    async fn show_workspaces(&self, chat_id: i64, message_id: Option<i64>, note: &str) {
        let workspaces = self.workspaces();
        let mut text = String::new();
        if !note.is_empty() {
            text.push_str(note);
            text.push_str("\n\n");
        }
        text.push_str(&format_workspaces(&workspaces));
        self.show(chat_id, message_id, &text, workspaces_keyboard(&workspaces)).await;
    }

    async fn show_workspace(&self, chat_id: i64, message_id: Option<i64>, ws_id: &str, note: &str) {
        let Some(ws) = self.workspaces().into_iter().find(|w| w.id == ws_id) else {
            self.show_workspaces(chat_id, message_id, "That workspace no longer exists.").await;
            return;
        };
        let tasks = merged_task_rows(&ws, None).await;
        let mut text = String::new();
        if !note.is_empty() {
            text.push_str(note);
            text.push_str("\n\n");
        }
        text.push_str(&format_workspace(&ws, &tasks));
        self.show(chat_id, message_id, &text, workspace_keyboard(&ws)).await;
    }

    async fn show_session(&self, chat_id: i64, message_id: Option<i64>, ws_id: &str, session_id: &str) {
        let Some(ws) = self.workspaces().into_iter().find(|w| w.id == ws_id) else {
            self.show_workspaces(chat_id, message_id, "That workspace no longer exists.").await;
            return;
        };
        let Some(session) = ws.sessions.iter().find(|s| s.id == session_id).cloned() else {
            self.show_workspace(chat_id, message_id, ws_id, "That session no longer exists.").await;
            return;
        };
        let tasks = merged_task_rows(&ws, Some(session_id)).await;
        let text = format_session(&ws.name, &session, &tasks);
        self.show(chat_id, message_id, &text, session_keyboard(ws_id, session_id)).await;
    }

    async fn show_inventory(&self, chat_id: i64, message_id: Option<i64>, note: &str) {
        // Stale rows of disposable containers that are gone go too, as in
        // GET /api/inventory (a controller restart purges them).
        let disposable = self.app.disposable();
        if disposable.configured()
            && let Ok(Ok(ids)) = tokio::time::timeout(Duration::from_secs(3), disposable.list()).await
        {
            let _ = th_db::delete_missing_disposable_inventory_servers(&ids);
        }
        let servers = match self.owner_user() {
            Some(u) => th_db::list_inventory(&u.id).unwrap_or_default(),
            None => Vec::new(),
        };
        let mut text = String::new();
        if !note.is_empty() {
            text.push_str(note);
            text.push_str("\n\n");
        }
        text.push_str(&format_inventory(&servers));
        self.show(chat_id, message_id, &text, inventory_keyboard(&servers)).await;
    }

    async fn show_concepts(&self, chat_id: i64, message_id: Option<i64>) {
        let summary = tokio::task::spawn_blocking(concept_summary).await.unwrap_or_default();
        self.show(chat_id, message_id, &format_concepts(&summary), concepts_keyboard()).await;
    }

    // -- commands and plain text ---------------------------------------------

    async fn handle_text(&self, chat_id: i64, _user_id: i64, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if let Some(cmd) = command_name(text) {
            match cmd.as_str() {
                "start" => {
                    self.set_chat_state(chat_id, ChatState::default());
                    self.show_menu(chat_id, None).await;
                }
                "help" => self.send_text(chat_id, &format_help()).await,
                "home" => {
                    self.set_view(chat_id, View::Home);
                    self.show_home(chat_id, None, "").await;
                }
                "workspaces" => {
                    self.set_view(chat_id, View::Workspaces);
                    self.show_workspaces(chat_id, None, "").await;
                }
                "inventory" => {
                    self.set_view(chat_id, View::Inventory);
                    self.show_inventory(chat_id, None, "").await;
                }
                "concepts" => {
                    self.set_view(chat_id, View::Concepts);
                    self.show_concepts(chat_id, None).await;
                }
                "status" => self.cmd_status(chat_id).await,
                "screenshot" => {
                    let ip = match self.view(chat_id) {
                        View::Session { workspace_id, session_id } => {
                            self.session_ip(&workspace_id, &session_id)
                        }
                        _ => String::new(),
                    };
                    self.send_screenshot(chat_id, "Thunderhead screen", &ip).await
                }
                _ => {
                    self.send_text(chat_id, "Unknown command. Send /help for the list.").await;
                }
            }
            return;
        }

        // A pending prompt (new workspace name, new session address).
        if let Some(awaiting) = self.chat_state(chat_id).awaiting {
            self.clear_awaiting(chat_id);
            match awaiting {
                Awaiting::WorkspaceName => self.create_workspace_from_text(chat_id, text).await,
                Awaiting::SessionAddress { workspace_id } => {
                    self.create_session_from_text(chat_id, &workspace_id, text).await
                }
            }
            return;
        }

        // A plain message on a bound session is a task for that session.
        match self.chat_state(chat_id).view {
            View::Session { workspace_id, session_id } => {
                self.submit_task(chat_id, &workspace_id, &session_id, text).await
            }
            _ => {
                self.send_text(
                    chat_id,
                    "Pick a workspace and a session first: your next message will then be sent as a task for that session.",
                )
                .await;
                self.show_workspaces(chat_id, None, "").await;
            }
        }
    }

    async fn cmd_status(&self, chat_id: i64) {
        match self.chat_state(chat_id).view {
            View::Session { workspace_id, session_id } => {
                self.show_session(chat_id, None, &workspace_id, &session_id).await;
            }
            View::Workspace { workspace_id } => {
                self.show_workspace(chat_id, None, &workspace_id, "").await;
            }
            _ => {
                self.send_text(chat_id, "Pick a session first: /home → Workspaces.").await;
                self.show_workspaces(chat_id, None, "").await;
            }
        }
    }

    async fn submit_task(&self, chat_id: i64, workspace_id: &str, session_id: &str, text: &str) {
        // The same request the web UI sends (POST /llm-input), sent to the
        // backend that serves the session — the session's IP, since a
        // disposable copy runs its own backend and desktop. The task is then
        // visible in that session's task list (the web UI shows it, tagged as
        // created by the Telegram integration).
        let ws = self.workspaces().into_iter().find(|w| w.id == workspace_id);
        let session = ws
            .as_ref()
            .and_then(|w| w.sessions.iter().find(|s| s.id == session_id))
            .cloned();
        let ip = session.as_ref().map(|s| s.ip.clone()).unwrap_or_default();
        let mut body = json!({
            "text": text,
            "sessionId": session_id,
            "source": "telegram",
        });
        // The workspace's picker selection (model / engine) applies, like the
        // web UI; anything left out falls back to the backend's defaults.
        if let Some(sel) = ws.as_ref().and_then(|w| w.selection.as_ref()) {
            if let Some(m) = &sel.model {
                if !m.model_id.is_empty() {
                    body["model"] = json!(m.model_id);
                }
                if !m.provider.is_empty() {
                    body["provider"] = json!(m.provider);
                }
                if !m.thinking_level.is_empty() {
                    body["thinkingLevel"] = json!(m.thinking_level);
                }
            }
            if let Some(e) = &sel.engine {
                if !e.name.is_empty() {
                    body["executionEngine"] = json!(e.name);
                }
                if !e.version.is_empty() {
                    body["executionEngineVersion"] = json!(e.version);
                }
            }
        }
        match queue_task_at(&ip, &body).await {
            Ok(task_id) => {
                let text = match &session {
                    Some(s) => format!(
                        "✅ Task {} queued for {}.\nSend /status for the task list — a screenshot follows when it finishes.",
                        task_id,
                        session_label(s)
                    ),
                    None => format!("✅ Task {} queued.", task_id),
                };
                self.show(chat_id, None, &text, session_keyboard(workspace_id, session_id)).await;
                // When the task finishes (completed, failed or canceled),
                // send this chat a screenshot with the task id, its short
                // text and the outcome.
                self.watch_task(chat_id, task_id, ip);
            }
            Err(msg) => {
                self.send_text(chat_id, &format!("❌ Could not queue the task: {msg}")).await;
            }
        }
    }

    /// Follow a task queued from this chat: when it reaches a terminal
    /// status (completed / failed / canceled) send the chat a screenshot of
    /// the screen as a photo whose caption names the task id, its short text
    /// and the outcome. Gives up after ~30 s of the task not being in the
    /// live state (pruned or unknown) or after 6 hours. The task lives on the
    /// session's backend (`ip`), which may be this process or another host.
    fn watch_task(&self, chat_id: i64, task_id: String, ip: String) {
        if task_id.is_empty() {
            return;
        }
        let bot = self.clone();
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(6 * 3600);
            let mut missing = 0u32;
            loop {
                tokio::time::sleep(Duration::from_millis(750)).await;
                if tokio::time::Instant::now() >= deadline {
                    return;
                }
                match live_task_at(&ip, &task_id).await {
                    Some((status, message, detail)) => {
                        missing = 0;
                        if th_task::is_terminal_status(&status) {
                            bot.notify_task_result(
                                chat_id, &task_id, &status, &message, &detail, &ip,
                            )
                            .await;
                            return;
                        }
                    }
                    None => {
                        // Not in the live state (pruned after finishing, or
                        // gone): stop after ~30 s.
                        missing += 1;
                        if missing >= 40 {
                            return;
                        }
                    }
                }
            }
        });
    }

    /// Send the screenshot of the finished task with its outcome caption
    /// (captured from the session's own desktop).
    async fn notify_task_result(
        &self,
        chat_id: i64,
        task_id: &str,
        status: &str,
        message: &str,
        detail: &str,
        ip: &str,
    ) {
        let caption = task_result_caption(task_id, status, message, detail);
        self.send_screenshot(chat_id, &caption, ip).await;
    }

    /// The IP of a session in a workspace ("" when unknown / local).
    fn session_ip(&self, workspace_id: &str, session_id: &str) -> String {
        self.workspaces()
            .into_iter()
            .find(|w| w.id == workspace_id)
            .and_then(|w| w.sessions.into_iter().find(|s| s.id == session_id))
            .map(|s| s.ip)
            .unwrap_or_default()
    }

    async fn create_workspace_from_text(&self, chat_id: i64, name: &str) {
        let Some(user) = self.owner_user() else {
            self.send_text(chat_id, "No Thunderhead account exists yet. Register in the UI first.")
                .await;
            return;
        };
        match th_db::create_workspace(&user.id, name) {
            Ok(ws) => {
                self.set_view(chat_id, View::Workspace { workspace_id: ws.id.clone() });
                self.show_workspace(
                    chat_id,
                    None,
                    &ws.id,
                    &format!("✅ Created workspace “{}”.", ws.name),
                )
                .await;
            }
            Err(e) => {
                self.send_text(chat_id, &format!("❌ Could not create the workspace: {e}")).await;
                self.show_workspaces(chat_id, None, "").await;
            }
        }
    }

    async fn create_session_from_text(&self, chat_id: i64, workspace_id: &str, address: &str) {
        let Some(user) = self.owner_user() else {
            self.send_text(chat_id, "No Thunderhead account exists yet. Register in the UI first.")
                .await;
            return;
        };
        match add_session(&user.id, workspace_id, address) {
            Ok(sid) => {
                self.set_view(
                    chat_id,
                    View::Session { workspace_id: workspace_id.to_string(), session_id: sid.clone() },
                );
                self.show_session(chat_id, None, workspace_id, &sid).await;
            }
            Err(msg) => {
                self.send_text(chat_id, &format!("❌ {msg}")).await;
                self.show_workspace(chat_id, None, workspace_id, "").await;
            }
        }
    }

    async fn send_screenshot(&self, chat_id: i64, caption: &str, ip: &str) {
        match screenshot_png(ip).await {
            Ok(png) => {
                if let Err(e) = self.api.send_photo(chat_id, &png, caption).await {
                    self.send_text(chat_id, &format!("❌ Could not send the screenshot: {e}"))
                        .await;
                }
            }
            Err(e) => {
                self.send_text(chat_id, &format!("❌ Screenshot failed: {e}")).await;
            }
        }
    }

    async fn cancel_session_task(&self, workspace_id: &str, session_id: &str) -> String {
        let Some(ws) = self.workspaces().into_iter().find(|w| w.id == workspace_id) else {
            return "❌ Workspace not found.".to_string();
        };
        let tasks = merged_task_rows(&ws, Some(session_id)).await;
        cancel_live_task(&ws, &tasks).await
    }

    async fn cancel_workspace_task(&self, workspace_id: &str) -> String {
        let Some(ws) = self.workspaces().into_iter().find(|w| w.id == workspace_id) else {
            return "❌ Workspace not found.".to_string();
        };
        let tasks = merged_task_rows(&ws, None).await;
        cancel_live_task(&ws, &tasks).await
    }

    async fn create_disposable(&self, chat_id: i64, message_id: Option<i64>) {
        let Some(user) = self.owner_user() else {
            self.show_inventory(
                chat_id,
                message_id,
                "❌ No Thunderhead account exists yet. Register in the UI first.",
            )
            .await;
            return;
        };
        // Same defaults as the UI's "Start disposable container" button.
        match api::create_disposable_for_user(&self.app, &user.id, "xfce", true).await {
            Ok(srv) => {
                self.show_inventory(
                    chat_id,
                    message_id,
                    &format!("✅ Created disposable container {} ({}).", srv.name, srv.ip),
                )
                .await;
            }
            Err((_, msg)) => {
                self.show_inventory(
                    chat_id,
                    message_id,
                    &format!("❌ Could not create a disposable container: {msg}"),
                )
                .await;
            }
        }
    }

    async fn destroy_disposable(&self, chat_id: i64, message_id: Option<i64>, id: &str) {
        let Some(user) = self.owner_user() else {
            self.show_inventory(
                chat_id,
                message_id,
                "❌ No Thunderhead account exists yet. Register in the UI first.",
            )
            .await;
            return;
        };
        match api::delete_inventory_server_for_user(&self.app, &user.id, id).await {
            Ok(()) => self.show_inventory(chat_id, message_id, "✅ Destroyed.").await,
            Err((_, msg)) => {
                self.show_inventory(chat_id, message_id, &format!("❌ Could not destroy it: {msg}"))
                    .await;
            }
        }
    }

    // -- update dispatch -----------------------------------------------------

    /// Handle one Telegram update (a message or a button press).
    pub async fn handle_update(&self, update: &TgUpdate) -> anyhow::Result<()> {
        if let Some(cq) = &update.callback_query {
            let user_id = cq.from.as_ref().map(|u| u.id).unwrap_or(0);
            let chat_id = cq.message.as_ref().map(|m| m.chat.id).unwrap_or(user_id);
            let message_id = cq.message.as_ref().map(|m| m.message_id);
            if let Access::Allowed { .. } = self.authorize(user_id, false) {
                let _ = self.api.answer_callback_query(&cq.id, "").await;
                let data = cq.data.clone().unwrap_or_default();
                self.handle_callback(chat_id, message_id, &data).await;
            } else {
                let _ = self.api.answer_callback_query(&cq.id, "Not authorized").await;
                self.deny(chat_id, false).await;
            }
            return Ok(());
        }
        if let Some(msg) = &update.message {
            let user_id = msg.from.as_ref().map(|u| u.id).unwrap_or(0);
            let chat_id = msg.chat.id;
            let text = msg.text.clone().unwrap_or_default();
            let is_start = command_name(&text).as_deref() == Some("start");
            if !matches!(self.authorize(user_id, is_start), Access::Allowed { .. }) {
                self.deny(chat_id, is_start).await;
                return Ok(());
            }
            if !text.trim().is_empty() {
                self.handle_text(chat_id, user_id, &text).await;
            }
        }
        Ok(())
    }

    /// Handle one inline-keyboard button press.
    pub async fn handle_callback(&self, chat_id: i64, message_id: Option<i64>, data: &str) {
        let Some(cb) = parse_callback(data) else {
            self.send_text(chat_id, "Unknown action.").await;
            return;
        };
        let next = next_state(&self.chat_state(chat_id), &cb);
        self.set_chat_state(chat_id, next);
        match cb {
            Callback::Menu => self.show_menu(chat_id, message_id).await,
            Callback::Home => self.show_home(chat_id, message_id, "").await,
            Callback::Workspaces => self.show_workspaces(chat_id, message_id, "").await,
            Callback::NewWorkspace => {
                self.show(
                    chat_id,
                    message_id,
                    "✏️ Send the name of the new workspace as the next message.",
                    back_keyboard(Callback::Workspaces),
                )
                .await;
            }
            Callback::Workspace(ws_id) => self.show_workspace(chat_id, message_id, &ws_id, "").await,
            Callback::Session { workspace, session } => {
                self.show_session(chat_id, message_id, &workspace, &session).await
            }
            Callback::NewSession(ws_id) => {
                self.show(
                    chat_id,
                    message_id,
                    "✏️ Send the address (ip or host:port) of the server for the new session as the next message.",
                    back_keyboard(Callback::Workspace(ws_id)),
                )
                .await;
            }
            Callback::Screenshot { workspace, session } => {
                let ip = self.session_ip(&workspace, &session);
                self.send_screenshot(chat_id, "Thunderhead screen", &ip).await
            }
            Callback::ScreenshotWorkspace(ws_id) => {
                let ip = self
                    .workspaces()
                    .into_iter()
                    .find(|w| w.id == ws_id)
                    .and_then(|w| w.sessions.into_iter().next())
                    .map(|s| s.ip)
                    .unwrap_or_default();
                self.send_screenshot(chat_id, "Thunderhead screen", &ip).await
            }
            Callback::Cancel { workspace, session } => {
                let msg = self.cancel_session_task(&workspace, &session).await;
                self.show_session(chat_id, message_id, &workspace, &session).await;
                self.send_text(chat_id, &msg).await;
            }
            Callback::CancelWorkspace(ws_id) => {
                let msg = self.cancel_workspace_task(&ws_id).await;
                self.show_workspace(chat_id, message_id, &ws_id, &msg).await;
            }
            Callback::Inventory => self.show_inventory(chat_id, message_id, "").await,
            Callback::NewDisposable => self.create_disposable(chat_id, message_id).await,
            Callback::DestroyDisposable(id) => self.destroy_disposable(chat_id, message_id, &id).await,
            Callback::Concepts => self.show_concepts(chat_id, message_id).await,
        }
    }

    // -- data helpers ----------------------------------------------------------

    fn workspaces(&self) -> Vec<WorkspaceWithState> {
        match self.owner_user() {
            Some(user) => th_db::list_workspaces(&user.id).unwrap_or_default(),
            None => Vec::new(),
        }
    }
}

/// The number of tasks that are running or queued in the task manager.
fn running_task_count() -> usize {
    let st = th_task::get_execution_state();
    let running = usize::from(!st.running_task.is_empty());
    running + st.queued_tasks.len()
}

/// The number of concepts in the default concept space (0 when unavailable).
fn concept_count() -> usize {
    th_concept_space_concepts()
}

fn th_concept_space_concepts() -> usize {
    match std::panic::catch_unwind(|| th_engine::default().map(|s| s.graph().concept_count()).unwrap_or(0)) {
        Ok(n) => n,
        Err(_) => 0,
    }
}

/// The concept-space summary for the Concepts screen.
fn concept_summary() -> ConceptSummary {
    let Ok(space) = th_engine::default() else {
        return ConceptSummary::default();
    };
    let graph = space.graph();
    let mut episodes = space.episodes_limited(8);
    episodes.reverse();
    let episodes = episodes
        .into_iter()
        .map(|e| {
            format!(
                "{} [{}] {} → {} ({:.1}s)",
                e.started_at.format("%m-%d %H:%M"),
                e.status,
                short(&e.target, 40),
                short(&e.action, 50),
                e.duration.as_secs_f64()
            )
        })
        .collect();
    ConceptSummary {
        concepts: graph.concept_count(),
        edges: graph.edges().len(),
        episodes,
    }
}

/// Merge the workspace's persisted tasks with the live task-manager state
/// (live status/detail wins by task id). With `filter_session` only that
/// session's tasks are returned; otherwise every session of the workspace.
pub fn merge_task_rows(ws: &WorkspaceWithState, filter_session: Option<&str>) -> Vec<TaskRow> {
    let session_ids: Vec<&str> = ws.sessions.iter().map(|s| s.id.as_str()).collect();
    let matches = |sid: &str| match filter_session {
        Some(want) => sid == want,
        None => session_ids.contains(&sid),
    };
    let mut rows: Vec<TaskRow> = Vec::new();
    for t in &ws.tasks {
        if matches(&t.session_id) {
            rows.push(TaskRow {
                id: t.id.clone(),
                status: t.status.clone(),
                message: t.message.clone(),
                detail: String::new(),
                session_id: t.session_id.clone(),
            });
        }
    }
    let live = th_task::get_execution_state().tasks;
    for t in &live {
        if !matches(&t.session_id) {
            continue;
        }
        if let Some(row) = rows.iter_mut().find(|r| r.id == t.id) {
            row.status = t.status.clone();
            row.message = t.message.clone();
            row.detail = t.detail.clone();
        } else {
            rows.push(TaskRow {
                id: t.id.clone(),
                status: t.status.clone(),
                message: t.message.clone(),
                detail: t.detail.clone(),
                session_id: t.session_id.clone(),
            });
        }
    }
    rows
}

/// Cancel the newest running or queued task of `tasks` (same as
/// `GET /task-cancel`), on the backend that serves the task's session.
async fn cancel_live_task(ws: &WorkspaceWithState, tasks: &[TaskRow]) -> String {
    let Some(t) = tasks
        .iter()
        .rev()
        .find(|t| t.status == th_task::STATUS_IN_PROGRESS || t.status == th_task::STATUS_QUEUED)
    else {
        return "No running or queued task.".to_string();
    };
    let ip = ws
        .sessions
        .iter()
        .find(|s| s.id == t.session_id)
        .map(|s| s.ip.clone())
        .unwrap_or_default();
    let canceled = if is_local_ip(&ip) {
        cancel_task_by_id(&t.id)
    } else {
        cancel_task_at(&ip, &t.id).await
    };
    if canceled {
        format!("⏹ Canceled task {}.", t.id)
    } else {
        format!("Task {} is no longer running.", t.id)
    }
}

/// The workspace's tasks: the persisted rows plus the live task state of the
/// sessions' own backends (a disposable copy runs its own backend at its IP;
/// the local sessions read this process's task manager).
async fn merged_task_rows(ws: &WorkspaceWithState, filter_session: Option<&str>) -> Vec<TaskRow> {
    let mut rows = merge_task_rows(ws, filter_session);
    for s in &ws.sessions {
        if let Some(want) = filter_session
            && s.id != want
        {
            continue;
        }
        if is_local_ip(&s.ip) {
            continue;
        }
        for t in live_tasks_at(&s.ip).await {
            if !t.session_id.is_empty() && t.session_id != s.id {
                continue;
            }
            if let Some(row) = rows.iter_mut().find(|r| r.id == t.id) {
                row.status = t.status;
                row.message = t.message;
                row.detail = t.detail;
            } else {
                rows.push(TaskRow {
                    id: t.id,
                    status: t.status,
                    message: t.message,
                    detail: t.detail,
                    session_id: s.id.clone(),
                });
            }
        }
    }
    rows
}

/// Whether a session runs on this backend (loopback / empty address).
fn is_local_ip(ip: &str) -> bool {
    let ip = ip.trim();
    ip.is_empty() || ip == "127.0.0.1" || ip == "localhost" || ip == "::1"
}

/// The base URL of the backend serving a session: `http://<ip>:8080` (the
/// same address the web UI uses); a local session uses this process's port.
/// IPv6 addresses are bracketed.
fn session_base_url(ip: &str) -> String {
    let ip = ip.trim();
    let port = if is_local_ip(ip) { th_config::bind_port() } else { 8080 };
    let host = if ip.contains(':') && !ip.starts_with('[') {
        format!("[{ip}]")
    } else {
        ip.to_string()
    };
    format!("http://{host}:{port}")
}

fn http_client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// Queues a task on the backend serving `ip`: `POST /llm-input` over HTTP for
/// another host (a disposable copy), the same handler in-process for a local
/// session. Returns the task id.
async fn queue_task_at(ip: &str, body: &Value) -> Result<String, String> {
    if is_local_ip(ip) {
        let req: LlmInputRequest = serde_json::from_value(body.clone())
            .map_err(|e| format!("bad task request: {e}"))?;
        let value = submit_llm_input(&req, "telegram").map_err(|(_, msg)| msg)?;
        return Ok(value
            .get(0)
            .and_then(|t| t.get("taskId"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string());
    }
    let url = format!("{}/llm-input", session_base_url(ip));
    let resp = http_client(Duration::from_secs(15))
        .post(&url)
        .json(body)
        .send()
        .await
        .map_err(|e| format!("session {ip}: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!("session {ip} answered {status}: {}", text.trim()));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| format!("session {ip}: unreadable answer: {e}"))?;
    Ok(value
        .get(0)
        .and_then(|t| t.get("taskId"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string())
}

/// The live tasks of the backend serving `ip` (`/execution-state`): this
/// process's task manager for a local session, the session host's over HTTP
/// otherwise. A dead/unreachable session simply contributes nothing.
async fn live_tasks_at(ip: &str) -> Vec<TaskRow> {
    if is_local_ip(ip) {
        return th_task::get_execution_state()
            .tasks
            .into_iter()
            .map(|t| TaskRow {
                id: t.id,
                status: t.status,
                message: t.message,
                detail: t.detail,
                session_id: t.session_id,
            })
            .collect();
    }
    let url = format!("{}/execution-state", session_base_url(ip));
    let Ok(resp) = http_client(Duration::from_millis(1500)).get(&url).send().await else {
        return Vec::new();
    };
    if !resp.status().is_success() {
        return Vec::new();
    }
    let Ok(v) = resp.json::<Value>().await else { return Vec::new() };
    let mut out = Vec::new();
    if let Some(tasks) = v.get("tasks").and_then(Value::as_array) {
        for t in tasks {
            let Some(id) = t.get("id").and_then(Value::as_str) else {
                continue;
            };
            out.push(TaskRow {
                id: id.to_string(),
                status: t.get("status").and_then(Value::as_str).unwrap_or("").to_string(),
                message: t.get("message").and_then(Value::as_str).unwrap_or("").to_string(),
                detail: t.get("detail").and_then(Value::as_str).unwrap_or("").to_string(),
                session_id: t.get("sessionId").and_then(Value::as_str).unwrap_or("").to_string(),
            });
        }
    }
    out
}

/// One live task's `(status, message, detail)` on the backend serving `ip`.
async fn live_task_at(ip: &str, task_id: &str) -> Option<(String, String, String)> {
    if is_local_ip(ip) {
        let t = th_task::get_task(task_id)?;
        return Some((t.status, t.message, t.detail));
    }
    live_tasks_at(ip)
        .await
        .into_iter()
        .find(|t| t.id == task_id)
        .map(|t| (t.status, t.message, t.detail))
}

/// Cancels a task on the backend serving `ip` (`GET /task-cancel`).
async fn cancel_task_at(ip: &str, task_id: &str) -> bool {
    let url = format!(
        "{}/task-cancel?taskId={}",
        session_base_url(ip),
        urlencode(task_id)
    );
    let Ok(resp) = http_client(Duration::from_secs(10)).get(&url).send().await else {
        return false;
    };
    let ok = resp.status().is_success();
    let body = resp.text().await.unwrap_or_default();
    ok && body.to_lowercase().contains("success")
}

/// Percent-encodes a query value (task ids are `[a-z0-9-]`; conservative).
fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A PNG of the screen of the session at `ip`: this process's X display for a
/// local session, the session host's `/screenshot` otherwise.
async fn screenshot_png(ip: &str) -> anyhow::Result<Vec<u8>> {
    if is_local_ip(ip) {
        return capture_screen_png().await;
    }
    let url = format!("{}/screenshot", session_base_url(ip));
    let resp = http_client(Duration::from_secs(10))
        .get(&url)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("session {ip}: {e}"))?;
    if !resp.status().is_success() {
        return Err(anyhow::anyhow!("session {ip} answered {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| anyhow::anyhow!("session {ip}: {e}"))?;
    Ok(bytes.to_vec())
}

/// Add a session to a workspace (the same shape the UI creates: id = epoch
/// milliseconds, name `Session: <ip>`, selected). Returns the session id.
pub fn add_session(user_id: &str, workspace_id: &str, address: &str) -> Result<String, String> {
    let address = address.trim();
    if address.is_empty() {
        return Err("The session address must not be empty.".to_string());
    }
    let workspaces = th_db::list_workspaces(user_id).map_err(|e| e.to_string())?;
    let ws = workspaces
        .into_iter()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| "Workspace not found.".to_string())?;
    if ws.sessions.iter().any(|s| s.ip == address) {
        return Err(format!("A session for {address} already exists in this workspace."));
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let mut sessions = ws.sessions.clone();
    for s in sessions.iter_mut() {
        s.selected = false;
    }
    let sid = now_ms.to_string();
    sessions.push(WorkspaceSession {
        id: sid.clone(),
        ip: address.to_string(),
        name: format!("Session: {address}"),
        selected: true,
        maximized: false,
    });
    th_db::save_workspace_state(
        user_id,
        &ws.id,
        &sessions,
        &ws.tasks,
        ws.fps,
        ws.token_usage,
        ws.network_usage,
    )
    .map_err(|e| e.to_string())?;
    Ok(sid)
}

/// Capture the X display and encode it as PNG (blocking work on its own
/// thread).
async fn capture_screen_png() -> anyhow::Result<Vec<u8>> {
    let display = th_config::display();
    let png = tokio::task::spawn_blocking(move || {
        let frame = th_x11::capture_x11_frame(&display).map_err(|e| anyhow::anyhow!("{e}"))?;
        th_x11::encode_to_png(&frame).map_err(|e| anyhow::anyhow!("{e}"))
    })
    .await
    .map_err(|e| anyhow::anyhow!("capture task failed: {e}"))??;
    Ok(png)
}

/// The Telegram API base URL (`TELEGRAM_API_BASE` overrides the public API).
pub fn api_base() -> String {
    std::env::var("TELEGRAM_API_BASE")
        .ok()
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_API_BASE.to_string())
}

/// Whether the telegram settings changed since `cfg` was loaded (the token,
/// the enabled switch or the account): the running loop then stops and the
/// supervisor starts a fresh one with the new settings.
fn settings_changed(cfg: &TelegramConfig) -> bool {
    let now = th_config::get_telegram_config();
    now.enabled != cfg.enabled || now.token != cfg.token || now.user_id != cfg.user_id
}

/// Starts the bot supervisor. It runs the long-polling loop while the
/// integration is enabled with a token, restarts it whenever the settings
/// change (token / enabled / account: saved from the settings UI) and stops it
/// when disabled. A disposable container copy never runs the bot (its own
/// empty database must not poll the owner's bot: the docker-controller sets
/// THUNDERHEAD_DISPOSABLE=1). Returns whether the bot is configured now.
pub fn spawn_if_enabled(app: Arc<AppState>) -> bool {
    if !std::env::var("THUNDERHEAD_DISPOSABLE").unwrap_or_default().trim().is_empty() {
        return false;
    }
    tokio::spawn(async move {
        loop {
            let cfg = th_config::get_telegram_config();
            if cfg.enabled && !cfg.token.trim().is_empty() {
                run(app.clone(), cfg).await;
                set_running(false, "");
                tokio::time::sleep(Duration::from_millis(250)).await;
            } else {
                set_running(false, "");
                tokio::time::sleep(Duration::from_millis(1000)).await;
            }
        }
    });
    let cfg = th_config::get_telegram_config();
    cfg.enabled && !cfg.token.trim().is_empty()
}

/// The long-polling loop: `getMe` until Telegram answers (the box may be
/// offline at boot), then `getUpdates` forever. Returns when the settings
/// change (the supervisor restarts it with the new ones).
pub async fn run(app: Arc<AppState>, cfg: TelegramConfig) {
    let api = BotApi::new(cfg.token.clone(), api_base());
    let me = loop {
        if settings_changed(&cfg) {
            return;
        }
        match api.get_me().await {
            Ok(me) => break me,
            Err(e) => {
                eprintln!("telegram: getMe failed: {e}");
                tokio::time::sleep(Duration::from_secs(15)).await;
            }
        }
    };
    if settings_changed(&cfg) {
        return;
    }
    eprintln!("telegram: bot @{} ready", me.username);
    let bot = Bot::new(app, cfg.clone(), api);
    set_running(true, &me.username);

    let mut offset = 0i64;
    loop {
        if settings_changed(&cfg) {
            return;
        }
        match bot.api.get_updates(offset, POLL_TIMEOUT_SECS).await {
            Ok(updates) => {
                for update in updates {
                    offset = offset.max(update.update_id + 1);
                    if let Err(e) = bot.handle_update(&update).await {
                        eprintln!("telegram: update {} failed: {e}", update.update_id);
                    }
                    if settings_changed(&cfg) {
                        return;
                    }
                }
            }
            Err(e) => {
                eprintln!("telegram: getUpdates failed: {e}");
                tokio::time::sleep(Duration::from_millis(800)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    // -- small helpers ---------------------------------------------------------

    fn kb_rows(kb: &Value) -> Vec<Vec<(String, String)>> {
        kb["inline_keyboard"]
            .as_array()
            .expect("inline_keyboard")
            .iter()
            .map(|row| {
                row.as_array()
                    .expect("row")
                    .iter()
                    .map(|b| {
                        (
                            b["text"].as_str().unwrap_or("").to_string(),
                            b["callback_data"].as_str().unwrap_or("").to_string(),
                        )
                    })
                    .collect()
            })
            .collect()
    }

    fn kb_texts(kb: &Value) -> Vec<String> {
        kb_rows(kb).into_iter().flatten().map(|(t, _)| t).collect()
    }

    fn kb_data(kb: &Value) -> Vec<String> {
        kb_rows(kb).into_iter().flatten().map(|(_, d)| d).collect()
    }

    fn has(haystack: &[u8], needle: &[u8]) -> bool {
        haystack.windows(needle.len()).any(|w| w == needle)
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "th-telegram-test-{}-{tag}-{n}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn workspace_fixture() -> WorkspaceWithState {
        let sid = "1767225600000".to_string();
        WorkspaceWithState {
            id: "ws_0123456789abcdef01234567".to_string(),
            name: "Default".to_string(),
            is_default: true,
            fps: 15,
            token_usage: 0,
            network_usage: 0,
            created_at: 1,
            updated_at: 1,
            sessions: vec![WorkspaceSession {
                id: sid.clone(),
                ip: "127.0.0.1".to_string(),
                name: "Session: 127.0.0.1".to_string(),
                selected: true,
                maximized: false,
            }],
            tasks: vec![
                th_db::WorkspaceTask {
                    id: "task-1-1767".to_string(),
                    session_id: sid.clone(),
                    status: "completed".to_string(),
                    message: "open the browser".to_string(),
                    ..Default::default()
                },
                th_db::WorkspaceTask {
                    id: "task-2-1767".to_string(),
                    session_id: sid,
                    status: "in-progress".to_string(),
                    message: "find the settings".to_string(),
                    ..Default::default()
                },
            ],
            selection: None,
        }
    }

    // -- callback data ---------------------------------------------------------

    #[test]
    fn callback_data_roundtrips_every_action() {
        let ws = "ws_0123456789abcdef01234567".to_string();
        let sid = "1767225600000".to_string();
        let all = vec![
            Callback::Menu,
            Callback::Home,
            Callback::Workspaces,
            Callback::NewWorkspace,
            Callback::Workspace(ws.clone()),
            Callback::Session { workspace: ws.clone(), session: sid.clone() },
            Callback::NewSession(ws.clone()),
            Callback::Screenshot { workspace: ws.clone(), session: sid.clone() },
            Callback::ScreenshotWorkspace(ws.clone()),
            Callback::Cancel { workspace: ws.clone(), session: sid.clone() },
            Callback::CancelWorkspace(ws.clone()),
            Callback::Inventory,
            Callback::NewDisposable,
            Callback::DestroyDisposable("dsp_0123456789abcdef01234567".to_string()),
            Callback::Concepts,
        ];
        for cb in &all {
            let data = callback_data(cb);
            assert!(data.len() <= 64, "callback data exceeds Telegram's 64 bytes: {data}");
            assert_eq!(&parse_callback(&data), &Some(cb.clone()), "roundtrip failed for {data}");
        }
    }

    #[test]
    fn callback_data_parsing_rejects_garbage_and_empty_ids() {
        assert_eq!(parse_callback("nope"), None);
        assert_eq!(parse_callback(""), None);
        assert_eq!(parse_callback("ws:"), None);
        assert_eq!(parse_callback("sess:onlyone"), None);
        assert_eq!(parse_callback("sess::sid"), None);
        assert_eq!(parse_callback("sess:ws:"), None);
        assert_eq!(parse_callback("invdel:"), None);
        assert_eq!(parse_callback("shot:ws:"), None);
        assert_eq!(parse_callback("cancel::sid"), None);
        assert_eq!(parse_callback("wsnew:extra"), None);
        // The plain shorthand must not be confused with the prefixed forms.
        assert_eq!(parse_callback("wsnew"), Some(Callback::NewWorkspace));
        assert_eq!(
            parse_callback("ws:wsnew"),
            Some(Callback::Workspace("wsnew".to_string()))
        );
    }

    // -- keyboards -------------------------------------------------------------

    #[test]
    fn start_menu_has_the_four_sections() {
        let kb = menu_keyboard();
        let rows = kb_rows(&kb);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            vec![
                ("🏠 Home".to_string(), "home".to_string()),
                ("🗂 Workspaces".to_string(), "ws".to_string()),
            ]
        );
        assert_eq!(
            rows[1],
            vec![
                ("📦 Inventory".to_string(), "inv".to_string()),
                ("🧠 Concepts".to_string(), "concepts".to_string()),
            ]
        );
    }

    #[test]
    fn home_view_has_the_summary_and_a_back_button() {
        let stats = HomeStats {
            workspaces: 2,
            sessions: 3,
            running_tasks: 1,
            concepts: 42,
            version: "v0.5.0".to_string(),
        };
        let text = format_home(&stats);
        for want in [
            "Workspaces: 2",
            "Sessions: 3",
            "Running tasks: 1",
            "Concepts: 42",
            "Version: v0.5.0",
        ] {
            assert!(text.contains(want), "home text missing {want:?}: {text}");
        }
        assert_eq!(kb_data(&home_keyboard()), vec!["menu"]);
    }

    #[test]
    fn workspaces_keyboard_lists_workspaces_new_and_back() {
        let ws = workspace_fixture();
        let kb = workspaces_keyboard(std::slice::from_ref(&ws));
        let rows = kb_rows(&kb);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0][0].0, "Default (1 session)");
        assert_eq!(rows[0][0].1, format!("ws:{}", ws.id));
        assert_eq!(rows[1][0], ("➕ New workspace".to_string(), "wsnew".to_string()));
        assert_eq!(rows[2][0], ("⬅ Back".to_string(), "menu".to_string()));

        let text = format_workspaces(std::slice::from_ref(&ws));
        assert!(text.contains("Default"), "{text}");
        assert!(text.contains("1 session"), "{text}");
        assert!(text.contains("2 tasks"), "{text}");
        assert!(text.contains("(default)"), "{text}");
        assert!(format_workspaces(&[]).contains("No workspaces yet"));
    }

    #[test]
    fn workspace_view_shows_sessions_tasks_and_actions() {
        let ws = workspace_fixture();
        let tasks: Vec<TaskRow> = ws
            .tasks
            .iter()
            .map(|t| TaskRow {
                id: t.id.clone(),
                status: t.status.clone(),
                message: t.message.clone(),
                detail: String::new(),
                session_id: t.session_id.clone(),
            })
            .collect();
        let text = format_workspace(&ws, &tasks);
        assert!(text.contains("🗂 Default"), "{text}");
        assert!(text.contains("Session: 127.0.0.1 (127.0.0.1)"), "{text}");
        assert!(text.contains("task-1-1767 [completed] open the browser"), "{text}");
        assert!(text.contains("task-2-1767 [in-progress] find the settings"), "{text}");

        let kb = workspace_keyboard(&ws);
        let texts = kb_texts(&kb);
        let data = kb_data(&kb);
        let sid = &ws.sessions[0].id;
        assert!(texts.contains(&"💬 Session: 127.0.0.1".to_string()), "{texts:?}");
        for want in ["📋 Tasks", "📸 Screenshot", "➕ New session", "⏹ Cancel running task", "⬅ Back"] {
            assert!(texts.contains(&want.to_string()), "missing button {want}: {texts:?}");
        }
        assert!(data.contains(&format!("sess:{}:{sid}", ws.id)), "{data:?}");
        assert!(data.contains(&format!("shotws:{}", ws.id)), "{data:?}");
        assert!(data.contains(&format!("sessnew:{}", ws.id)), "{data:?}");
        assert!(data.contains(&format!("cancelws:{}", ws.id)), "{data:?}");
        assert!(data.contains(&"ws".to_string()), "{data:?}");
    }

    #[test]
    fn session_view_shows_tasks_and_actions() {
        let ws = workspace_fixture();
        let session = &ws.sessions[0];
        let tasks = vec![TaskRow {
            id: "task-3-1767".to_string(),
            status: "broken".to_string(),
            message: "click the button".to_string(),
            detail: "button not found".to_string(),
            session_id: session.id.clone(),
        }];
        let text = format_session(&ws.name, session, &tasks);
        assert!(text.contains("💬 Session: 127.0.0.1"), "{text}");
        assert!(text.contains("Workspace: Default"), "{text}");
        assert!(
            text.contains("task-3-1767 [broken] click the button — button not found"),
            "{text}"
        );
        assert!(text.contains("Send a message to give this session a task."), "{text}");

        let kb = session_keyboard(&ws.id, &session.id);
        let texts = kb_texts(&kb);
        for want in ["📋 Status", "📸 Screenshot", "⏹ Cancel", "⬅ Back"] {
            assert!(texts.contains(&want.to_string()), "missing button {want}: {texts:?}");
        }
        let data = kb_data(&kb);
        assert!(data.contains(&format!("sess:{}:{}", ws.id, session.id)));
        assert!(data.contains(&format!("shot:{}:{}", ws.id, session.id)));
        assert!(data.contains(&format!("cancel:{}:{}", ws.id, session.id)));
        assert!(data.contains(&format!("ws:{}", ws.id)));
    }

    #[test]
    fn inventory_view_lists_servers_and_destroy_only_for_disposables() {
        let servers = vec![
            InventoryServer {
                id: "srv_1".to_string(),
                name: "host-1".to_string(),
                ip: "10.0.0.1".to_string(),
                description: String::new(),
                created_at: 1,
                updated_at: 1,
                is_disposable: false,
                container_id: String::new(),
                desktop: String::new(),
            },
            InventoryServer {
                id: "dsp_1".to_string(),
                name: "disposable-abc".to_string(),
                ip: "172.18.0.4".to_string(),
                description: String::new(),
                created_at: 2,
                updated_at: 2,
                is_disposable: true,
                container_id: "c1".to_string(),
                desktop: "xfce".to_string(),
            },
        ];
        let text = format_inventory(&servers);
        assert!(text.contains("host-1 — 10.0.0.1 (static)"), "{text}");
        assert!(text.contains("disposable-abc — 172.18.0.4 (disposable, xfce)"), "{text}");

        let kb = inventory_keyboard(&servers);
        let rows = kb_rows(&kb);
        assert_eq!(rows[0][0], ("➕ Disposable container".to_string(), "invnew".to_string()));
        assert_eq!(
            rows[1][0],
            ("🗑 Destroy disposable-abc".to_string(), "invdel:dsp_1".to_string())
        );
        assert_eq!(rows.len(), 3, "only the disposable gets a Destroy button: {rows:?}");
        assert_eq!(rows[2][0], ("⬅ Back".to_string(), "menu".to_string()));

        assert!(format_inventory(&[]).contains("No servers in the inventory"));
    }

    #[test]
    fn concepts_view_shows_counts_and_episodes() {
        let summary = ConceptSummary {
            concepts: 214,
            edges: 512,
            episodes: vec!["01-01 10:00 [completed] browser → open (1.5s)".to_string()],
        };
        let text = format_concepts(&summary);
        assert!(text.contains("Concepts: 214"), "{text}");
        assert!(text.contains("Edges: 512"), "{text}");
        assert!(text.contains("Recent episodes:"), "{text}");
        assert!(text.contains("browser → open"), "{text}");
        // No episodes: the section is omitted.
        let text = format_concepts(&ConceptSummary { concepts: 1, edges: 2, episodes: vec![] });
        assert!(!text.contains("Recent episodes"), "{text}");
        let data = kb_data(&concepts_keyboard());
        assert_eq!(data, vec!["concepts", "menu"]);
    }

    #[test]
    fn task_block_shows_the_newest_ten_and_a_counter_for_older() {
        let tasks: Vec<TaskRow> = (0..12)
            .map(|i| TaskRow {
                id: format!("task-{i}"),
                status: "completed".to_string(),
                message: format!("message {i}"),
                detail: String::new(),
                session_id: "s".to_string(),
            })
            .collect();
        let text = format_tasks_block(&tasks);
        assert!(text.contains("… 2 older tasks"), "{text}");
        assert!(!text.contains("task-0 "), "oldest task must be skipped: {text}");
        assert!(!text.contains("task-1 "), "older task must be skipped: {text}");
        assert!(text.contains("task-2 [completed] message 2"), "{text}");
        assert!(text.contains("task-11 [completed] message 11"), "{text}");
        assert!(format_tasks_block(&[]).contains("(none yet)"));
        assert_eq!(
            format_task_line(&TaskRow {
                id: "t1".into(),
                status: "in-progress".into(),
                message: "do it".into(),
                detail: "working".into(),
                session_id: "s".into(),
            }),
            "t1 [in-progress] do it — working"
        );
    }

    // -- navigation state -------------------------------------------------------

    #[test]
    fn next_state_moves_between_views_and_prompts() {
        let home = ChatState::default();
        assert_eq!(home.view, View::Home, "Home is the default state");

        assert_eq!(next_state(&home, &Callback::Workspaces).view, View::Workspaces);
        assert_eq!(next_state(&home, &Callback::Inventory).view, View::Inventory);
        assert_eq!(next_state(&home, &Callback::Concepts).view, View::Concepts);

        let s = next_state(&home, &Callback::NewWorkspace);
        assert_eq!(s.view, View::Workspaces);
        assert_eq!(s.awaiting, Some(Awaiting::WorkspaceName));

        let s = next_state(&s, &Callback::Workspace("ws_1".into()));
        assert_eq!(s.view, View::Workspace { workspace_id: "ws_1".into() });
        assert_eq!(s.awaiting, None, "picking a workspace clears the prompt");

        let s = next_state(&s, &Callback::NewSession("ws_1".into()));
        assert_eq!(s.awaiting, Some(Awaiting::SessionAddress { workspace_id: "ws_1".into() }));

        let s = next_state(
            &s,
            &Callback::Session { workspace: "ws_1".into(), session: "1767".into() },
        );
        assert_eq!(
            s.view,
            View::Session { workspace_id: "ws_1".into(), session_id: "1767".into() }
        );
        assert_eq!(s.awaiting, None);

        // Action buttons keep the bound session.
        assert_eq!(
            next_state(&s, &Callback::Cancel { workspace: "ws_1".into(), session: "1767".into() })
                .view,
            s.view
        );
        assert_eq!(
            next_state(&s, &Callback::Screenshot { workspace: "ws_1".into(), session: "1767".into() })
                .view,
            s.view
        );

        assert_eq!(next_state(&s, &Callback::Home).view, View::Home);
        assert_eq!(next_state(&s, &Callback::Menu).view, View::Home);
    }

    // -- access control and owner binding ---------------------------------------

    #[test]
    fn owner_binding_rules() {
        // An allow list: only listed ids pass; the owner is the first listed id.
        assert_eq!(check_access(7, &[7, 9], None), Access::Allowed { owner_id: 7 });
        assert_eq!(check_access(9, &[7, 9], Some(7)), Access::Allowed { owner_id: 7 });
        assert_eq!(check_access(8, &[7, 9], Some(7)), Access::Denied);
        assert_eq!(check_access(8, &[7, 9], None), Access::Denied);

        // Empty list: the very first /start binds the sender as owner.
        assert_eq!(check_access(5, &[], None), Access::BindOwner { owner_id: 5 });
        assert_eq!(check_access(5, &[], Some(5)), Access::Allowed { owner_id: 5 });
        assert_eq!(check_access(6, &[], Some(5)), Access::Denied);
    }

    #[test]
    fn only_start_claims_an_unbound_bot() {
        assert_eq!(access_decision(5, false, &[], None), Access::Denied);
        assert_eq!(access_decision(5, true, &[], None), Access::BindOwner { owner_id: 5 });
        assert_eq!(access_decision(5, true, &[], Some(5)), Access::Allowed { owner_id: 5 });
        assert_eq!(access_decision(6, true, &[], Some(5)), Access::Denied);
        assert_eq!(access_decision(7, true, &[7], None), Access::Allowed { owner_id: 7 });
        assert_eq!(access_decision(8, true, &[7], None), Access::Denied);
    }

    #[test]
    fn owner_file_roundtrip() {
        let dir = temp_dir("owner");
        let path = owner_file_path(&dir);
        assert_eq!(load_owner(&path), None);
        save_owner(&path, 123_456_789).expect("save owner");
        assert_eq!(load_owner(&path), Some(123_456_789));
        // A corrupt file reads as "no owner".
        std::fs::write(&path, "not-a-number\n").unwrap();
        assert_eq!(load_owner(&path), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- small formatting helpers ------------------------------------------------

    #[test]
    fn command_names_strip_the_bot_suffix() {
        assert_eq!(command_name("/start"), Some("start".to_string()));
        assert_eq!(command_name("  /status@ThunderheadBot  now"), Some("status".to_string()));
        assert_eq!(command_name("/help"), Some("help".to_string()));
        assert_eq!(command_name("hello"), None);
        assert_eq!(command_name("/"), None);
        assert_eq!(command_name(" / "), None);
    }

    #[test]
    fn task_result_caption_names_outcome_id_and_short_text() {
        let c = task_result_caption(
            "task-7-1798849999",
            th_task::STATUS_COMPLETED,
            "open the browser and go to freebsd.org please",
            "I opened freebsd.org in the browser.",
        );
        assert!(c.starts_with("✅ completed · task-7-1798849999\n"), "{c}");
        assert!(c.contains("open the browser and go to freebsd.org please"), "{c}");
        assert!(c.contains("I opened freebsd.org in the browser."), "{c}");
        let failed = task_result_caption("task-8-1", th_task::STATUS_BROKEN, "do the thing", "");
        assert!(failed.starts_with("❌ failed · task-8-1\n"), "{failed}");
        assert!(!failed.contains('\n', ) || failed.matches('\n').count() == 1, "{failed}");
        let canceled = task_result_caption("task-9-1", th_task::STATUS_CANCELED, "x", "y");
        assert!(canceled.starts_with("⏹ canceled · task-9-1\n"), "{canceled}");
        // Long prompts and details are cut, the caption stays under the cap.
        let long = "word ".repeat(500);
        let c = task_result_caption("t", th_task::STATUS_COMPLETED, &long, &long);
        assert!(c.chars().count() <= MAX_CAPTION_CHARS, "{}", c.chars().count());
        // Newlines in the detail are flattened to one line.
        let c = task_result_caption("t", th_task::STATUS_COMPLETED, "p", "a\nb\nc");
        assert!(c.ends_with("\na b c"), "{c}");
    }

    #[test]
    fn short_truncates_with_an_ellipsis() {
        assert_eq!(short("hello", 10), "hello");
        assert_eq!(short("  hello  ", 10), "hello");
        assert_eq!(short("abcdefghij", 5), "abcd…");
        assert_eq!(short("", 5), "");
    }

    // -- HTTP: the Bot API calls against a tiny mock Telegram server -------------

    #[derive(Clone, Debug, Default)]
    struct Recorded {
        method: String,
        query: String,
        content_type: String,
        body: Vec<u8>,
    }

    async fn mock_telegram() -> (String, Arc<Mutex<Vec<Recorded>>>) {
        let calls: Arc<Mutex<Vec<Recorded>>> = Arc::new(Mutex::new(Vec::new()));
        let calls2 = Arc::clone(&calls);
        let app = axum::Router::new().route(
            "/botTOKEN/{method}",
            axum::routing::any(
                move |uri: axum::http::Uri, headers: HeaderMap, body: axum::body::Bytes| {
                    let calls = Arc::clone(&calls2);
                    async move {
                        let method = uri.path().rsplit('/').next().unwrap_or("").to_string();
                        let content_type = headers
                            .get("content-type")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        calls.lock().unwrap().push(Recorded {
                            method: method.clone(),
                            query: uri.query().unwrap_or("").to_string(),
                            content_type,
                            body: body.to_vec(),
                        });
                        let json = match method.as_str() {
                            "getMe" => {
                                r#"{"ok":true,"result":{"id":1,"is_bot":true,"username":"th_test_bot"}}"#
                            }
                            "getUpdates" => {
                                r#"{"ok":true,"result":[{"update_id":7,"message":{"message_id":1,"chat":{"id":42,"type":"private"},"from":{"id":42,"username":"owner"},"text":"/start"}}]}"#
                            }
                            "sendMessage" => {
                                r#"{"ok":true,"result":{"message_id":100,"chat":{"id":42,"type":"private"},"text":"ok"}}"#
                            }
                            "editMessageText" => r#"{"ok":true,"result":true}"#,
                            "answerCallbackQuery" => r#"{"ok":true,"result":true}"#,
                            "sendPhoto" => {
                                r#"{"ok":true,"result":{"message_id":101,"chat":{"id":42,"type":"private"}}}"#
                            }
                            "failMe" => r#"{"ok":false,"description":"Unauthorized"}"#,
                            _ => r#"{"ok":false,"description":"unknown method"}"#,
                        };
                        (
                            axum::http::StatusCode::OK,
                            [(axum::http::header::CONTENT_TYPE, "application/json")],
                            json,
                        )
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{addr}"), calls)
    }

    #[tokio::test]
    async fn bot_api_calls_telegram_methods_over_http() {
        let (base, calls) = mock_telegram().await;
        let api = BotApi::new("TOKEN", base);

        let me = api.get_me().await.expect("getMe");
        assert_eq!(me.id, 1);
        assert_eq!(me.username, "th_test_bot");

        let updates = api.get_updates(5, 1).await.expect("getUpdates");
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].update_id, 7);
        assert_eq!(updates[0].message.as_ref().unwrap().text.as_deref(), Some("/start"));

        let mid = api
            .send_message(42, "hello", Some(&menu_keyboard()))
            .await
            .expect("sendMessage");
        assert_eq!(mid, 100);

        api.edit_message_text(42, 100, "edited", Some(&home_keyboard()))
            .await
            .expect("editMessageText");
        api.answer_callback_query("cb-1", "").await.expect("answerCallbackQuery");
        let png = b"\x89PNG\r\n\x1a\nfake-png-bytes";
        api.send_photo(42, png, "Thunderhead screen").await.expect("sendPhoto");

        let calls = calls.lock().unwrap();

        let get_updates = calls.iter().find(|c| c.method == "getUpdates").expect("getUpdates call");
        assert!(get_updates.query.contains("offset=5"), "{}", get_updates.query);
        assert!(get_updates.query.contains("timeout=1"), "{}", get_updates.query);
        assert!(get_updates.query.contains("allowed_updates="), "{}", get_updates.query);

        let send = calls.iter().find(|c| c.method == "sendMessage").expect("sendMessage call");
        let body: Value = serde_json::from_slice(&send.body).expect("json body");
        assert_eq!(body["chat_id"], 42);
        assert_eq!(body["text"], "hello");
        assert_eq!(body["reply_markup"]["inline_keyboard"][0][0]["text"], "🏠 Home");
        assert_eq!(body["reply_markup"]["inline_keyboard"][0][0]["callback_data"], "home");

        let edit = calls.iter().find(|c| c.method == "editMessageText").expect("edit call");
        let body: Value = serde_json::from_slice(&edit.body).expect("json body");
        assert_eq!(body["chat_id"], 42);
        assert_eq!(body["message_id"], 100);
        assert_eq!(body["text"], "edited");
        assert_eq!(body["reply_markup"]["inline_keyboard"][0][0]["callback_data"], "menu");

        let answer = calls
            .iter()
            .find(|c| c.method == "answerCallbackQuery")
            .expect("answerCallbackQuery call");
        let body: Value = serde_json::from_slice(&answer.body).expect("json body");
        assert_eq!(body["callback_query_id"], "cb-1");

        let photo = calls.iter().find(|c| c.method == "sendPhoto").expect("sendPhoto call");
        assert!(
            photo.content_type.starts_with("multipart/form-data; boundary="),
            "{}",
            photo.content_type
        );
        assert!(has(&photo.body, png), "the PNG bytes must be in the multipart body");
        assert!(has(&photo.body, b"name=\"photo\"; filename=\"screenshot.png\""));
        assert!(has(&photo.body, b"name=\"chat_id\"\r\n\r\n42\r\n"));
        assert!(has(&photo.body, b"name=\"caption\"\r\n\r\nThunderhead screen\r\n"));
    }

    #[tokio::test]
    async fn bot_api_surfaces_telegram_errors() {
        let (base, _calls) = mock_telegram().await;
        let api = BotApi::new("TOKEN", base.clone());

        // `ok: false` with a description becomes an error carrying it.
        let resp = api
            .http
            .get(api.method_url("failMe"))
            .send()
            .await
            .expect("send");
        let err = BotApi::read_response::<Value>("failMe", resp)
            .await
            .expect_err("ok:false must be an error");
        assert!(err.to_string().contains("Unauthorized"), "{err}");

        // A wrong token (404 from the mock) is an error too.
        let bad = BotApi::new("WRONG", base);
        assert!(bad.get_me().await.is_err());
    }

    #[test]
    fn send_photo_multipart_layout() {
        let body = send_photo_multipart("BND", 7, "cap", b"PNGDATA");
        let text = String::from_utf8_lossy(&body).into_owned();
        assert!(text.starts_with("--BND\r\nContent-Disposition: form-data; name=\"chat_id\"\r\n\r\n7\r\n"));
        assert!(text.contains("name=\"photo\"; filename=\"screenshot.png\"\r\nContent-Type: image/png\r\n\r\nPNGDATA\r\n"));
        assert!(text.contains("name=\"caption\"\r\n\r\ncap\r\n"));
        assert!(text.ends_with("--BND--\r\n"));

        // No caption: no caption part.
        let body = send_photo_multipart("BND", 7, "", b"X");
        let text = String::from_utf8_lossy(&body).into_owned();
        assert!(!text.contains("caption"), "{text}");
    }
}
