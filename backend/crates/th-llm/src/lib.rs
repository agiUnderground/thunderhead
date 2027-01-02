//! LLM providers: the provider/client traits, the OpenAI-compatible and
//! DeepSeek HTTP chat-completion clients (blocking + SSE streaming), the
//! `response_format` helpers and the provider registry.
//!
//! Port of `backend/internal/llm` (`provider.go`, `client.go`,
//! `response_format.go`, `openai_provider.go`, `deepseek_provider.go`,
//! `anthropic_provider.go`, `gemini_provider.go`, `minimax_provider.go`,
//! `qwen_provider.go`, `zai_provider.go`).

pub mod client;
pub mod deepseek;
pub mod error;
pub mod http;
pub mod openai_compat;
pub mod provider;
pub mod providers;
pub mod response_format;
pub mod stream;

pub use client::{
    PROVIDERS, default_base_url_for_provider, default_model_for_provider, get_client_for,
    get_llm_client, initialize_llm, provider_names, reload_llm, resolve_model,
};
pub use deepseek::{DEFAULT_DEEPSEEK_MODEL, DeepSeekClient, DeepSeekStream};
pub use error::LlmError;
pub use openai_compat::{OpenAiCompatClient, OpenAiCompatStream, OpenAiFlavor};
pub use provider::{
    ChatCompletionChoice, ChatCompletionMessage, ChatCompletionRequest, ChatCompletionResponse,
    ChatCompletionStream, ChatCompletionStreamChoice, ChatCompletionStreamDelta,
    ChatCompletionStreamResponse, Client, Message, Provider, ProviderConfig, ROLE_ASSISTANT,
    ROLE_SYSTEM, ROLE_USER, TokenEstimate,
};
pub use providers::{
    AnthropicProvider, DeepSeekProvider, GeminiProvider, MiniMaxProvider, OpenAiProvider, QwenProvider,
    ZaiProvider, new_anthropic_provider, new_deepseek_provider, new_gemini_provider,
    new_minimax_provider, new_openai_provider, new_qwen_provider, new_zai_provider,
};
pub use response_format::{
    ResponseFormat, ResponseFormatSupport, is_response_format_unsupported_error,
    is_response_format_unsupported_message, openai_response_format,
};
