//! Application log streaming: port of Go's `setupLogStreaming` / `LogWriter`
//! in `backend/cmd/server/main.go`.
//!
//! Go replaces the standard logger's output with a writer that duplicates
//! every application log line to stdout, broadcasts it to every WebSocket
//! client as `{"type":"log","data":"<line>"}` (`websocket.SendLogMessage`) and
//! mirrors it into the persistent session log (`storage.WriteSessionLog`).
//!
//! The Rust backend logs with `eprintln!` across the workspace crates, so the
//! equivalent hook replaces the process's stderr with a pipe: a reader thread
//! forwards every complete line to stdout and, unless the Go filter rejects
//! it, to the WebSocket hub and the session log.

use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::sync::OnceLock;

/// Go's `LogWriter.Write` filter: drop empty or whitespace-only writes, short
/// separator lines (a trimmed line starting with `===` that is at most 10
/// bytes long — Go's `len(trimmed) <= 10`) and lines containing `ASK ===`.
pub fn should_stream(line: &str) -> bool {
    if line.trim().is_empty() {
        return false;
    }
    let trimmed = line.trim();
    if trimmed.starts_with("===") && trimmed.len() <= 10 {
        return false;
    }
    if line.contains("ASK ===") {
        return false;
    }
    true
}

/// Formats one log line like Go's `log` package with `log.LstdFlags`
/// (`2006/01/02 15:04:05` in local time) followed by the message and a
/// newline. Blank lines stay blank.
pub fn format_log_line(line: &str) -> String {
    if line.trim().is_empty() {
        return format!("{line}\n");
    }
    let stamp = chrono::Local::now().format("%Y/%m/%d %H:%M:%S");
    format!("{stamp} {line}\n")
}

/// Broadcasts `{"type":"log","data":"<line>"}` to every WebSocket client (Go's
/// `websocket.SendLogMessage`) and mirrors the line into the persistent
/// session log (Go's `storage.WriteSessionLog`).
pub fn stream_log_line(line: &str) {
    let payload = serde_json::json!({ "type": "log", "data": line }).to_string();
    if let Some(state) = crate::state::last_state() {
        state.hub.broadcast_text(payload);
    }
    th_storage::write_session_log(line);
}

/// One complete log line (without its newline), treated the way Go's
/// `LogWriter.Write` treated one write: the formatted line goes to `out`
/// (stdout in the installed sink), then — unless the filter rejects it — it is
/// streamed to the WebSocket clients and the session log. Returns whether the
/// line was streamed.
pub fn write_line(out: &mut impl Write, line: &str) -> bool {
    let formatted = format_log_line(line);
    let _ = out.write_all(formatted.as_bytes());
    let _ = out.flush();
    if !should_stream(line) {
        return false;
    }
    stream_log_line(&formatted);
    true
}

/// Reads the sink's pipe and handles every complete line.
fn reader_loop(mut pipe: std::fs::File) {
    let mut buf = [0u8; 4096];
    let mut pending: Vec<u8> = Vec::new();
    let mut stdout = std::io::stdout();
    loop {
        let n = match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        pending.extend_from_slice(&buf[..n]);
        while let Some(pos) = pending.iter().position(|b| *b == b'\n') {
            let raw: Vec<u8> = pending.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&raw[..raw.len() - 1]);
            write_line(&mut stdout, text.trim_end_matches('\r'));
        }
    }
    if !pending.is_empty() {
        let text = String::from_utf8_lossy(&pending);
        write_line(&mut stdout, text.trim_end_matches('\r'));
    }
}

/// Installs the log sink (Go's `setupLogStreaming`): every line written to
/// stderr from now on is duplicated to stdout and streamed to the WebSocket
/// clients and the session log. Idempotent.
pub fn install() -> std::io::Result<()> {
    static INSTALLED: OnceLock<Result<(), String>> = OnceLock::new();
    match INSTALLED.get_or_init(install_pipe) {
        Ok(()) => Ok(()),
        Err(msg) => Err(std::io::Error::other(msg.clone())),
    }
}

