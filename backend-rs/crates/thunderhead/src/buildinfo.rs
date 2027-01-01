//! The backend's version: the release number plus the time the binary was
//! built, so a live update is visible in the UI (port of
//! `backend/internal/buildinfo/buildinfo.go`).

use std::sync::LazyLock;

/// The release number without the leading `v`.
pub const VERSION: &str = "0.5.0";

/// The build time override (`THUNDERHEAD_BUILD_TIME`, `YYYYMMDDTHHMMSS`).
static BUILD_TIME: LazyLock<String> = LazyLock::new(|| {
    let t = std::env::var("THUNDERHEAD_BUILD_TIME").unwrap_or_default();
    let t = t.trim().to_string();
    if t.is_empty() { "unknown".to_string() } else { t }
});

/// The UTC build time (`YYYYMMDDTHHMMSS`, `"unknown"` when unset).
pub fn build_time() -> &'static str {
    &BUILD_TIME
}

/// The full version: `v0.5.0.20270101T010000`.
pub fn string() -> String {
    format!("v{VERSION}.{}", build_time())
}
