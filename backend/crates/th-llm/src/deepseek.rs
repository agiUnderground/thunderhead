//! The DeepSeek provider (port of `deepseek_provider.go`, which wraps
//! `github.com/trustsight-io/deepseek-go` v0.1.1).
//!
//! The DeepSeek SDK differs from the OpenAI one in a few observable ways:
//!
//! * the request body omits zero `temperature` / `max_tokens` /
//!   `presence_penalty` and carries `json_mode` next to the explicit
//!   `response_format: {"type":"json_object"}` JSON-mode fix-up;
//! * the JSON-only instruction is NOT appended to the system message;
//! * errors are rendered as `deepseek: <message> (code: .., type: .., status: ..)`;
//! * streaming is line-oriented (`data: ` prefix, `[DONE]`) and never ends on
//!   `finish_reason`;
//! * token estimation weights CJK characters differently.

use std::io::BufRead;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use th_core::Ctx;

use crate::http::{apply_auth, build_http_client, ctx_check, http_error_text};
use crate::provider::{
    ChatCompletionRequest, ChatCompletionResponse, ChatCompletionStream, ChatCompletionStreamResponse,
    Client, Message, ProviderConfig, TokenEstimate, wire_messages,
};
use crate::stream::{SseDecoder, StreamStyle};
use crate::LlmError;

/// The model the DeepSeek SDK falls back to when the request has none.
pub const DEFAULT_DEEPSEEK_MODEL: &str = "deepseek-chat";

/// The DeepSeek API error body.
#[derive(Debug, Default, Deserialize)]
struct DeepSeekApiError {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    message: String,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    param: String,
}

impl DeepSeekApiError {
    /// `APIError.Error()` of the SDK.
    fn render(&self, status: u16) -> String {
        format!(
            "deepseek: {} (code: {}, type: {}, status: {status})",
            self.message, self.code, self.kind
        )
    }

    /// `errors.HandleErrorResp`, used for streaming failures.
    fn handle(&self, status: u16, retry_after: Option<i64>) -> String {
        match status {
            401 => format!("deepseek: authentication failed: {}", self.message),
            403 => format!(
                "deepseek: invalid request parameter '{}': {}",
                self.param, self.message
            ),
            404 if self.kind == "model_not_found" => {
                format!("deepseek: model '{}' not found: {}", self.param, self.message)
            }
            429 => format!(
                "deepseek: rate limit exceeded, retry after {} seconds: {}",
                retry_after.unwrap_or(0),
                self.message
            ),
            other => format!("deepseek: request failed with status {other}: {}", self.message),
        }
    }
}

/// A DeepSeek chat-completion client.
pub struct DeepSeekClient {
    http: reqwest::blocking::Client,
    config: ProviderConfig,
}

impl DeepSeekClient {
    /// Create a DeepSeek client. An empty API key is rejected like the SDK
    /// does.
    pub fn new(config: ProviderConfig) -> Result<DeepSeekClient, LlmError> {
        if config.api_key.is_empty() {
            return Err(LlmError::MissingApiKey);
        }
        // Go's DeepSeek provider passes `http.Client{Timeout: config.Timeout}`
        // (zero means no timeout).
        let http = build_http_client(&config, None)?;
        Ok(DeepSeekClient { http, config })
    }

    fn endpoint(&self) -> Result<reqwest::Url, LlmError> {
        // The DeepSeek SDK joins with a plain `baseURL + "/" + path`.
        let base = self.config.base_url.trim_end_matches('/');
        let path = "chat/completions";
        reqwest::Url::parse(&format!("{base}/{path}")).map_err(|e| LlmError::InvalidBaseUrl {
            url: self.config.base_url.clone(),
            reason: e.to_string(),
        })
    }

    /// Build the DeepSeek request body (the SDK's `ChatCompletionRequest`
    /// JSON tags, all optional fields `omitempty`).
    fn request_body(req: &ChatCompletionRequest) -> Value {
        let mut body = Map::new();
        if !req.model.is_empty() {
            body.insert("model".to_string(), json!(req.model));
        }
        body.insert("messages".to_string(), Value::Array(wire_messages(&req.messages)));
        if req.temperature != 0.0 {
            body.insert("temperature".to_string(), json!(req.temperature));
        }
        if req.max_tokens != 0 {
            body.insert("max_tokens".to_string(), json!(req.max_tokens));
        }
        if req.presence_penalty != 0.0 {
            body.insert("presence_penalty".to_string(), json!(req.presence_penalty));
        }
        if req.stream {
            body.insert("stream".to_string(), json!(true));
        }
        if req.json_mode {
            // The SDK's JSONMode field is also serialized, and the documented
            // response_format parameter is set explicitly next to it.
            body.insert("json_mode".to_string(), json!(true));
            body.insert("response_format".to_string(), json!({"type": "json_object"}));
        }
        Value::Object(body)
    }

