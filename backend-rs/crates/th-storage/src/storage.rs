//! Session logs and task artifacts (port of `backend/internal/storage/storage.go`).

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::{StorageError, base_name, format_rfc3339, mtime_rfc3339};

struct SessionLogState {
    active_file: Option<File>,
    active_file_name: String,
    active_session_id: String,
}

static SESSION_LOG: OnceLock<Mutex<SessionLogState>> = OnceLock::new();

fn session_log_state() -> &'static Mutex<SessionLogState> {
    SESSION_LOG.get_or_init(|| {
        Mutex::new(SessionLogState {
            active_file: None,
            active_file_name: String::new(),
            active_session_id: String::new(),
        })
    })
}

/// Creates persistent directories for logs and artifacts.
pub fn init_storage() -> Result<(), StorageError> {
    if th_config::is_session_logging_enabled() {
        let dir = th_config::get_logs_dir();
        fs::create_dir_all(&dir)
            .map_err(|e| StorageError::CreateLogsDir { path: dir.clone(), source: e })?;
    }
    let dir = th_config::get_artifacts_dir();
    fs::create_dir_all(&dir)
        .map_err(|e| StorageError::CreateArtifactsDir { path: dir.clone(), source: e })?;
    Ok(())
}

/// Sanitises a string for use as a filename component: trims, replaces `:`
/// and `.` with `-`, and collapses every run of other unsafe characters into
/// `_`. An empty string becomes `unknown`.
pub fn sanitize_for_filename(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        return "unknown".to_string();
    }
    let replaced: String = s
        .chars()
        .map(|c| if c == ':' || c == '.' { '-' } else { c })
        .collect();
    let mut out = String::with_capacity(replaced.len());
    let mut prev_unsafe = false;
    for c in replaced.chars() {
        if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
            out.push(c);
            prev_unsafe = false;
        } else if !prev_unsafe {
            out.push('_');
            prev_unsafe = true;
        }
    }
    out
}

/// The first non-loopback interface IPv4 address (or a non-link-local IPv6
/// fallback), sanitised for use in a filename. Mirrors Go's `getLocalIP`.
pub fn get_local_ip() -> String {
    match interface_ips() {
        None => "127-0-0-1".to_string(),
        Some(addrs) => {
            let mut fallback_ipv6 = String::new();
            for ip in addrs {
                match ip {
                    IpAddr::V4(b) => {
                        if !is_loopback_v4(&b) {
                            return sanitize_for_filename(&format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]));
                        }
                    }
                    IpAddr::V6(b) => {
                        if let Some(v4) = v4_mapped(&b) {
                            if !is_loopback_v4(&v4) {
                                return sanitize_for_filename(&format!(
                                    "{}.{}.{}.{}",
                                    v4[0], v4[1], v4[2], v4[3]
                                ));
                            }
                            continue;
                        }
                        if fallback_ipv6.is_empty() && !is_loopback_v6(&b) && !is_link_local_v6(&b) {
                            fallback_ipv6 = sanitize_for_filename(&format_ipv6(&b));
                        }
                    }
                }
            }
            if !fallback_ipv6.is_empty() {
                fallback_ipv6
            } else {
                "127-0-0-1".to_string()
            }
        }
    }
}

enum IpAddr {
    V4([u8; 4]),
    V6([u8; 16]),
}

fn interface_ips() -> Option<Vec<IpAddr>> {
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `ifap` with a linked list freed by freeifaddrs.
    if unsafe { libc::getifaddrs(&mut ifap) } != 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut cur = ifap;
    while !cur.is_null() {
        // SAFETY: `cur` points at a valid ifaddrs entry until we advance it.
        let ifa = unsafe { &*cur };
        if !ifa.ifa_addr.is_null() {
            let family = unsafe { (*ifa.ifa_addr).sa_family } as i32;
            if family == libc::AF_INET {
                let bytes = unsafe {
                    let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    sin.sin_addr.s_addr.to_ne_bytes()
                };
                out.push(IpAddr::V4(bytes));
            } else if family == libc::AF_INET6 {
                let bytes = unsafe {
                    let sin6 = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                    sin6.sin6_addr.s6_addr
                };
                out.push(IpAddr::V6(bytes));
            }
        }
        cur = ifa.ifa_next;
    }
    // SAFETY: `ifap` came from getifaddrs and has not been freed yet.
    unsafe { libc::freeifaddrs(ifap) };
    Some(out)
}

