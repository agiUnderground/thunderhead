//! The docker-controller client (port of `backend/internal/disposable/client.go`).
//!
//! The sidecar is the only service allowed to create and destroy disposable
//! Docker containers. It is configured through `CONTROLLER_URL` and
//! `CONTROLLER_TOKEN` (or the token file the controller publishes,
//! `CONTROLLER_TOKEN_FILE`, default `/run/thunderhead-controller/token`).

use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Where docker-controller keeps the shared token it generates.
pub const DEFAULT_TOKEN_FILE: &str = "/run/thunderhead-controller/token";
/// The largest `config.json` that can be seeded into a copy.
pub const MAX_CONFIG_BYTES: usize = 1 << 20;

/// A freshly created disposable container.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub ip: String,
    #[serde(rename = "createdAt")]
    pub created_at: i64,
}

/// An error from the docker-controller client.
#[derive(Debug, thiserror::Error)]
pub enum DisposableError {
    /// The sidecar is not configured for this deployment (the feature is
    /// disabled, not broken).
    #[error("disposable containers are not configured")]
    NotConfigured,
    /// A non-2xx answer from the sidecar (`StatusError`).
    #[error("{msg}")]
    Status {
        /// The HTTP status code.
        code: u16,
        /// The controller's error message.
        msg: String,
    },
    /// The controller could not be reached.
    #[error("docker-controller unreachable: {0}")]
    Unreachable(String),
    /// The request or response could not be encoded/decoded.
    #[error("{0}")]
    Other(String),
}

impl DisposableError {
    /// The HTTP status of a sidecar status error, if any.
    pub fn status_code(&self) -> Option<u16> {
        match self {
            DisposableError::Status { code, .. } => Some(*code),
            _ => None,
        }
    }

    /// The human message of a sidecar status error, if any.
    pub fn message(&self) -> String {
        match self {
            DisposableError::Status { msg, .. } => msg.clone(),
            other => other.to_string(),
        }
    }
}

/// An authenticated HTTP client for the docker-controller.
#[derive(Clone, Debug)]
pub struct DisposableClient {
    base_url: String,
    token: String,
    token_file: String,
    http: reqwest::Client,
}

impl DisposableClient {
    /// Build a client from `CONTROLLER_URL` and `CONTROLLER_TOKEN` (falling
    /// back to the token file). The HTTP timeout is 30 minutes: creating a
    /// container may build the desktop image first.
    pub fn from_env() -> DisposableClient {
        let base_url = std::env::var("CONTROLLER_URL").unwrap_or_default();
        let token = std::env::var("CONTROLLER_TOKEN").unwrap_or_default();
        let token_file = std::env::var("CONTROLLER_TOKEN_FILE").unwrap_or_default();
        DisposableClient {
            base_url: base_url.trim().trim_end_matches('/').to_string(),
            token: token.trim().to_string(),
            token_file: token_file.trim().to_string(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(30 * 60))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
        }
    }

    /// Whether the sidecar's address and a token are available.
    pub fn configured(&self) -> bool {
        !self.base_url.is_empty() && !self.secret().is_empty()
    }

    /// The shared token. The file is read on each call: it is tiny, and the
    /// controller may only have created it after this process started.
    fn secret(&self) -> String {
        if !self.token.is_empty() {
            return self.token.clone();
        }
        let path = if self.token_file.is_empty() { DEFAULT_TOKEN_FILE } else { &self.token_file };
        std::fs::read_to_string(path).map(|s| s.trim().to_string()).unwrap_or_default()
    }

    /// Whether the sidecar is up and can reach Docker (2 second timeout).
    pub async fn health(&self) -> Result<(), DisposableError> {
        if !self.configured() {
            return Err(DisposableError::NotConfigured);
        }
        let value = self.call_with_timeout("GET", "/health", None, Some(Duration::from_secs(2))).await?;
        let status = value.get("status").and_then(Value::as_str).unwrap_or("");
        if status != "ok" {
            return Err(DisposableError::Other("docker-controller is unhealthy".to_string()));
        }
        Ok(())
    }

