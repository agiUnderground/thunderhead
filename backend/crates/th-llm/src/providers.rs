//! The provider constructors registered in the provider registry (port of the
//! `New*Provider` functions of the Go provider files).

use crate::deepseek::DeepSeekClient;
use crate::openai_compat::{OpenAiCompatClient, OpenAiFlavor};
use crate::provider::{Provider, ProviderConfig};
use crate::LlmError;

/// Provider for OpenAI (and the OpenAI-compatible Groq / OpenRouter endpoints).
#[derive(Clone, Copy, Debug, Default)]
pub struct OpenAiProvider;

impl OpenAiProvider {
    /// Create the OpenAI provider.
    pub fn new() -> OpenAiProvider {
        OpenAiProvider
    }
}

/// Create the OpenAI provider (Go's `NewOpenAIProvider`).
pub fn new_openai_provider() -> OpenAiProvider {
    OpenAiProvider::new()
}

impl Provider for OpenAiProvider {
    fn name(&self) -> &'static str {
        "openai"
    }

    fn create_client(&self, config: ProviderConfig) -> Result<Box<dyn crate::Client>, LlmError> {
        Ok(Box::new(OpenAiCompatClient::new(config, OpenAiFlavor::OPENAI)?))
    }
}

/// Provider for Anthropic's OpenAI-compatible endpoint.
#[derive(Clone, Copy, Debug, Default)]
pub struct AnthropicProvider;

impl AnthropicProvider {
    /// Create the Anthropic provider.
    pub fn new() -> AnthropicProvider {
        AnthropicProvider
    }
}

/// Create the Anthropic provider (Go's `NewAnthropicProvider`).
pub fn new_anthropic_provider() -> AnthropicProvider {
    AnthropicProvider::new()
}

impl Provider for AnthropicProvider {
    fn name(&self) -> &'static str {
        "anthropic"
    }

    fn create_client(&self, config: ProviderConfig) -> Result<Box<dyn crate::Client>, LlmError> {
        Ok(Box::new(OpenAiCompatClient::new(config, OpenAiFlavor::ANTHROPIC)?))
    }
}

/// Provider for Google Gemini's OpenAI-compatible endpoint.
#[derive(Clone, Copy, Debug, Default)]
pub struct GeminiProvider;

impl GeminiProvider {
    /// Create the Gemini provider.
    pub fn new() -> GeminiProvider {
        GeminiProvider
    }
}

/// Create the Gemini provider (Go's `NewGeminiProvider`).
pub fn new_gemini_provider() -> GeminiProvider {
    GeminiProvider::new()
}

impl Provider for GeminiProvider {
    fn name(&self) -> &'static str {
        "gemini"
    }

    fn create_client(&self, config: ProviderConfig) -> Result<Box<dyn crate::Client>, LlmError> {
        Ok(Box::new(OpenAiCompatClient::new(config, OpenAiFlavor::GEMINI)?))
    }
}

/// Provider for MiniMax.
#[derive(Clone, Copy, Debug, Default)]
pub struct MiniMaxProvider;

impl MiniMaxProvider {
    /// Create the MiniMax provider.
    pub fn new() -> MiniMaxProvider {
        MiniMaxProvider
    }
}

/// Create the MiniMax provider (Go's `NewMiniMaxProvider`).
pub fn new_minimax_provider() -> MiniMaxProvider {
    MiniMaxProvider::new()
}

impl Provider for MiniMaxProvider {
    fn name(&self) -> &'static str {
        "minimax"
    }

    fn create_client(&self, config: ProviderConfig) -> Result<Box<dyn crate::Client>, LlmError> {
        Ok(Box::new(OpenAiCompatClient::new(config, OpenAiFlavor::MINIMAX)?))
    }
}

/// Provider for Qwen (Alibaba Cloud Model Studio compatible mode).
#[derive(Clone, Copy, Debug, Default)]
pub struct QwenProvider;

impl QwenProvider {
    /// Create the Qwen provider.
    pub fn new() -> QwenProvider {
        QwenProvider
    }
}

/// Create the Qwen provider (Go's `NewQwenProvider`).
pub fn new_qwen_provider() -> QwenProvider {
    QwenProvider::new()
}

impl Provider for QwenProvider {
    fn name(&self) -> &'static str {
        "qwen"
    }

    fn create_client(&self, config: ProviderConfig) -> Result<Box<dyn crate::Client>, LlmError> {
        Ok(Box::new(OpenAiCompatClient::new(config, OpenAiFlavor::QWEN)?))
    }
}

/// Provider for z.ai.
#[derive(Clone, Copy, Debug, Default)]
pub struct ZaiProvider;

impl ZaiProvider {
    /// Create the z.ai provider.
    pub fn new() -> ZaiProvider {
        ZaiProvider
    }
}

/// Create the z.ai provider (Go's `NewZAIProvider`).
pub fn new_zai_provider() -> ZaiProvider {
    ZaiProvider::new()
}

impl Provider for ZaiProvider {
    fn name(&self) -> &'static str {
        "zai"
    }

    fn create_client(&self, config: ProviderConfig) -> Result<Box<dyn crate::Client>, LlmError> {
        Ok(Box::new(OpenAiCompatClient::new(config, OpenAiFlavor::ZAI)?))
    }
}

/// Provider for DeepSeek.
#[derive(Clone, Copy, Debug, Default)]
pub struct DeepSeekProvider;

impl DeepSeekProvider {
    /// Create the DeepSeek provider.
    pub fn new() -> DeepSeekProvider {
        DeepSeekProvider
    }
}

/// Create the DeepSeek provider (Go's `NewDeepSeekProvider`).
pub fn new_deepseek_provider() -> DeepSeekProvider {
    DeepSeekProvider::new()
}

impl Provider for DeepSeekProvider {
    fn name(&self) -> &'static str {
        "deepseek"
    }

    fn create_client(&self, config: ProviderConfig) -> Result<Box<dyn crate::Client>, LlmError> {
        Ok(Box::new(DeepSeekClient::new(config)?))
    }
}