fn is_loopback_v4(b: &[u8; 4]) -> bool {
    b[0] == 127
}

fn is_loopback_v6(b: &[u8; 16]) -> bool {
    b[..15].iter().all(|&x| x == 0) && b[15] == 1
}

fn is_link_local_v6(b: &[u8; 16]) -> bool {
    b[0] == 0xfe && (b[1] & 0xc0) == 0x80
}

fn v4_mapped(b: &[u8; 16]) -> Option<[u8; 4]> {
    if b[..10].iter().all(|&x| x == 0) && b[10] == 0xff && b[11] == 0xff {
        Some([b[12], b[13], b[14], b[15]])
    } else {
        None
    }
}

/// Formats an IPv6 address like Go's `net.IP.String` (RFC 5952).
fn format_ipv6(b: &[u8; 16]) -> String {
    if let Some(v4) = v4_mapped(b) {
        return format!("::ffff:{}.{}.{}.{}", v4[0], v4[1], v4[2], v4[3]);
    }
    let mut groups = [0u16; 8];
    for (i, g) in groups.iter_mut().enumerate() {
        *g = u16::from_be_bytes([b[i * 2], b[i * 2 + 1]]);
    }
    // Longest run of zero groups (length >= 2), leftmost on a tie.
    let (mut best_start, mut best_len) = (usize::MAX, 0usize);
    let mut i = 0;
    while i < 8 {
        if groups[i] == 0 {
            let start = i;
            while i < 8 && groups[i] == 0 {
                i += 1;
            }
            let len = i - start;
            if len >= 2 && len > best_len {
                best_start = start;
                best_len = len;
            }
        } else {
            i += 1;
        }
    }
    let mut out = String::new();
    let mut idx = 0;
    while idx < 8 {
        if best_len >= 2 && idx == best_start {
            out.push_str("::");
            idx += best_len;
            continue;
        }
        if !out.is_empty() && !out.ends_with(':') {
            out.push(':');
        }
        out.push_str(&format!("{:x}", groups[idx]));
        idx += 1;
    }
    out
}

/// Opens (or rotates to) a new identifiable session log file:
/// `<YYYYMMDD_HHMMSS>_<ip>_<sessionId>.log`.
pub fn start_session_log(client_ip: &str, session_id: &str) {
    if !th_config::is_session_logging_enabled() {
        return;
    }

    let mut state = session_log_state().lock().unwrap_or_else(|e| e.into_inner());

    let session_id = if session_id.is_empty() { "default" } else { session_id };
    // If already logging for this session, keep the current file.
    if state.active_file.is_some() && state.active_session_id == session_id {
        return;
    }

    state.active_file = None;

    let mut ip_part = sanitize_for_filename(client_ip);
    if ip_part == "unknown" || ip_part.is_empty() {
        ip_part = get_local_ip();
    }
    let sess_part = sanitize_for_filename(session_id);
    let ts = Utc::now().format("%Y%m%d_%H%M%S");

    let file_name = format!("{ts}_{ip_part}_{sess_part}.log");
    let logs_dir = th_config::get_logs_dir();
    let full_path = Path::new(&logs_dir).join(&file_name).to_string_lossy().into_owned();

    if fs::create_dir_all(&logs_dir).is_err() {
        return;
    }

    match open_append_0644(&full_path) {
        Ok(f) => {
            state.active_file = Some(f);
            state.active_file_name = full_path;
            state.active_session_id = session_id.to_string();
        }
        Err(_) => return,
    }
}

fn open_append_0644(path: &str) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o644);
    }
    opts.open(path)
}

/// Writes a streamed log line to the active session log file (creating a
/// default `server` log on first write).
pub fn write_session_log(line: &str) {
    if !th_config::is_session_logging_enabled() {
        return;
    }

    let mut state = session_log_state().lock().unwrap_or_else(|e| e.into_inner());

    if state.active_file.is_none() {
        let ip_part = get_local_ip();
        let ts = Utc::now().format("%Y%m%d_%H%M%S");
        let file_name = format!("{ts}_{ip_part}_server.log");
        let logs_dir = th_config::get_logs_dir();
        let full_path = Path::new(&logs_dir).join(&file_name).to_string_lossy().into_owned();
        if fs::create_dir_all(&logs_dir).is_err() {
            return;
        }
        match open_append_0644(&full_path) {
            Ok(f) => {
                state.active_file = Some(f);
                state.active_file_name = full_path;
                state.active_session_id = "server".to_string();
            }
            Err(_) => return,
        }
    }

    if let Some(f) = state.active_file.as_mut() {
        let _ = f.write_all(line.as_bytes());
    }
}

