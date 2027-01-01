//! Process/thread dump for `GET /concept-space/goroutines` (port of Go's
//! `ConceptSpaceGoroutinesHandler` in `backend/internal/http/concept_space.go`).
//!
//! Go serves `runtime.Stack(buf, true)`: a text listing of every goroutine
//! with its stack, for finding leaks. Rust has no goroutine runtime, so the
//! equivalent dump lists every OS thread of the process from `/proc/self/task`
//! (id, name, scheduler state and kernel wait channel) plus the call stack of
//! the thread answering the request.

/// The text dump served by `GET /concept-space/goroutines`.
pub fn dump() -> String {
    let mut out = String::new();
    let pid = std::process::id();
    let mut tids = list_tids();
    tids.sort_unstable();
    let this_tid = current_tid();
    out.push_str(&format!("pid {pid}, threads {}\n", tids.len()));
    for line in process_summary() {
        out.push_str(&line);
        out.push('\n');
    }
    for tid in &tids {
        let comm = read_trim(&format!("/proc/self/task/{tid}/comm"));
        let state = thread_state(*tid).unwrap_or_else(|| "?".to_string());
        let wchan = read_trim(&format!("/proc/self/task/{tid}/wchan"));
        let here = if *tid == this_tid { " (this thread)" } else { "" };
        out.push_str(&format!("thread {tid} [{comm}] state {state}{here}"));
        if !wchan.is_empty() && wchan != "0" {
            out.push_str(&format!(" wchan {wchan}"));
        }
        out.push('\n');
    }
    out.push_str(&format!("thread {this_tid} (this thread) stack:\n"));
    let stack = std::backtrace::Backtrace::force_capture().to_string();
    out.push_str(&stack);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn list_tids() -> Vec<i64> {
    let mut tids = Vec::new();
    if let Ok(dir) = std::fs::read_dir("/proc/self/task") {
        for entry in dir.flatten() {
            if let Some(tid) = entry.file_name().to_str().and_then(|s| s.parse::<i64>().ok()) {
                tids.push(tid);
            }
        }
    }
    tids
}

/// `/proc/thread-self` is a symlink to `/proc/<pid>/task/<tid>`.
fn current_tid() -> i64 {
    std::fs::read_link("/proc/thread-self")
        .ok()
        .and_then(|p| p.file_name().and_then(|n| n.to_str()).and_then(|s| s.parse().ok()))
        .unwrap_or(0)
}

fn read_trim(path: &str) -> String {
    std::fs::read_to_string(path).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// The scheduler state letter from `/proc/self/task/<tid>/stat` (field 3,
/// after the parenthesised command name, which may itself contain spaces or
/// `)`).
fn thread_state(tid: i64) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/self/task/{tid}/stat")).ok()?;
    let close = stat.rfind(')')?;
    stat[close + 1..].split_whitespace().next().map(str::to_string)
}

/// The memory figures of `/proc/self/status` (Go's `/concept-space/state`
/// memory block reads `runtime.ReadMemStats`; these are the closest figures).
fn process_summary() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some((key, value)) = line.split_once(':')
                && matches!(key, "VmSize" | "VmRSS" | "VmHWM")
            {
                out.push(format!("{key}:{value}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dump_lists_process_threads_and_stack() {
        let text = dump();
        assert!(text.starts_with(&format!("pid {}", std::process::id())), "{text}");
        // At least one OS thread line for this test thread.
        assert!(
            text.lines().any(|l| l.starts_with("thread ") && l.contains("] state ")),
            "{text}"
        );
        // The request thread's stack carries resolved function names (std's
        // backtrace symbolizer reads the binary's symbol table).
        let stack = text.split("(this thread) stack:").nth(1).unwrap_or("");
        assert!(stack.contains("threads.rs"), "stack not symbolized: {stack}");
        assert!(stack.contains("dump_lists_process_threads_and_stack"), "{stack}");
    }
}
