//! The OpenAI-compatible chat-completion client shared by OpenAI, Anthropic's
//! OpenAI-compatible endpoint, Gemini, MiniMax, Qwen and z.ai (port of
//! `openai_provider.go`, `anthropic_provider.go`, `gemini_provider.go`,
//! `minimax_provider.go`, `qwen_provider.go` and `zai_provider.go`).
//!
//! The Go providers differ only in which request parameters they send and
//! which response-format modes they support, so they all use this client with
//! a provider-specific [`OpenAiFlavor`].

use std::io::BufRead;

use reqwest::Url;
use serde_json::{json, Map, Value};
use th_core::Ctx;

use crate::http::{
    api_error_text, apply_auth, build_http_client, ctx_check, http_error_text, is_retryable_status,
    join_base_url, parse_json_body, retry_delay, DEFAULT_MAX_RETRIES, DEFAULT_TIMEOUT,
};
use crate::provider::{
    ChatCompletionRequest, ChatCompletionResponse, ChatCompletionStream, ChatCompletionStreamResponse,
    Client, Message, ProviderConfig, TokenEstimate, ROLE_SYSTEM, wire_messages,
};
use crate::response_format::{openai_response_format, ResponseFormatSupport};
use crate::stream::{SseDecoder, StreamStyle};
use crate::LlmError;

/// The instruction appended to the first system message in JSON mode.
pub(crate) const JSON_ONLY_SUFFIX: &str =
    " You must respond with valid JSON only. No markdown, no explanations, just clean JSON.";

/// The provider-specific behaviour of an OpenAI-compatible endpoint.
#[derive(Clone, Copy, Debug)]
pub struct OpenAiFlavor {
    /// The API name used in error messages ("OpenAI", "z.ai", ...).
    pub api_name: &'static str,
    /// Which `response_format` modes the endpoint supports.
    pub response_format: ResponseFormatSupport,
    /// Whether `presence_penalty` is sent.
    pub presence_penalty: bool,
    /// Whether `thinking_level` is sent as `reasoning_effort`.
    pub thinking_level: bool,
}

impl OpenAiFlavor {
    const fn new(
        api_name: &'static str,
        json_object: bool,
        json_schema: bool,
        presence_penalty: bool,
        thinking_level: bool,
    ) -> OpenAiFlavor {
        OpenAiFlavor {
            api_name,
            response_format: ResponseFormatSupport { json_object, json_schema },
            presence_penalty,
            thinking_level,
        }
    }

    /// OpenAI itself: JSON schema + object, presence penalty, thinking level.
    pub const OPENAI: OpenAiFlavor = OpenAiFlavor::new("OpenAI", true, true, true, true);
    /// Anthropic's OpenAI-compatible endpoint: it rejects `json_object` but
    /// accepts a strict schema; no presence penalty or thinking level.
    pub const ANTHROPIC: OpenAiFlavor = OpenAiFlavor::new("Anthropic", false, true, false, false);
    /// Gemini's OpenAI-compatible endpoint: no `presence_penalty` on many
    /// models, `reasoning_effort` for thinking models.
    pub const GEMINI: OpenAiFlavor = OpenAiFlavor::new("Gemini", true, true, false, true);
    /// MiniMax: no `response_format` at all.
    pub const MINIMAX: OpenAiFlavor = OpenAiFlavor::new("MiniMax", false, false, true, false);
    /// Qwen (DashScope compatible mode): JSON object mode only.
    pub const QWEN: OpenAiFlavor = OpenAiFlavor::new("Qwen", true, false, true, false);
    /// z.ai: JSON object mode only.
    pub const ZAI: OpenAiFlavor = OpenAiFlavor::new("z.ai", true, false, true, false);
}

/// An OpenAI-compatible chat-completion client.
pub struct OpenAiCompatClient {
    http: reqwest::blocking::Client,
    config: ProviderConfig,
    flavor: OpenAiFlavor,
    /// The effective retry count (the OpenAI SDK defaults to 2).
    max_retries: usize,
}

impl OpenAiCompatClient {
    /// Create a client for the given flavor and configuration.
    pub fn new(config: ProviderConfig, flavor: OpenAiFlavor) -> Result<OpenAiCompatClient, LlmError> {
        let http = build_http_client(&config, Some(DEFAULT_TIMEOUT))?;
        let max_retries = if config.max_retries > 0 {
            config.max_retries as usize
        } else {
            DEFAULT_MAX_RETRIES as usize
        };
        Ok(OpenAiCompatClient { http, config, flavor, max_retries })
    }

    fn endpoint(&self) -> Result<Url, LlmError> {
        join_base_url(&self.config.base_url, "chat/completions")
    }

    /// Append the JSON-only instruction to the first system message in JSON
    /// mode, exactly like the Go clients do (they mutate the caller's first
    /// message).
    fn apply_json_mode_suffix(req: &mut ChatCompletionRequest) {
        if req.json_mode
            && let Some(first) = req.messages.first_mut()
            && first.role == ROLE_SYSTEM
        {
            first.content.push_str(JSON_ONLY_SUFFIX);
        }
    }

    /// Build the JSON request body for the endpoint.
    fn request_body(&self, req: &ChatCompletionRequest, stream: bool) -> Value {
        let mut body = Map::new();
        if !req.model.is_empty() {
            body.insert("model".to_string(), json!(req.model));
        }
        if !req.messages.is_empty() {
            body.insert("messages".to_string(), Value::Array(wire_messages(&req.messages)));
        }
        // The Go clients always set temperature and max_tokens through
        // `openai.Float` / `openai.Int`, so both are sent even when 0.
        body.insert("temperature".to_string(), json!(req.temperature));
        body.insert("max_tokens".to_string(), json!(req.max_tokens));
        if self.flavor.presence_penalty && req.presence_penalty != 0.0 {
            body.insert("presence_penalty".to_string(), json!(req.presence_penalty));
        }
        if let Some(format) = openai_response_format(req, self.flavor.response_format) {
            body.insert("response_format".to_string(), format.to_json());
        }
        if self.flavor.thinking_level && !req.thinking_level.is_empty() {
            body.insert("reasoning_effort".to_string(), json!(req.thinking_level));
        }
        if stream {
            body.insert("stream".to_string(), json!(true));
        }
        Value::Object(body)
    }

