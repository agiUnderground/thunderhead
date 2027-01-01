//! Errors returned by the LLM provider layer (port of the errors the Go
//! package produces through its provider SDKs and `fmt.Errorf`).

use crate::response_format::is_response_format_unsupported_error;

/// A failure while configuring, calling or streaming an LLM provider.
#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    /// `unknown LLM provider: <name>` (no default model registered).
    #[error("unknown LLM provider: {0}")]
    UnknownProvider(String),
    /// The provider registry has not been initialized yet.
    #[error("LLM provider registry not initialized")]
    NotInitialized,
    /// The provider has no configured API key.
    #[error("no API credentials configured for provider {0:?}")]
    NoCredentials(String),
    /// The provider name is not in the registry.
    #[error("unsupported LLM provider: {0}")]
    UnsupportedProvider(String),
    /// `provider.CreateClient` failed.
    #[error("failed to create LLM client: {0}")]
    CreateClient(String),
    /// The DeepSeek SDK rejects an empty API key.
    #[error("API key cannot be empty")]
    MissingApiKey,
    /// The configured base URL could not be parsed or joined with the path.
    #[error("invalid base URL {url:?}: {reason}")]
    InvalidBaseUrl {
        /// The offending base URL.
        url: String,
        /// Why it was rejected.
        reason: String,
    },
    /// Building the HTTP client failed.
    #[error("failed to build HTTP client: {0}")]
    HttpClient(String),
    /// The request could not be sent or the response could not be read.
    #[error("HTTP request failed: {0}")]
    Http(String),
    /// An error reported by the provider API (or the SDK wrapper around it).
    #[error("{0}")]
    Api(String),
    /// The request body could not be serialized.
    #[error("failed to encode request: {0}")]
    Encode(String),
    /// The response body could not be decoded.
    #[error("{0}")]
    Decode(String),
    /// The SDK returned no response object (an empty / `null` body).
    #[error("received nil response from {0} API")]
    NilResponse(String),
    /// The stream carried an `error` field.
    #[error("received error while streaming: {0}")]
    StreamError(String),
    /// The provider returned no stream at all.
    #[error("failed to create streaming chat completion: stream is nil")]
    StreamNil,
    /// The stream is exhausted (Go's `io.EOF`).
    #[error("end of stream")]
    Eof,
    /// The context was cancelled.
    #[error("the operation was canceled")]
    Canceled,
    /// The context deadline passed.
    #[error("the operation timed out")]
    DeadlineExceeded,
}

impl LlmError {
    /// True when the error reports that the endpoint rejected `response_format`
    /// (an older model or a proxy without structured output), which the
    /// clients answer by retrying without it.
    pub fn is_response_format_unsupported(&self) -> bool {
        is_response_format_unsupported_error(self)
    }

    /// True when this is the end-of-stream marker.
    pub fn is_eof(&self) -> bool {
        matches!(self, LlmError::Eof)
    }
}