    /// Start a new disposable container.
    ///
    /// `owner` is recorded as a label; `seed_config` becomes the container's
    /// config file; `image` (when non-empty) selects the image to create from;
    /// `network` allows the container to use the network.
    pub async fn create(
        &self,
        owner: &str,
        seed_config: &[u8],
        image: &str,
        network: bool,
    ) -> Result<Container, DisposableError> {
        if !self.configured() {
            return Err(DisposableError::NotConfigured);
        }
        if seed_config.len() > MAX_CONFIG_BYTES {
            return Err(DisposableError::Other(format!(
                "config.json is too large to copy ({} bytes)",
                seed_config.len()
            )));
        }
        let mut req = json!({
            "owner": owner,
            "config": base64::engine::general_purpose::STANDARD.encode(seed_config),
            "network": network,
        });
        if !image.is_empty() {
            req["image"] = json!(image);
        }
        let body = serde_json::to_vec(&req).map_err(|e| DisposableError::Other(e.to_string()))?;
        let value = self.call("POST", "/containers", Some(&body)).await?;
        serde_json::from_value::<Container>(value).map_err(|e| DisposableError::Other(e.to_string()))
    }

    /// The ids of the disposable containers that exist.
    pub async fn list(&self) -> Result<Vec<String>, DisposableError> {
        if !self.configured() {
            return Err(DisposableError::NotConfigured);
        }
        let value = self.call("GET", "/containers", None).await?;
        Ok(value
            .get("ids")
            .and_then(Value::as_array)
            .map(|ids| ids.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default())
    }

    /// Remove a disposable container and its data volume.
    pub async fn delete(&self, container_id: &str) -> Result<(), DisposableError> {
        if !self.configured() {
            return Err(DisposableError::NotConfigured);
        }
        if container_id.is_empty() {
            return Err(DisposableError::Other("container id is empty".to_string()));
        }
        self.call("DELETE", &format!("/containers/{container_id}"), None).await.map(|_| ())
    }

    async fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
    ) -> Result<Value, DisposableError> {
        self.call_with_timeout(method, path, body, None).await
    }

    async fn call_with_timeout(
        &self,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
        timeout: Option<Duration>,
    ) -> Result<Value, DisposableError> {
        let url = format!("{}{}", self.base_url, path);
        let req_method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|e| DisposableError::Other(e.to_string()))?;
        let mut builder = self
            .http
            .request(req_method, &url)
            .header(reqwest::header::AUTHORIZATION, format!("Bearer {}", self.secret()));
        if let Some(body) = body {
            builder = builder.header(reqwest::header::CONTENT_TYPE, "application/json").body(body.to_vec());
        }
        if let Some(timeout) = timeout {
            builder = builder.timeout(timeout);
        }
        let resp = builder
            .send()
            .await
            .map_err(|e| DisposableError::Unreachable(e.to_string()))?;
        let status = resp.status();
        let data = resp.bytes().await.map_err(|e| DisposableError::Other(e.to_string()))?;
        let data = &data[..data.len().min(64 << 10)];
        if !status.is_success() {
            let err_msg = serde_json::from_slice::<Value>(data)
                .ok()
                .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_default();
            if status.as_u16() == 503 {
                return Err(DisposableError::Other(format!(
                    "{}: {}",
                    DisposableError::NotConfigured,
                    err_msg
                )));
            }
            let msg = if err_msg.is_empty() {
                format!("docker-controller returned {}", status.as_u16())
            } else {
                err_msg
            };
            return Err(DisposableError::Status { code: status.as_u16(), msg });
        }
        if data.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice::<Value>(data)
            .map_err(|e| DisposableError::Other(format!("docker-controller returned invalid JSON: {e}")))
    }
}