    fn decode_error(status: reqwest::StatusCode, body: &str) -> LlmError {
        match serde_json::from_str::<DeepSeekApiError>(body) {
            Ok(api) => LlmError::Api(api.render(status.as_u16())),
            Err(_) => LlmError::Api(format!("api error (status {}): {body}", status.as_u16())),
        }
    }

    /// POST a JSON body and decode the response.
    fn post_json(&self, ctx: &Ctx, url: &reqwest::Url, body: &Value) -> Result<Value, LlmError> {
        ctx_check(ctx)?;
        let payload = serde_json::to_vec(body).map_err(|e| LlmError::Encode(e.to_string()))?;
        let response = apply_auth(self.http.post(url.clone()), &self.config.api_key)
            .body(payload)
            .send()
            .map_err(|e| LlmError::Http(http_error_text(&e)))?;
        let status = response.status();
        let text = response.text().map_err(|e| LlmError::Http(http_error_text(&e)))?;
        if status.as_u16() != 200 {
            return Err(Self::decode_error(status, &text));
        }
        serde_json::from_str(&text)
            .map_err(|e| LlmError::Decode(format!("error decoding response: {e}")))
    }
}

impl Client for DeepSeekClient {
    fn close(&self) -> Result<(), LlmError> {
        Ok(())
    }

    fn create_chat_completion(
        &self,
        ctx: &Ctx,
        req: &mut ChatCompletionRequest,
    ) -> Result<ChatCompletionResponse, LlmError> {
        if req.messages.is_empty() {
            return Err(LlmError::Api(
                "deepseek: invalid request parameter 'messages': cannot be empty".to_string(),
            ));
        }
        if req.model.is_empty() {
            req.model = DEFAULT_DEEPSEEK_MODEL.to_string();
        }
        let url = self.endpoint()?;
        let mut body = Self::request_body(req);
        let mut result = self.post_json(ctx, &url, &body);
        if let Err(err) = &result
            && err.is_response_format_unsupported()
            && body.get("response_format").is_some()
        {
            eprintln!("DeepSeek rejected response_format ({err}); retrying without it");
            if let Some(obj) = body.as_object_mut() {
                obj.remove("response_format");
            }
            result = self.post_json(ctx, &url, &body);
        }
        let value = result?;
        if value.is_null() {
            return Ok(ChatCompletionResponse::default());
        }
        serde_json::from_value::<ChatCompletionResponse>(value)
            .map_err(|e| LlmError::Decode(format!("error decoding response: {e}")))
    }

    fn create_chat_completion_stream(
        &self,
        ctx: &Ctx,
        req: &mut ChatCompletionRequest,
    ) -> Result<Box<dyn ChatCompletionStream>, LlmError> {
        if req.messages.is_empty() {
            return Err(LlmError::Api(
                "deepseek: invalid request parameter 'messages': cannot be empty".to_string(),
            ));
        }
        req.stream = true;
        if req.model.is_empty() {
            req.model = DEFAULT_DEEPSEEK_MODEL.to_string();
        }
        let url = self.endpoint()?;
        let body = Self::request_body(req);
        let payload = serde_json::to_vec(&body).map_err(|e| LlmError::Encode(e.to_string()))?;
        ctx_check(ctx)?;
        let response = apply_auth(self.http.post(url.clone()), &self.config.api_key)
            .body(payload)
            .send()
            .map_err(|e| LlmError::Http(http_error_text(&e)))?;
        let status = response.status();
        if !(200..300).contains(&status.as_u16()) {
            let retry_after = parse_retry_after(
                response.headers().get("retry-after").and_then(|v| v.to_str().ok()),
            );
            let text = response.text().unwrap_or_default();
            let api: DeepSeekApiError = serde_json::from_str(&text)
                .map_err(|e| LlmError::Api(format!("failed to decode error response: {e}")))?;
            return Err(LlmError::Api(api.handle(status.as_u16(), retry_after)));
        }
        Ok(Box::new(DeepSeekStream::new(std::io::BufReader::new(response))))
    }

    fn estimate_tokens_from_messages(&self, messages: &[Message]) -> TokenEstimate {
        let mut total: i32 = 0;
        for msg in messages {
            // Approximate tokens for the role, then the content.
            total += 3;
            total += estimate_token_count(&msg.content);
        }
        TokenEstimate { estimated_tokens: total }
    }
}

/// Parse a `Retry-After` header the way `HandleErrorResp` does.
fn parse_retry_after(value: Option<&str>) -> Option<i64> {
    let value = value?;
    if value.is_empty() {
        return None;
    }
    Some(value.trim().parse::<i64>().unwrap_or(60))
}

/// DeepSeek's per-text token estimate (`EstimateTokenCount`): CJK characters
/// count 0.6 tokens, letters, digits, punctuation and symbols 0.3, rounded to
/// the nearest integer with a floor of 1.
pub(crate) fn estimate_token_count(text: &str) -> i32 {
    let mut total = 0.0f64;
    for r in text.chars() {
        if is_han(r) {
            total += 0.6;
        } else if r.is_alphabetic() || r.is_numeric() || is_punct_or_symbol(r) {
            total += 0.3;
        }
    }
    let estimated = (total + 0.5) as i32;
    estimated.max(1)
}