/// Returns the path of the currently active session log file ("" if none).
pub fn active_log_file_name() -> String {
    let state = session_log_state().lock().unwrap_or_else(|e| e.into_inner());
    state.active_file_name.clone()
}

/// Returns (and ensures) the persistent artifacts directory for a task.
pub fn get_task_artifacts_dir(task_id: &str) -> Result<String, StorageError> {
    let base = th_config::get_artifacts_dir();
    let dir = if task_id.is_empty() {
        base
    } else {
        Path::new(&base)
            .join(sanitize_for_filename(task_id))
            .to_string_lossy()
            .into_owned()
    };
    fs::create_dir_all(&dir).map_err(|e| StorageError::CreateDir { path: dir.clone(), source: e })?;
    Ok(dir)
}

/// Describes a saved artifact file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactInfo {
    pub name: String,
    pub path: String,
    #[serde(rename = "taskId", default, skip_serializing_if = "String::is_empty")]
    pub task_id: String,
    pub size: i64,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

fn relative_to(base: &str, path: &Path) -> String {
    path.strip_prefix(Path::new(base))
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().replace('\\', "/"))
}

fn walk_artifacts(
    base: &str,
    dir: &Path,
    results: &mut Vec<ArtifactInfo>,
) -> Result<(), StorageError> {
    let entries = fs::read_dir(dir)?;
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    // Go's filepath.Walk visits directory entries in lexical order.
    paths.sort();
    for path in paths {
        let meta = match fs::metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.is_dir() {
            walk_artifacts(base, &path, results)?;
            continue;
        }
        let rel = relative_to(base, &path);
        let parts: Vec<&str> = rel.splitn(2, '/').collect();
        let task_id = if parts.len() == 2 { parts[0].to_string() } else { String::new() };
        results.push(ArtifactInfo {
            name: path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path: rel,
            task_id,
            size: meta.len() as i64,
            updated_at: mtime_rfc3339(&meta),
        });
    }
    Ok(())
}

/// Lists all artifacts in the persistent artifacts directory (optionally
/// filtered by `task_id`).
pub fn list_artifacts(task_id: &str) -> Result<Vec<ArtifactInfo>, StorageError> {
    let base = th_config::get_artifacts_dir();
    let search_root = if task_id.is_empty() {
        PathBuf::from(&base)
    } else {
        Path::new(&base).join(sanitize_for_filename(task_id))
    };

    if !search_root.exists() {
        return Ok(Vec::new());
    }

    let mut results = Vec::new();
    if let Err(e) = walk_artifacts(&base, &search_root, &mut results) {
        eprintln!("Error walking artifacts dir: {e}");
        return Err(e);
    }
    Ok(results)
}

