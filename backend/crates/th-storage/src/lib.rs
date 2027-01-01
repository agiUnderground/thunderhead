//! Persistent runtime storage for the Thunderhead backend: session logs,
//! task artifacts and session recordings.
//!
//! Port of `backend/internal/storage` (`storage.go` and `recordings.go`).
//! Directory roots come from [`th_config`] (`get_logs_dir`,
//! `get_artifacts_dir`), so [`th_config::load_config`] must have run before
//! the functions here are used.

pub mod recordings;
pub mod storage;

pub use recordings::*;
pub use storage::*;

use chrono::{DateTime, SecondsFormat, Utc};

/// Errors returned by the storage helpers.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("failed to create logs directory {path}: {source}")]
    CreateLogsDir {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to create artifacts directory {path}: {source}")]
    CreateArtifactsDir {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to create recordings directory {path}: {source}")]
    CreateRecordingsDir {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to create directory {path}: {source}")]
    CreateDir {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid artifact filename")]
    InvalidArtifactFilename,
    #[error("invalid recording name")]
    InvalidRecordingName,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Formats a UTC timestamp like Go's `time.Time.Format(time.RFC3339)`
/// (second precision, `Z` suffix).
pub(crate) fn format_rfc3339(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// The modification time of a file as an RFC 3339 string ("" if unknown).
pub(crate) fn mtime_rfc3339(meta: &std::fs::Metadata) -> String {
    match meta.modified() {
        Ok(t) => format_rfc3339(DateTime::<Utc>::from(t)),
        Err(_) => String::new(),
    }
}

/// Lexical basename matching Go's `filepath.Base` on Unix.
pub(crate) fn base_name(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    match trimmed.rfind('/') {
        Some(i) => trimmed[i + 1..].to_string(),
        None => trimmed.to_string(),
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::PathBuf;
    use std::sync::Mutex;

    use th_config::CliArgs;

    /// Serialises storage tests: the config snapshot is process-global.
    static CONFIG_LOCK: Mutex<()> = Mutex::new(());

    /// A throwaway directory removed on drop.
    pub struct TempDir {
        pub path: PathBuf,
    }

    impl TempDir {
        pub fn new(tag: &str) -> TempDir {
            use std::sync::atomic::{AtomicU32, Ordering};
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "th-storage-test-{}-{}-{}-{}",
                std::process::id(),
                tag,
                n,
                nanos
            ));
            std::fs::create_dir_all(&path).unwrap();
            TempDir { path }
        }

        pub fn str(&self) -> String {
            self.path.to_string_lossy().into_owned()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    /// Loads the global config rooted at `root` (single-root layout) while
    /// holding the config lock for the lifetime of the returned guard.
    pub fn configure(root: &TempDir) -> std::sync::MutexGuard<'static, ()> {
        let guard = CONFIG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Point the cache dir at the temp root as well so the test never
        // touches the user's real cache directory.
        let cache = root.path.join("xdg-cache");
        // SAFETY: all storage tests hold CONFIG_LOCK while mutating env.
        unsafe { std::env::set_var("XDG_CACHE_HOME", &cache) };
        let args = CliArgs { data_dir: root.str(), ..CliArgs::default() };
        th_config::load_config_with(&args).expect("load_config_with");
        guard
    }
}
