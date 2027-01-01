//! The backend's version: the release number plus the time the binary was
//! built, so a live update is visible in the UI (port of
//! `backend/internal/buildinfo/buildinfo.go`).

/// The release number without the leading `v`.
pub const VERSION: &str = "0.5.0";

/// The UTC build time (`YYYYMMDDTHHMMSS`), stamped at compile time by
/// `build.rs` (Go's `-ldflags -X ...BuildTime`). `"unknown"` when the stamp
/// was empty.
pub fn build_time() -> &'static str {
    let t = env!("THUNDERHEAD_BUILD_TIME").trim();
    if t.is_empty() { "unknown" } else { t }
}

/// The full version: `v0.5.0.20270101T010000`.
pub fn string() -> String {
    format!("v{VERSION}.{}", build_time())
}
