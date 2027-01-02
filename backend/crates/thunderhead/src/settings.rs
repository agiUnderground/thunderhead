//! The generic settings endpoints: LLM provider API keys (Settings → LLM
//! providers). The Telegram integration settings live in `telegram.rs`
//! (`/api/integrations/telegram`).
//!
//! Keys are written into `config.json`, which is encrypted at rest with the
//! account password (`th_config::save_config`); the API never returns a key,
//! only whether one is set and its last four characters.

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use serde_json::{Value, json};

use crate::api::require_auth;
use crate::respond::{json_ok, parse_json, write_json_error};

/// The LLM providers as the settings UI sees them.
pub fn providers_json() -> Value {
    let (default_provider, default_model) = th_config::get_default_provider_and_model();
    json!({
        "defaultProvider": default_provider,
        "defaultModel": default_model,
        "configLocked": th_config::config_locked(),
        "providers": th_config::provider_summaries(),
    })
}

/// `GET/POST /api/settings/providers`:
/// - GET: the provider catalog with `hasKey` / `keyHint` (never the key);
/// - POST `{provider, apiKey?, baseUrl?}` sets a provider's key / base URL,
///   `{defaultProvider?, defaultModel?}` sets the default, saves the config
///   and reloads the LLM providers with the new keys.
pub async fn providers_settings_handler(
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    crate::respond::blocking(move || {
        if let Err(resp) = require_auth(&headers) {
            return resp;
        }
        match method {
            Method::GET => json_ok(&providers_json()),
            Method::POST => {
                let Some(v) = parse_json::<Value>(&body) else {
                    return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
                };
                let res = (|| -> Result<(), th_config::ConfigError> {
                    if let Some(provider) = v.get("provider").and_then(Value::as_str) {
                        let api_key = v.get("apiKey").and_then(Value::as_str);
                        let base_url = v.get("baseUrl").and_then(Value::as_str);
                        if api_key.is_some() || base_url.is_some() {
                            th_config::set_provider_credentials(provider, api_key, base_url)?;
                        }
                    }
                    if v.get("defaultProvider").is_some() || v.get("defaultModel").is_some() {
                        let p = v.get("defaultProvider").and_then(Value::as_str).unwrap_or("");
                        let m = v.get("defaultModel").and_then(Value::as_str).unwrap_or("");
                        th_config::set_default_provider_model(p, m)?;
                    }
                    Ok(())
                })();
                if let Err(e) = res {
                    return write_json_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        &format!("could not save the provider settings: {e}"),
                    );
                }
                // Rebuild the LLM provider registry / clients with the new keys.
                if let Err(e) = th_llm::reload_llm() {
                    eprintln!("providers: reload_llm failed: {e}");
                }
                json_ok(&providers_json())
            }
            _ => write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
        }
    })
    .await
}
