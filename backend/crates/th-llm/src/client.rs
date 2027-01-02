//! The provider registry, the per-provider/model client cache and the
//! process-wide default client (port of `client.go`).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use crate::providers::{
    new_anthropic_provider, new_deepseek_provider, new_gemini_provider, new_minimax_provider,
    new_openai_provider, new_qwen_provider, new_zai_provider,
};
use crate::provider::{Client, Provider, ProviderConfig};
use crate::LlmError;

/// The providers registered by [`initialize_llm`], in registration order.
pub const PROVIDERS: [&str; 9] = [
    "deepseek", "zai", "gemini", "openai", "anthropic", "qwen", "minimax", "groq", "openrouter",
];

/// The timeout configured on every client (`5 * time.Minute`).
const CLIENT_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// The retry count configured on every client (`MaxRetries: 2`).
const CLIENT_MAX_RETRIES: i32 = 2;
/// The maximum request size configured on every client (`50 << 20`).
const CLIENT_MAX_SIZE: i64 = 50 << 20;

/// The Go package's global state: the default client, the client cache and
/// the provider registry.
#[derive(Default)]
struct Registry {
    llm_client: Option<Arc<dyn Client>>,
    client_cache: HashMap<String, Arc<dyn Client>>,
    provider_registry: Option<HashMap<String, Arc<dyn Provider>>>,
}

static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(|| Mutex::new(Registry::default()));

fn lock_registry() -> std::sync::MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner())
}

/// The default model ID for the given provider.
pub fn default_model_for_provider(provider: &str) -> Result<&'static str, LlmError> {
    Ok(match provider {
        "deepseek" => "deepseek-flash",
        "zai" => "glm-5.3",
        "gemini" => "gemini-4-neon",
        "openai" => "gpt-6.2-sol",
        "anthropic" => "claude-sonnet-5-5",
        "qwen" => "qwen4-max",
        "minimax" => "MiniMax-M3.1-Flash",
        "groq" => "llama-3.3-70b-versatile",
        "openrouter" => "deepseek/deepseek-chat:free",
        other => return Err(LlmError::UnknownProvider(other.to_string())),
    })
}

/// The configured model, or the provider's default model.
pub fn resolve_model(cfg: &th_config::LLMConfig) -> String {
    if !cfg.model.is_empty() {
        return cfg.model.clone();
    }
    default_model_for_provider(&cfg.provider).map(str::to_string).unwrap_or_default()
}

/// The built-in base URL for the given provider ("" when unknown).
pub fn default_base_url_for_provider(provider: &str) -> &'static str {
    match provider {
        "deepseek" => "https://api.deepseek.com/v1",
        "zai" => "https://api.z.ai/api/paas/v4",
        "gemini" => "https://generativelanguage.googleapis.com/v1beta/openai/",
        "openai" => "https://api.openai.com/v1",
        "anthropic" => "https://api.anthropic.com/v1/",
        "qwen" => "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
        "minimax" => "https://api.minimax.io/v1",
        "groq" => "https://api.groq.com/openai/v1",
        "openrouter" => "https://openrouter.ai/api/v1",
        _ => "",
    }
}

/// The provider names registered by [`initialize_llm`].
pub fn provider_names() -> &'static [&'static str] {
    &PROVIDERS
}

/// Build the provider registry with every supported provider.
fn build_provider_registry() -> HashMap<String, Arc<dyn Provider>> {
    let mut map: HashMap<String, Arc<dyn Provider>> = HashMap::new();
    map.insert("deepseek".to_string(), Arc::new(new_deepseek_provider()));
    map.insert("zai".to_string(), Arc::new(new_zai_provider()));
    map.insert("gemini".to_string(), Arc::new(new_gemini_provider()));
    map.insert("openai".to_string(), Arc::new(new_openai_provider()));
    map.insert("anthropic".to_string(), Arc::new(new_anthropic_provider()));
    map.insert("qwen".to_string(), Arc::new(new_qwen_provider()));
    map.insert("minimax".to_string(), Arc::new(new_minimax_provider()));
    // Groq and OpenRouter expose OpenAI-compatible chat completion APIs.
    map.insert("groq".to_string(), Arc::new(new_openai_provider()));
    map.insert("openrouter".to_string(), Arc::new(new_openai_provider()));
    map
}

