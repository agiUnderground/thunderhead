//! The provider / client traits and the shared request and response types
//! (port of `provider.go`).

use std::time::Duration;

use serde::{Deserialize, Serialize};
use th_core::Ctx;

use crate::LlmError;

/// Message roles (the Go `RoleSystem` / `RoleUser` / `RoleAssistant`).
pub const ROLE_SYSTEM: &str = "system";
/// The user role.
pub const ROLE_USER: &str = "user";
/// The assistant role.
pub const ROLE_ASSISTANT: &str = "assistant";

/// One chat message.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    pub content: String,
}

impl Message {
    /// A message with the given role and content.
    pub fn new(role: impl Into<String>, content: impl Into<String>) -> Message {
        Message { role: role.into(), content: content.into() }
    }

    /// A system message.
    pub fn system(content: impl Into<String>) -> Message {
        Message::new(ROLE_SYSTEM, content)
    }

    /// A user message.
    pub fn user(content: impl Into<String>) -> Message {
        Message::new(ROLE_USER, content)
    }

    /// An assistant message.
    pub fn assistant(content: impl Into<String>) -> Message {
        Message::new(ROLE_ASSISTANT, content)
    }
}

fn is_zero_f64(v: &f64) -> bool {
    *v == 0.0
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// A chat-completion request, shared by every provider.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatCompletionRequest {
    #[serde(default)]
    pub model: String,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub temperature: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub presence_penalty: f64,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub max_tokens: i32,
    #[serde(default)]
    pub messages: Vec<Message>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub stream: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub json_mode: bool,
    /// Optional strict JSON schema for providers with structured output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json_schema: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub thinking_level: String,
}

/// The messages as sent on the wire: the role is normalized to
/// system/user/assistant (unknown roles become `"user"`), mirroring the Go
/// `convertMessagesToOpenAI` / `convertMessagesToDeepSeek` helpers.
pub(crate) fn wire_messages(messages: &[Message]) -> Vec<serde_json::Value> {
    messages
        .iter()
        .map(|m| {
            let role = match m.role.as_str() {
                ROLE_SYSTEM => ROLE_SYSTEM,
                ROLE_ASSISTANT => ROLE_ASSISTANT,
                _ => ROLE_USER,
            };
            serde_json::json!({"role": role, "content": m.content})
        })
        .collect()
}

/// A non-streaming chat-completion response.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCompletionResponse {
    #[serde(default)]
    pub choices: Vec<ChatCompletionChoice>,
}

/// One choice of a non-streaming response.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCompletionChoice {
    #[serde(default)]
    pub message: ChatCompletionMessage,
}

/// The assistant message of a choice.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCompletionMessage {
    #[serde(default)]
    pub content: String,
}

/// One streamed chunk.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCompletionStreamResponse {
    #[serde(default)]
    pub choices: Vec<ChatCompletionStreamChoice>,
}

/// One choice of a streamed chunk.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCompletionStreamChoice {
    #[serde(default)]
    pub delta: ChatCompletionStreamDelta,
}

/// The incremental content of a streamed choice.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCompletionStreamDelta {
    #[serde(default)]
    pub content: String,
}

/// A token-count estimate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenEstimate {
    #[serde(rename = "estimated_tokens")]
    pub estimated_tokens: i32,
}

/// Configuration for creating one provider client (the Go `ProviderConfig`).
#[derive(Clone, Default)]
pub struct ProviderConfig {
    /// The API key sent as `Authorization: Bearer <key>`.
    pub api_key: String,
    /// The API base URL (for example `https://api.openai.com/v1`).
    pub base_url: String,
    /// The model ID the client is bound to.
    pub model_id: String,
    /// Per-request timeout (zero means the provider default).
    pub timeout: Duration,
    /// How many times a retryable request is retried (Go's `MaxRetries`).
    pub max_retries: i32,
    /// Maximum accepted request size in bytes.
    pub max_size: i64,
    /// Verbose SDK logging (the Go `Debug` flag).
    pub debug: bool,
    /// A preconfigured HTTP client (for example one with a custom transport).
    pub http_client: Option<reqwest::blocking::Client>,
}

impl std::fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("api_key", &"<redacted>")
            .field("base_url", &self.base_url)
            .field("model_id", &self.model_id)
            .field("timeout", &self.timeout)
            .field("max_retries", &self.max_retries)
            .field("max_size", &self.max_size)
            .field("debug", &self.debug)
            .field("http_client", &self.http_client.is_some())
            .finish()
    }
}

/// A provider factory: creates configured clients for one API family.
pub trait Provider: Send + Sync {
    /// The provider name (Go's `Name`, e.g. `"openai"`).
    fn name(&self) -> &'static str;

    /// Create a client for the given configuration (Go's `CreateClient`).
    fn create_client(&self, config: ProviderConfig) -> Result<Box<dyn Client>, LlmError>;
}

/// An LLM client bound to one provider and model.
pub trait Client: Send + Sync {
    /// Release any resources held by the client (no-op for HTTP clients).
    fn close(&self) -> Result<(), LlmError>;

    /// Create a non-streaming chat completion.
    ///
    /// Mirrors the Go signature: the request is borrowed mutably because the
    /// providers append the JSON-only instruction to the first system message
    /// when `json_mode` is set, exactly like the Go clients do.
    fn create_chat_completion(
        &self,
        ctx: &Ctx,
        req: &mut ChatCompletionRequest,
    ) -> Result<ChatCompletionResponse, LlmError>;

    /// Create a streaming chat completion.
    fn create_chat_completion_stream(
        &self,
        ctx: &Ctx,
        req: &mut ChatCompletionRequest,
    ) -> Result<Box<dyn ChatCompletionStream>, LlmError>;

    /// Estimate the number of tokens in the messages.
    fn estimate_tokens_from_messages(&self, messages: &[Message]) -> TokenEstimate;
}

/// A streaming chat-completion response.
///
/// `recv` returns each chunk in order and [`LlmError::Eof`] once the stream is
/// finished. The final chunk (the one carrying `finish_reason`) is returned as
/// `Ok` before the following call reports EOF, so no content is lost.
pub trait ChatCompletionStream: Send {
    /// Receive the next chunk.
    fn recv(&mut self) -> Result<ChatCompletionStreamResponse, LlmError>;

    /// Close the stream.
    fn close(&mut self) -> Result<(), LlmError>;
}
