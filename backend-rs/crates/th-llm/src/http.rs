//! Shared HTTP plumbing for the provider clients: URL joining, the blocking
//! HTTP client, context checks and provider error formatting.

use std::time::Duration;

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{StatusCode, Url};
use serde_json::Value;
use th_core::{Ctx, CtxErr};

use crate::provider::ProviderConfig;
use crate::LlmError;

/// The default per-request timeout (Go's `5 * time.Minute`).
pub(crate) const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The default retry count (Go's `MaxRetries: 2`).
pub(crate) const DEFAULT_MAX_RETRIES: i32 = 2;

/// Return the context error when `ctx` is already done.
pub(crate) fn ctx_check(ctx: &Ctx) -> Result<(), LlmError> {
    match ctx.err() {
        None => Ok(()),
        Some(CtxErr::Canceled) => Err(LlmError::Canceled),
        Some(CtxErr::DeadlineExceeded) => Err(LlmError::DeadlineExceeded),
    }
}

/// Join a provider base URL with a request path.
///
/// Mirrors `openai-go`'s `option.WithBaseURL` + `url.URL.Parse`: a non-empty
/// path gets a trailing slash before the relative request path is resolved, so
/// `https://api.openai.com/v1` + `chat/completions` becomes
/// `https://api.openai.com/v1/chat/completions` (and `https://api.anthropic.com/v1/`
/// keeps its trailing slash).
pub(crate) fn join_base_url(base: &str, path: &str) -> Result<Url, LlmError> {
    let invalid = |reason: String| LlmError::InvalidBaseUrl { url: base.to_string(), reason };
    let mut url = Url::parse(base).map_err(|e| invalid(e.to_string()))?;
    if !url.path().is_empty() && !url.path().ends_with('/') {
        let with_slash = format!("{}/", url.path());
        url.set_path(&with_slash);
    }
    url.join(path.trim_start_matches('/')).map_err(|e| invalid(e.to_string()))
}

/// Build (or reuse) the blocking HTTP client for a provider.
///
/// `default_timeout` is used when the configuration leaves the timeout at
/// zero; `None` means "no timeout" (Go's `http.Client{Timeout: 0}` for the
/// DeepSeek SDK).
pub(crate) fn build_http_client(
    config: &ProviderConfig,
    default_timeout: Option<Duration>,
) -> Result<reqwest::blocking::Client, LlmError> {
    if let Some(client) = &config.http_client {
        return Ok(client.clone());
    }
    let timeout = if config.timeout.is_zero() { default_timeout } else { Some(config.timeout) };
    let mut builder = reqwest::blocking::Client::builder();
    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }
    builder.build().map_err(|e| LlmError::HttpClient(e.to_string()))
}

/// True for the HTTP status codes the OpenAI SDK retries (408, 409, 429 and
/// any 5xx).
pub(crate) fn is_retryable_status(status: StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 409 | 429) || status.is_server_error()
}

/// The SDK's retry backoff: `0.5 s * 2^attempt`.
pub(crate) fn retry_delay(attempt: usize) -> Duration {
    Duration::from_millis(500u64.saturating_mul(1u64 << attempt.min(6)))
}

/// Set the headers every provider request carries.
pub(crate) fn apply_auth(builder: reqwest::blocking::RequestBuilder, api_key: &str) -> reqwest::blocking::RequestBuilder {
    let mut builder = builder
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json");
    if !api_key.is_empty() {
        builder = builder.header(AUTHORIZATION, format!("Bearer {api_key}"));
    }
    builder
}

/// The OpenAI SDK's API error text:
/// `POST "<url>": <status> <reason> <body>`.
pub(crate) fn api_error_text(method: &str, url: &Url, status: StatusCode, body: &str) -> String {
    format!(
        "{method} {url:?}: {} {} {body}",
        status.as_u16(),
        status.canonical_reason().unwrap_or("")
    )
}

/// Extract the text of a JSON value the way `gjson.Value.String()` does: a
/// JSON string yields its content, anything else its JSON text.
pub(crate) fn json_value_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Format a `reqwest` error together with its source chain (the top-level
/// Display omits the underlying cause, which hides connection resets).
pub(crate) fn http_error_text(err: &reqwest::Error) -> String {
    let mut text = err.to_string();
    let mut source = std::error::Error::source(err);
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// Parse a response body into JSON. A body that is literally `null` yields
/// `Value::Null` (the caller maps that to `NilResponse`, like Go's nil
/// `*ChatCompletion` response).
pub(crate) fn parse_json_body(body: &str) -> Result<Value, LlmError> {
    serde_json::from_str(body).map_err(|e| LlmError::Decode(format!("failed to decode response: {e}")))
}