/// Create (or reuse) the client for a provider and model. The caller holds
/// the registry lock.
fn create_client_locked(reg: &mut Registry, provider_name: &str, model: &str) -> Result<Arc<dyn Client>, LlmError> {
    let mut provider_name = provider_name.to_string();
    let mut model = model.to_string();

    if provider_name.is_empty() {
        match th_config::resolve_provider_for_model(&model) {
            Some(resolved) => provider_name = resolved,
            None => {
                let (def_provider, _) = th_config::get_default_provider_and_model();
                provider_name = def_provider;
            }
        }
    }
    if model.is_empty() {
        model = default_model_for_provider(&provider_name)?.to_string();
    }

    let cache_key = format!("{provider_name}::{model}");
    if let Some(client) = reg.client_cache.get(&cache_key) {
        return Ok(Arc::clone(client));
    }

    let pcfg = th_config::get_provider_config(&provider_name);
    let pcfg = match pcfg {
        Some(p) if !p.api_key.is_empty() => p,
        _ => return Err(LlmError::NoCredentials(provider_name)),
    };

    let mut base_url = pcfg.base_url.clone();
    if base_url.is_empty() {
        base_url = default_base_url_for_provider(&provider_name).to_string();
    }

    let registry = reg.provider_registry.as_ref().ok_or(LlmError::NotInitialized)?;
    let provider = registry
        .get(&provider_name)
        .ok_or_else(|| LlmError::UnsupportedProvider(provider_name.clone()))?;

    let client = provider
        .create_client(ProviderConfig {
            api_key: pcfg.api_key,
            base_url,
            model_id: model,
            timeout: CLIENT_TIMEOUT,
            max_retries: CLIENT_MAX_RETRIES,
            max_size: CLIENT_MAX_SIZE,
            debug: true,
            http_client: None,
        })
        .map_err(|e| LlmError::CreateClient(e.to_string()))?;
    let client: Arc<dyn Client> = Arc::from(client);
    reg.client_cache.insert(cache_key, Arc::clone(&client));
    Ok(client)
}

/// Initialize the provider registry and, when the default provider has
/// credentials, the default client.
///
/// Missing credentials are allowed so the server can start with 0, 1, or many
/// configured providers: a failure to create the default client is logged and
/// not returned, exactly like the Go function.
pub fn initialize_llm() -> Result<(), LlmError> {
    let mut reg = lock_registry();
    reg.provider_registry = Some(build_provider_registry());

    let cfg = th_config::get_llm_config();
    if cfg.api_key.is_empty() {
        eprintln!(
            "No default LLM API key configured at startup; providers with credentials in config will be used dynamically"
        );
        return Ok(());
    }

    let model = resolve_model(&cfg);
    match create_client_locked(&mut reg, &cfg.provider, &model) {
        Ok(client) => {
            reg.llm_client = Some(client);
        }
        Err(err) => {
            eprintln!(
                "Warning: failed to initialize default LLM client ({}/{}): {err}",
                cfg.provider, model
            );
        }
    }
    Ok(())
}

/// Drops the cached clients and rebuilds the provider registry and default
/// client from the current config: called after the config is unlocked (a
/// login) or a provider key changed in the settings.
pub fn reload_llm() -> Result<(), LlmError> {
    {
        let mut reg = lock_registry();
        reg.client_cache.clear();
        reg.llm_client = None;
    }
    initialize_llm()
}

