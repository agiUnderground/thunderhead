//! Stamps the build time into the binary, the way the Go build does with
//! `-ldflags "-X thunderhead/internal/buildinfo.BuildTime=$(date -u +%Y%m%dT%H%M%S)"`.
//!
//! `THUNDERHEAD_BUILD_TIME` overrides the stamp (live-build.sh passes the
//! current time so every published binary gets a fresh version); otherwise
//! the compile time is used.

fn main() {
    println!("cargo:rerun-if-env-changed=THUNDERHEAD_BUILD_TIME");
    let from_env = std::env::var("THUNDERHEAD_BUILD_TIME")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let stamp = from_env.unwrap_or_else(|| {
        chrono::Utc::now().format("%Y%m%dT%H%M%S").to_string()
    });
    println!("cargo:rustc-env=THUNDERHEAD_BUILD_TIME={stamp}");
}