fn install_pipe() -> Result<(), String> {
    // Flush anything the stderr line buffer still holds before replacing fd 2.
    let _ = std::io::stderr().flush();
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: `fds` is a valid two-element array; O_CLOEXEC keeps the fds out
    // of child processes until the write end is installed as fd 2 below.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(format!("pipe2: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: fds[0] is the fresh pipe's read end; ownership moves into `File`.
    let read_end = unsafe { std::fs::File::from_raw_fd(fds[0]) };
    // Spawn the reader before redirecting: if the thread cannot be started the
    // stderr fd is left untouched.
    if let Err(e) = std::thread::Builder::new()
        .name("log-stream".to_string())
        .spawn(move || reader_loop(read_end))
    {
        // SAFETY: closing our write end makes no other process share it.
        unsafe { libc::close(fds[1]) };
        return Err(format!("spawn log reader: {e}"));
    }
    // SAFETY: dup2 makes fd 2 the pipe's write end (like Go's log.SetOutput,
    // child processes inherit it and keep logging to the stream).
    if unsafe { libc::dup2(fds[1], 2) } < 0 {
        let e = std::io::Error::last_os_error();
        // SAFETY: closing the write end makes the reader see EOF and exit.
        unsafe { libc::close(fds[1]) };
        return Err(format!("dup2: {e}"));
    }
    // SAFETY: fds[1] has been duplicated onto fd 2; close the original.
    unsafe { libc::close(fds[1]) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Go `LogWriter.Write` filter, rule by rule.
    #[test]
    fn filter_matches_go_log_writer() {
        // Empty and whitespace-only writes are dropped.
        assert!(!should_stream(""));
        assert!(!should_stream("   "));
        assert!(!should_stream("\t  \t"));
        // Lines that are just a short `===` separator are dropped
        // (`len(trimmed) <= 10`, trimmed first).
        assert!(!should_stream("==="));
        assert!(!should_stream("===="));
        assert!(!should_stream("==========")); // 10 bytes
        assert!(!should_stream("    ====   "));
        assert!(should_stream("=== separator goes here")); // > 10 bytes → kept
        assert!(should_stream("===========")); // 11 bytes
        // Lines containing the `ASK ===` prompt are dropped.
        assert!(!should_stream("ASK ==="));
        assert!(!should_stream("some prompt ASK === here"));
        assert!(!should_stream("ASK ===\n"));
        // Ordinary lines are kept.
        assert!(should_stream("hello"));
        assert!(should_stream("Server running on http://0.0.0.0:8080"));
        assert!(should_stream("  indented but not separators"));
    }

    /// Go's `log.LstdFlags` prefix: `YYYY/MM/DD HH:MM:SS <line>\n`.
    #[test]
    fn format_prefixes_go_log_timestamp() {
        let out = format_log_line("hello world");
        assert!(out.ends_with(" hello world\n"), "missing message: {out:?}");
        let stamp = &out[..out.len() - " hello world\n".len()];
        assert_eq!(stamp.len(), 19, "timestamp {stamp:?}");
        let b = stamp.as_bytes();
        assert!(
            b.iter().all(|c| c.is_ascii_digit() || matches!(c, b'/' | b':' | b' ')),
            "{stamp:?}"
        );
        assert_eq!(&stamp[4..5], "/");
        assert_eq!(&stamp[7..8], "/");
        assert_eq!(&stamp[10..11], " ");
        assert_eq!(&stamp[13..14], ":");
        assert_eq!(&stamp[16..17], ":");
        assert_eq!(out.lines().count(), 1);
        // Blank lines stay blank.
        assert_eq!(format_log_line(""), "\n");
        assert_eq!(format_log_line("   "), "   \n");
    }
}