/// Saves an artifact from a reader into the persistent artifacts directory.
pub fn save_artifact(
    task_id: &str,
    file_name: &str,
    reader: &mut impl Read,
) -> Result<ArtifactInfo, StorageError> {
    let clean_name = base_name(file_name);
    if clean_name.is_empty() || clean_name == "." || clean_name == "/" {
        return Err(StorageError::InvalidArtifactFilename);
    }

    let dir = get_task_artifacts_dir(task_id)?;
    let dst_path = Path::new(&dir).join(&clean_name);
    let mut f = File::create(&dst_path)?;
    let n = std::io::copy(reader, &mut f)?;
    drop(f);

    let rel = relative_to(&th_config::get_artifacts_dir(), &dst_path);
    Ok(ArtifactInfo {
        name: clean_name,
        path: rel,
        task_id: task_id.to_string(),
        size: n as i64,
        updated_at: format_rfc3339(Utc::now()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TempDir, configure};

    #[test]
    fn sanitize_for_filename_matches_go() {
        assert_eq!(sanitize_for_filename(""), "unknown");
        assert_eq!(sanitize_for_filename("   "), "unknown");
        assert_eq!(sanitize_for_filename("127.0.0.1"), "127-0-0-1");
        assert_eq!(sanitize_for_filename("Session: 127.0.0.1"), "Session-_127-0-0-1");
        assert_eq!(sanitize_for_filename("a//b  c"), "a_b_c");
        assert_eq!(sanitize_for_filename(" task_1-2 "), "task_1-2");
        assert_eq!(sanitize_for_filename("héllo"), "h_llo");
    }

    #[test]
    fn init_storage_creates_dirs() {
        let root = TempDir::new("init");
        let _cfg = configure(&root);
        init_storage().expect("init_storage");
        assert!(Path::new(&th_config::get_logs_dir()).is_dir());
        assert!(Path::new(&th_config::get_artifacts_dir()).is_dir());
    }

    #[test]
    fn artifacts_roundtrip() {
        let root = TempDir::new("artifacts");
        let _cfg = configure(&root);
        init_storage().expect("init_storage");

        let info = save_artifact("task 1", "report.txt", &mut &b"hello world"[..]).unwrap();
        assert_eq!(info.name, "report.txt");
        assert_eq!(info.task_id, "task 1");
        assert_eq!(info.size, 11);
        assert_eq!(info.path, "task_1/report.txt");

        // Overwriting keeps one file.
        save_artifact("task 1", "report.txt", &mut &b"hi"[..]).unwrap();

        let all = list_artifacts("").unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].path, "task_1/report.txt");
        assert_eq!(all[0].task_id, "task_1");
        assert_eq!(all[0].size, 2);
        assert!(!all[0].updated_at.is_empty());

        let filtered = list_artifacts("task 1").unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "report.txt");

        let none = list_artifacts("no-such-task").unwrap();
        assert!(none.is_empty());

        // A path is reduced to its basename.
        let nested = save_artifact("", "dir/sub/file.bin", &mut &b"xyz"[..]).unwrap();
        assert_eq!(nested.name, "file.bin");
        assert_eq!(nested.path, "file.bin");
        assert_eq!(nested.task_id, "");

        // Invalid names are rejected.
        assert!(matches!(
            save_artifact("t", "", &mut &b"x"[..]),
            Err(StorageError::InvalidArtifactFilename)
        ));
        assert!(matches!(
            save_artifact("t", "/", &mut &b"x"[..]),
            Err(StorageError::InvalidArtifactFilename)
        ));
        assert!(matches!(
            save_artifact("t", ".", &mut &b"x"[..]),
            Err(StorageError::InvalidArtifactFilename)
        ));

        let dir = get_task_artifacts_dir("task 1").unwrap();
        assert_eq!(dir, Path::new(&th_config::get_artifacts_dir()).join("task_1").to_string_lossy());
    }

    #[test]
    fn session_log_writes_and_rotates() {
        let root = TempDir::new("sessionlog");
        let _cfg = configure(&root);
        // Reset any active log file left by earlier tests in this process.
        {
            let mut st = session_log_state().lock().unwrap();
            st.active_file = None;
            st.active_session_id.clear();
            st.active_file_name.clear();
        }

        start_session_log("10.0.0.7", "sess-1");
        write_session_log("line one\n");
        let first = active_log_file_name();
        assert!(first.ends_with(".log"));
        assert!(first.contains("10-0-0-7"));
        assert!(first.contains("sess-1"));

        // Same session keeps the file open.
        start_session_log("10.0.0.7", "sess-1");
        assert_eq!(active_log_file_name(), first);
        write_session_log("line two\n");

        let content = fs::read_to_string(&first).unwrap();
        assert!(content.contains("line one\nline two\n"));

        // A new session rotates to a new file.
        start_session_log("10.0.0.7", "sess-2");
        let second = active_log_file_name();
        assert_ne!(second, first);
        write_session_log("other\n");
        assert_eq!(fs::read_to_string(&second).unwrap(), "other\n");
        assert!(fs::read_to_string(&first).unwrap().contains("line one"));

        // An empty session id defaults to "default".
        start_session_log("", "");
        let third = active_log_file_name();
        assert!(third.contains("_default.log"), "third log: {third}");
    }

    #[test]
    fn format_ipv6_matches_go_net_ip_string() {
        let a: [u8; 16] = [0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x01];
        assert_eq!(format_ipv6(&a), "2001:db8::1");
        let b: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
        assert_eq!(format_ipv6(&b), "::1");
        let c: [u8; 16] = [0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0x12, 0x34, 0, 1, 0, 0, 0, 0];
        assert_eq!(format_ipv6(&c), "fe80::1234:1:0:0");
        let d: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 192, 0, 2, 1];
        assert_eq!(format_ipv6(&d), "::ffff:192.0.2.1");
    }
}