/// True for the Han script blocks (`unicode.Han` in Go).
fn is_han(r: char) -> bool {
    matches!(
        r as u32,
        0x2E80..=0x2E99
            | 0x2E9B..=0x2EF3
            | 0x2F00..=0x2FD5
            | 0x3005
            | 0x3007
            | 0x3021..=0x3029
            | 0x3038..=0x303B
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFA6D
            | 0xFA70..=0xFAD9
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2EBEF
            | 0x2F800..=0x2FA1F
            | 0x30000..=0x323AF
    )
}

/// Go's `unicode.IsPunct || unicode.IsSymbol` approximation: anything that is
/// not a separator, control character, letter or number.
fn is_punct_or_symbol(r: char) -> bool {
    !r.is_whitespace() && !r.is_control() && !r.is_alphabetic() && !r.is_numeric()
}

/// A streaming DeepSeek chat completion.
pub struct DeepSeekStream<R: BufRead = std::io::BufReader<reqwest::blocking::Response>> {
    decoder: SseDecoder<R>,
}

impl<R: BufRead> DeepSeekStream<R> {
    /// Wrap an already-open byte stream.
    pub fn new(reader: R) -> DeepSeekStream<R> {
        DeepSeekStream { decoder: SseDecoder::new(reader, StreamStyle::DeepSeek) }
    }
}

impl<R: BufRead + Send> ChatCompletionStream for DeepSeekStream<R> {
    fn recv(&mut self) -> Result<ChatCompletionStreamResponse, LlmError> {
        self.decoder.next_chunk()
    }

    fn close(&mut self) -> Result<(), LlmError> {
        self.decoder.close();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_token_count_matches_deepseek_sdk() {
        assert_eq!(estimate_token_count(""), 1);
        assert_eq!(estimate_token_count("a"), 1);
        assert_eq!(estimate_token_count("hello"), 2);
        assert_eq!(estimate_token_count("hello world"), 3);
        assert_eq!(estimate_token_count("你好"), 1);
    }

    #[test]
    fn estimate_tokens_from_messages_adds_role_tokens() {
        let client = DeepSeekClient::new(ProviderConfig {
            api_key: "test-key".to_string(),
            base_url: "http://localhost:1".to_string(),
            ..Default::default()
        })
        .expect("client");
        let est = client.estimate_tokens_from_messages(&[
            Message::system("hello"),
            Message::user("hi"),
        ]);
        // Each message: 3 role tokens + its content estimate (2 for "hello",
        // 1 for "hi").
        assert_eq!(est.estimated_tokens, 9);
    }

    #[test]
    fn request_body_matches_deepseek_sdk_json() {
        let mut req = ChatCompletionRequest {
            model: "deepseek-flash".to_string(),
            messages: vec![Message::system("You answer with JSON only."), Message::user("hi")],
            json_mode: true,
            max_tokens: 600,
            ..Default::default()
        };
        let body = DeepSeekClient::request_body(&req);
        assert_eq!(body["model"], "deepseek-flash");
        assert_eq!(body["max_tokens"], 600);
        assert_eq!(body["json_mode"], true);
        assert_eq!(body["response_format"], json!({"type": "json_object"}));
        // temperature and presence_penalty are omitempty in the SDK.
        assert!(body.get("temperature").is_none());
        assert!(body.get("presence_penalty").is_none());
        assert!(body.get("stream").is_none());
        // JSON mode does not add the OpenAI system-message suffix.
        req.json_mode = false;
        let body = DeepSeekClient::request_body(&req);
        assert!(body.get("response_format").is_none());
        assert!(body.get("json_mode").is_none());
        assert_eq!(body["messages"][0]["content"], "You answer with JSON only.");
    }

    #[test]
    fn api_error_rendering_matches_sdk() {
        let api = DeepSeekApiError {
            code: 400,
            message: "response_format is not supported".to_string(),
            kind: "invalid_request_error".to_string(),
            param: String::new(),
        };
        assert_eq!(
            api.render(400),
            "deepseek: response_format is not supported (code: 400, type: invalid_request_error, status: 400)"
        );
        assert!(LlmError::Api(api.render(400)).is_response_format_unsupported());
        assert_eq!(
            api.handle(401, None),
            "deepseek: authentication failed: response_format is not supported"
        );
        assert_eq!(
            api.handle(429, Some(30)),
            "deepseek: rate limit exceeded, retry after 30 seconds: response_format is not supported"
        );
    }

    #[test]
    fn parse_retry_after_values() {
        assert_eq!(parse_retry_after(None), None);
        assert_eq!(parse_retry_after(Some("")), None);
        assert_eq!(parse_retry_after(Some("30")), Some(30));
        assert_eq!(parse_retry_after(Some("soon")), Some(60));
    }
}