    /// POST a JSON body and decode the JSON response, retrying retryable
    /// failures up to the configured retry count.
    fn post_json(&self, ctx: &Ctx, url: &Url, body: &Value) -> Result<Value, LlmError> {
        let payload = serde_json::to_vec(body).map_err(|e| LlmError::Encode(e.to_string()))?;
        let max_attempts = 1 + self.max_retries;
        let mut attempt = 0usize;
        loop {
            ctx_check(ctx)?;
            let response =
                apply_auth(self.http.post(url.clone()), &self.config.api_key).body(payload.clone()).send();
            let response = match response {
                Ok(r) => r,
                Err(e) => {
                    if attempt + 1 < max_attempts {
                        std::thread::sleep(retry_delay(attempt));
                        attempt += 1;
                        continue;
                    }
                    return Err(LlmError::Http(http_error_text(&e)));
                }
            };
            let status = response.status();
            let text = response.text().map_err(|e| LlmError::Http(http_error_text(&e)))?;
            if status.is_success() {
                return parse_json_body(&text);
            }
            let err = LlmError::Api(api_error_text("POST", url, status, &text));
            if attempt + 1 < max_attempts && is_retryable_status(status) {
                std::thread::sleep(retry_delay(attempt));
                attempt += 1;
                continue;
            }
            return Err(err);
        }
    }

    /// Send a request and retry once without `response_format` when the
    /// endpoint rejects it (an older model or a proxy without structured
    /// output).
    fn post_chat(&self, ctx: &Ctx, url: &Url, body: &mut Value) -> Result<Value, LlmError> {
        match self.post_json(ctx, url, body) {
            Err(err) if err.is_response_format_unsupported() && body.get("response_format").is_some() => {
                eprintln!(
                    "{} rejected response_format ({err}); retrying without it",
                    self.flavor.api_name
                );
                if let Some(obj) = body.as_object_mut() {
                    obj.remove("response_format");
                }
                self.post_json(ctx, url, body)
            }
            other => other,
        }
    }

    /// Open an SSE stream for a request body.
    fn open_stream(&self, ctx: &Ctx, url: &Url, body: &Value) -> Result<reqwest::blocking::Response, LlmError> {
        ctx_check(ctx)?;
        let payload = serde_json::to_vec(body).map_err(|e| LlmError::Encode(e.to_string()))?;
        let response = apply_auth(self.http.post(url.clone()), &self.config.api_key)
            .body(payload)
            .send()
            .map_err(|e| LlmError::Http(http_error_text(&e)))?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().unwrap_or_default();
            return Err(LlmError::Api(api_error_text("POST", url, status, &text)));
        }
        Ok(response)
    }
}

impl Client for OpenAiCompatClient {
    fn close(&self) -> Result<(), LlmError> {
        Ok(())
    }

    fn create_chat_completion(
        &self,
        ctx: &Ctx,
        req: &mut ChatCompletionRequest,
    ) -> Result<ChatCompletionResponse, LlmError> {
        Self::apply_json_mode_suffix(req);
        let url = self.endpoint()?;
        let mut body = self.request_body(req, false);
        let value = self.post_chat(ctx, &url, &mut body)?;
        if value.is_null() {
            return Err(LlmError::NilResponse(self.flavor.api_name.to_string()));
        }
        serde_json::from_value::<ChatCompletionResponse>(value)
            .map_err(|e| LlmError::Decode(format!("failed to decode response: {e}")))
    }

    fn create_chat_completion_stream(
        &self,
        ctx: &Ctx,
        req: &mut ChatCompletionRequest,
    ) -> Result<Box<dyn ChatCompletionStream>, LlmError> {
        Self::apply_json_mode_suffix(req);
        let url = self.endpoint()?;
        let body = self.request_body(req, true);
        let response = self.open_stream(ctx, &url, &body)?;
        Ok(Box::new(OpenAiCompatStream::new(std::io::BufReader::new(response))))
    }

    fn estimate_tokens_from_messages(&self, messages: &[Message]) -> TokenEstimate {
        let total_chars: usize = messages.iter().map(|m| m.content.len()).sum();
        let estimated = (total_chars / 4).max(1);
        TokenEstimate { estimated_tokens: estimated.min(i32::MAX as usize) as i32 }
    }
}

/// A streaming OpenAI-compatible chat completion.
pub struct OpenAiCompatStream<R: BufRead = std::io::BufReader<reqwest::blocking::Response>> {
    decoder: SseDecoder<R>,
}

impl<R: BufRead> OpenAiCompatStream<R> {
    /// Wrap an already-open byte stream.
    pub fn new(reader: R) -> OpenAiCompatStream<R> {
        OpenAiCompatStream { decoder: SseDecoder::new(reader, StreamStyle::OpenAi) }
    }
}

impl<R: BufRead + Send> ChatCompletionStream for OpenAiCompatStream<R> {
    fn recv(&mut self) -> Result<ChatCompletionStreamResponse, LlmError> {
        self.decoder.next_chunk()
    }

    fn close(&mut self) -> Result<(), LlmError> {
        self.decoder.close();
        Ok(())
    }
}