/// Return the client and resolved model for a provider/model pair, falling
/// back to the configured defaults (Go's `GetClientFor`).
pub fn get_client_for(provider: &str, model: &str) -> Result<(Arc<dyn Client>, String), LlmError> {
    let mut reg = lock_registry();

    if reg.provider_registry.is_none() {
        return Err(LlmError::NotInitialized);
    }

    let mut provider_name = provider.to_string();
    let mut model = model.to_string();

    if provider_name.is_empty() && !model.is_empty()
        && let Some(resolved) = th_config::resolve_provider_for_model(&model)
    {
        provider_name = resolved;
    }
    if provider_name.is_empty() {
        let (def_provider, def_model) = th_config::get_default_provider_and_model();
        provider_name = def_provider;
        if model.is_empty() {
            model = def_model;
        }
    }
    if model.is_empty() {
        model = default_model_for_provider(&provider_name)?.to_string();
    }

    let client = create_client_locked(&mut reg, &provider_name, &model)?;
    Ok((client, model))
}

/// The current default LLM client (Go's `GetLLMClient`).
pub fn get_llm_client() -> Option<Arc<dyn Client>> {
    lock_registry().llm_client.clone()
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU16, Ordering};
    use std::sync::Mutex;

    use serde_json::{json, Value};

    use super::*;
    use crate::provider::{ChatCompletionRequest, Message};

    /// Serialises the tests: both the config snapshot and the registry are
    /// process-global.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    static COUNTER: AtomicU16 = AtomicU16::new(0);

    /// A throwaway directory removed on drop.
    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "th-llm-test-{}-{}-{}-{}",
                std::process::id(),
                tag,
                n,
                nanos
            ));
            std::fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }

        fn str(&self) -> String {
            self.0.to_string_lossy().into_owned()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Point the global config at a temp root with one provider configured.
    fn configure(provider: &str, base_url: &str) -> (TempDir, std::sync::MutexGuard<'static, ()>) {
        let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new(provider);
        let args = th_config::CliArgs {
            data_dir: dir.str(),
            provider: provider.to_string(),
            api_key: "test-key".to_string(),
            base_url: base_url.to_string(),
            ..th_config::CliArgs::default()
        };
        th_config::load_config_with(&args).expect("load_config_with");
        // Clients cached by a previous test point at its (now dead) mock
        // server; the registry cache is process-global like the Go package's.
        let mut reg = lock_registry();
        reg.client_cache.clear();
        reg.llm_client = None;
        drop(reg);
        (dir, guard)
    }

    /// A one-shot HTTP server returning the given scripted responses.
    struct MockServer {
        url: String,
        requests: std::sync::Arc<Mutex<Vec<(String, Value)>>>,
    }

    impl MockServer {
        /// `responses` is a list of `(status_line, body)` pairs served in
        /// order; each connection is one request.
        fn start(responses: Vec<(u16, String)>) -> MockServer {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
            let addr = listener.local_addr().expect("addr");
            let requests = std::sync::Arc::new(Mutex::new(Vec::new()));
            let requests_for_thread = std::sync::Arc::clone(&requests);
            std::thread::spawn(move || {
                for (status, body) in responses {
                    let Ok((mut stream, _)) = listener.accept() else { break };
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_length = 0usize;
                    loop {
                        let n = stream.read(&mut chunk).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if header_end.is_none()
                            && let Some(pos) = find_subslice(&buf, b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let head = String::from_utf8_lossy(&buf[..pos]).to_string();
                            for line in head.lines() {
                                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:")
                                {
                                    content_length = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_length
                        {
                            break;
                        }
                    }
                    let end = header_end.unwrap_or(buf.len());
                    let head = String::from_utf8_lossy(&buf[..end]).to_string();
                    let request_line = head.lines().next().unwrap_or("").to_string();
                    let body_bytes = &buf[end.min(buf.len())..];
                    let parsed: Value = serde_json::from_slice(body_bytes).unwrap_or(Value::Null);
                    requests_for_thread.lock().unwrap_or_else(|e| e.into_inner()).push((request_line, parsed));

                    let reason = if status == 200 { "OK" } else { "Bad Request" };
                    let response = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                    let _ = stream.flush();
                }
            });
            MockServer { url: format!("http://{addr}/v1"), requests }
        }
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    #[test]
    fn default_models_and_base_urls_match_go() {
        assert_eq!(default_model_for_provider("deepseek").unwrap(), "deepseek-flash");
        assert_eq!(default_model_for_provider("zai").unwrap(), "glm-5.3");
        assert_eq!(default_model_for_provider("gemini").unwrap(), "gemini-4-neon");
        assert_eq!(default_model_for_provider("openai").unwrap(), "gpt-6.2-sol");
        assert_eq!(default_model_for_provider("anthropic").unwrap(), "claude-sonnet-5-5");
        assert_eq!(default_model_for_provider("qwen").unwrap(), "qwen4-max");
        assert_eq!(default_model_for_provider("minimax").unwrap(), "MiniMax-M3.1-Flash");
        assert_eq!(default_model_for_provider("groq").unwrap(), "llama-3.3-70b-versatile");
        assert_eq!(default_model_for_provider("openrouter").unwrap(), "deepseek/deepseek-chat:free");
        assert!(matches!(default_model_for_provider("nope"), Err(LlmError::UnknownProvider(_))));

        assert_eq!(default_base_url_for_provider("deepseek"), "https://api.deepseek.com/v1");
        assert_eq!(default_base_url_for_provider("zai"), "https://api.z.ai/api/paas/v4");
        assert_eq!(
            default_base_url_for_provider("gemini"),
            "https://generativelanguage.googleapis.com/v1beta/openai/"
        );
        assert_eq!(default_base_url_for_provider("openai"), "https://api.openai.com/v1");
        assert_eq!(default_base_url_for_provider("anthropic"), "https://api.anthropic.com/v1/");
        assert_eq!(
            default_base_url_for_provider("qwen"),
            "https://dashscope-intl.aliyuncs.com/compatible-mode/v1"
        );
        assert_eq!(default_base_url_for_provider("minimax"), "https://api.minimax.io/v1");
        assert_eq!(default_base_url_for_provider("groq"), "https://api.groq.com/openai/v1");
        assert_eq!(default_base_url_for_provider("openrouter"), "https://openrouter.ai/api/v1");
        assert_eq!(default_base_url_for_provider("nope"), "");
    }

    #[test]
    fn resolve_model_prefers_configured_model() {
        let cfg = th_config::LLMConfig {
            provider: "openai".to_string(),
            api_key: "k".to_string(),
            model: "gpt-custom".to_string(),
            base_url: String::new(),
        };
        assert_eq!(resolve_model(&cfg), "gpt-custom");
        let cfg = th_config::LLMConfig { model: String::new(), ..cfg };
        assert_eq!(resolve_model(&cfg), "gpt-6.2-sol");
        let unknown = th_config::LLMConfig { provider: "nope".to_string(), ..cfg };
        assert_eq!(resolve_model(&unknown), "");
    }

    #[test]
    fn get_client_for_before_initialize_is_rejected() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut reg = lock_registry();
        reg.provider_registry = None;
        drop(reg);
        assert!(matches!(get_client_for("openai", "gpt-6.2-sol"), Err(LlmError::NotInitialized)));
    }

    #[test]
    fn no_credentials_is_reported() {
        let (_dir, _guard) = configure("openai", "http://127.0.0.1:1/v1");
        initialize_llm().expect("initialize");

        // Anthropic has no API key in the config: the registry must reject it.
        let err = match get_client_for("anthropic", "claude-sonnet-5-5") {
            Ok(_) => panic!("expected no credentials"),
            Err(e) => e,
        };
        assert!(matches!(err, LlmError::NoCredentials(ref p) if p == "anthropic"), "got {err:?}");
        assert_eq!(err.to_string(), "no API credentials configured for provider \"anthropic\"");
    }

    #[test]
    fn openai_chat_completion_sends_json_mode_request() {
        let server = MockServer::start(vec![(
            200,
            json!({"choices":[{"message":{"content":"{\"ok\":true}"}}]}).to_string(),
        )]);
        let (_dir, _guard) = configure("openai", &server.url);
        initialize_llm().expect("initialize");

        let (client, model) = get_client_for("openai", "gpt-test").expect("client");
        assert_eq!(model, "gpt-test");

        let mut req = ChatCompletionRequest {
            model: model.clone(),
            messages: vec![Message::system("You answer with JSON only."), Message::user("hi")],
            json_mode: true,
            max_tokens: 600,
            temperature: 0.2,
            ..Default::default()
        };
        let resp = client.create_chat_completion(&th_core::Ctx::background(), &mut req).expect("completion");
        assert_eq!(resp.choices[0].message.content, "{\"ok\":true}");

        let requests = server.requests.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].0, "POST /v1/chat/completions HTTP/1.1");
        let body = &requests[0].1;
        assert_eq!(body["model"], "gpt-test");
        assert_eq!(body["temperature"], 0.2);
        assert_eq!(body["max_tokens"], 600);
        assert_eq!(body["response_format"], json!({"type": "json_object"}));
        assert_eq!(
            body["messages"][0]["content"],
            "You answer with JSON only. You must respond with valid JSON only. No markdown, no explanations, just clean JSON."
        );
        assert!(body.get("stream").is_none());
        assert!(body.get("presence_penalty").is_none());
    }

    #[test]
    fn openai_retries_without_response_format_when_rejected() {
        let server = MockServer::start(vec![
            (400, json!({"error":{"message":"response_format is not supported"}}).to_string()),
            (200, json!({"choices":[{"message":{"content":"plain"}}]}).to_string()),
        ]);
        let (_dir, _guard) = configure("openai", &server.url);
        initialize_llm().expect("initialize");
        let (client, _) = get_client_for("openai", "gpt-test").expect("client");
        let mut req = ChatCompletionRequest {
            model: "gpt-test".to_string(),
            messages: vec![Message::user("hi")],
            json_mode: true,
            ..Default::default()
        };
        let resp = client.create_chat_completion(&th_core::Ctx::background(), &mut req).expect("completion");
        assert_eq!(resp.choices[0].message.content, "plain");

        let requests = server.requests.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].1["response_format"], json!({"type": "json_object"}));
        assert!(requests[1].1.get("response_format").is_none(), "retry must drop response_format");
    }

    #[test]
    fn deepseek_chat_completion_uses_json_object_and_keeps_system_message() {
        let server = MockServer::start(vec![(
            200,
            json!({"choices":[{"message":{"content":"{\"a\":1}"}}]}).to_string(),
        )]);
        let (_dir, _guard) = configure("deepseek", &server.url);
        initialize_llm().expect("initialize");
        let (client, model) = get_client_for("deepseek", "deepseek-flash").expect("client");
        assert_eq!(model, "deepseek-flash");
        let mut req = ChatCompletionRequest {
            model,
            messages: vec![Message::system("You answer with JSON only."), Message::user("hi")],
            json_mode: true,
            max_tokens: 600,
            ..Default::default()
        };
        let resp = client.create_chat_completion(&th_core::Ctx::background(), &mut req).expect("completion");
        assert_eq!(resp.choices[0].message.content, "{\"a\":1}");

        let requests = server.requests.lock().unwrap_or_else(|e| e.into_inner());
        let body = &requests[0].1;
        assert_eq!(body["response_format"], json!({"type": "json_object"}));
        assert_eq!(body["json_mode"], true);
        assert_eq!(body["messages"][0]["content"], "You answer with JSON only.");
        assert!(body.get("temperature").is_none());
        assert!(body.get("stream").is_none());
    }

    #[test]
    fn gateway_providers_share_the_openai_client_with_their_own_names() {
        let (_dir, _guard) = configure("openai", "http://127.0.0.1:1/v1");
        initialize_llm().expect("initialize");
        let reg = lock_registry();
        let registry = reg.provider_registry.as_ref().expect("registry");
        assert_eq!(registry["groq"].name(), "openai");
        assert_eq!(registry["openrouter"].name(), "openai");
        assert_eq!(registry["zai"].name(), "zai");
        assert_eq!(registry["minimax"].name(), "minimax");
        assert_eq!(registry.len(), 9);
    }
}
