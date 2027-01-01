//! The `whisper-server` process and its local HTTP protocol (port of
//! `server.go`).
//!
//! `whisper-server` is bound to a unix socket inside the models directory;
//! `/health` reports when the model is loaded and `/inference` transcribes a
//! WAV file.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use reqwest::header::CONTENT_TYPE;
use serde::Deserialize;
use th_core::{Ctx, CtxErr};

use crate::{WhisperError};

/// How often the waiter thread reaps the child process.
const WAITER_POLL: Duration = Duration::from_millis(15);
/// How long `/health` may take before a probe is abandoned.
const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a newly started server may take to load the model.
pub(crate) const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(120);
/// The `/inference` response body limit (`4 << 20` bytes).
const TRANSCRIPTION_BODY_LIMIT: u64 = 4 << 20;
/// The multipart boundary used for `/inference`.
const MULTIPART_BOUNDARY: &str = "----thunderhead-whisper-boundary";

/// One running `whisper-server` process bound to a unix socket.
pub struct ServerProc {
    /// The model id the server was started with.
    pub model_id: String,
    /// The unix socket the server listens on.
    pub sock_path: PathBuf,
    process: Arc<ProcessHandle>,
    client: reqwest::blocking::Client,
    stopped: Mutex<bool>,
}

struct ProcessState {
    exited: bool,
    exit_err: Option<String>,
}

/// The child process behind a [`ServerProc`], reaped by a background thread.
struct ProcessHandle {
    pid: u32,
    child: Mutex<Option<Child>>,
    state: Mutex<ProcessState>,
    cond: Condvar,
}

/// Describe a non-zero exit the way Go's `exec.Cmd.Wait` error does.
fn exit_error(status: &ExitStatus) -> Option<String> {
    if status.success() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return Some(format!("signal: {sig}"));
        }
    }
    Some(match status.code() {
        Some(code) => format!("exit status {code}"),
        None => "process exited".to_string(),
    })
}

impl ProcessHandle {
    fn spawn_waiter(pid: u32, child: Child) -> Arc<ProcessHandle> {
        let handle = Arc::new(ProcessHandle {
            pid,
            child: Mutex::new(Some(child)),
            state: Mutex::new(ProcessState { exited: false, exit_err: None }),
            cond: Condvar::new(),
        });
        let waiter = Arc::clone(&handle);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(WAITER_POLL);
                let outcome = {
                    let mut guard = waiter.child.lock().unwrap_or_else(|e| e.into_inner());
                    match guard.as_mut() {
                        None => Some(None),
                        Some(child) => match child.try_wait() {
                            Ok(Some(status)) => {
                                *guard = None;
                                Some(exit_error(&status))
                            }
                            Ok(None) => None,
                            Err(e) => {
                                *guard = None;
                                Some(Some(e.to_string()))
                            }
                        },
                    }
                };
                if let Some(err) = outcome {
                    let mut st = waiter.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.exited = true;
                    if st.exit_err.is_none() {
                        st.exit_err = err;
                    }
                    waiter.cond.notify_all();
                    break;
                }
            }
        });
        handle
    }

    /// A handle that reports itself alive forever (used by unit tests that
    /// talk to a fake socket server).
    #[cfg(test)]
    fn alive_forever() -> Arc<ProcessHandle> {
        Arc::new(ProcessHandle {
            pid: 0,
            child: Mutex::new(None),
            state: Mutex::new(ProcessState { exited: false, exit_err: None }),
            cond: Condvar::new(),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, ProcessState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_alive(&self) -> bool {
        !self.state().exited
    }

    /// The exit error, or `None` while the process is still running.
    fn err(&self) -> Option<String> {
        let st = self.state();
        if !st.exited {
            return None;
        }
        Some(st.exit_err.clone().unwrap_or_else(|| "process exited".to_string()))
    }

    fn signal(&self, sig: i32) {
        #[cfg(unix)]
        {
            // SAFETY: `kill(2)` on our own child pid; errors (already exited)
            // are ignored like Go's `Process.Signal` result is.
            unsafe {
                libc::kill(self.pid as libc::pid_t, sig);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = sig;
            if let Some(child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                let _ = child.kill();
            }
        }
    }

    /// Wait until the process exited or the timeout elapsed.
    fn wait_exited(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut st = self.state();
        loop {
            if st.exited {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (guard, _) = self
                .cond
                .wait_timeout(st, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            st = guard;
        }
    }

    fn stop(&self) {
        if self.is_alive() {
            self.signal(libc_sigint());
            if !self.wait_exited(Duration::from_millis(1500)) {
                self.signal(libc_sigkill());
                self.wait_exited(Duration::from_secs(10));
            }
        }
    }
}

#[cfg(unix)]
fn libc_sigint() -> i32 {
    libc::SIGINT
}

#[cfg(unix)]
fn libc_sigkill() -> i32 {
    libc::SIGKILL
}

#[cfg(not(unix))]
fn libc_sigint() -> i32 {
    0
}

#[cfg(not(unix))]
fn libc_sigkill() -> i32 {
    0
}

/// Build the blocking HTTP client that talks to `whisper-server` over its
/// unix socket.
fn unix_http_client(sock: &Path) -> Result<reqwest::blocking::Client, WhisperError> {
    reqwest::blocking::Client::builder()
        .unix_socket(sock.to_path_buf())
        .pool_max_idle_per_host(2)
        .pool_idle_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| WhisperError::ServerStart(e.to_string()))
}

impl ServerProc {
    /// Wrap an already-spawned child process.
    pub(crate) fn spawn(model_id: &str, sock_path: PathBuf, mut child: Child) -> Result<ServerProc, WhisperError> {
        let client = match unix_http_client(&sock_path) {
            Ok(client) => client,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let pid = child.id();
        let process = ProcessHandle::spawn_waiter(pid, child);
        Ok(ServerProc {
            model_id: model_id.to_string(),
            sock_path,
            process,
            client,
            stopped: Mutex::new(false),
        })
    }

    /// A proc backed by a fake socket server (unit tests only).
    #[cfg(test)]
    pub(crate) fn for_test(model_id: &str, sock_path: PathBuf) -> Result<ServerProc, WhisperError> {
        let client = unix_http_client(&sock_path)?;
        Ok(ServerProc {
            model_id: model_id.to_string(),
            sock_path,
            process: ProcessHandle::alive_forever(),
            client,
            stopped: Mutex::new(false),
        })
    }

    /// True while the process has not exited.
    pub fn is_alive(&self) -> bool {
        self.process.is_alive()
    }

    /// The exit error ("process exited" / "exit status N") once exited.
    pub fn err(&self) -> Option<String> {
        self.process.err()
    }

    /// Wait until the process exits or `timeout` elapses (true when exited).
    pub(crate) fn wait_exited(&self, timeout: Duration) -> bool {
        self.process.wait_exited(timeout)
    }

    /// Stop the server: interrupt it, give it 1.5 s, then kill it, and remove
    /// the socket.
    pub(crate) fn stop(&self) {
        let mut stopped = self.stopped.lock().unwrap_or_else(|e| e.into_inner());
        if *stopped {
            return;
        }
        *stopped = true;
        drop(stopped);
        self.process.stop();
        let _ = std::fs::remove_file(&self.sock_path);
    }

    /// Probe `/health` (a 200 means the model is loaded and ready).
    pub(crate) fn health(&self) -> bool {
        match self.client.get("http://whisper/health").timeout(HEALTH_TIMEOUT).send() {
            Ok(resp) => resp.status().as_u16() == 200,
            Err(_) => false,
        }
    }

    /// Post a WAV file to `/inference` and return the transcribed text.
    pub(crate) fn transcribe(&self, ctx: &Ctx, wav: &[u8]) -> Result<String, WhisperError> {
        check_ctx(ctx)?;
        let body = multipart_body(wav);
        let response = self
            .client
            .post("http://whisper/inference")
            .header(CONTENT_TYPE, format!("multipart/form-data; boundary={MULTIPART_BOUNDARY}"))
            .body(body)
            .send();
        let mut response = match response {
            Ok(r) => r,
            Err(e) => {
                if !self.is_alive() {
                    return Err(WhisperError::ServerNotRunning(
                        self.err().unwrap_or_else(|| "process exited".to_string()),
                    ));
                }
                return Err(WhisperError::TranscriptionRequest(e.to_string()));
            }
        };
        let status = response.status();
        let mut raw = Vec::new();
        let mut chunk = [0u8; 64 * 1024];
        let mut total: u64 = 0;
        while total < TRANSCRIPTION_BODY_LIMIT {
            let want = ((TRANSCRIPTION_BODY_LIMIT - total) as usize).min(chunk.len());
            let n = response
                .read(&mut chunk[..want])
                .map_err(|e| WhisperError::TranscriptionRequest(e.to_string()))?;
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..n]);
            total += n as u64;
        }
        check_ctx(ctx)?;
        if status.as_u16() != 200 {
            if let Ok(e) = serde_json::from_slice::<WhisperResponse>(&raw)
                && !e.error.is_empty()
            {
                return Err(WhisperError::TranscriptionFailed(e.error));
            }
            return Err(WhisperError::TranscriptionFailed(format!(
                "HTTP {}: {}",
                status.as_u16(),
                String::from_utf8_lossy(&raw).trim()
            )));
        }
        let out: WhisperResponse = serde_json::from_slice(&raw)
            .map_err(|e| WhisperError::InvalidResponse(e.to_string()))?;
        if !out.error.is_empty() {
            return Err(WhisperError::TranscriptionFailed(out.error));
        }
        Ok(clean_transcript(&out.text))
    }
}

#[derive(Debug, Default, Deserialize)]
struct WhisperResponse {
    #[serde(default)]
    text: String,
    #[serde(default)]
    error: String,
}

/// Trim whitespace/newlines and drop whisper's non-speech annotations such as
/// `[BLANK_AUDIO]` if the model still emits one.
pub fn clean_transcript(s: &str) -> String {
    let s = s.trim();
    if s.is_empty() {
        return String::new();
    }
    let s = s
        .replace("[BLANK_AUDIO]", "")
        .replace("(blank audio)", "")
        .replace("[ Silence ]", "");
    s.split_whitespace().collect::<Vec<_>>().join(" ").trim().to_string()
}

fn push_field(body: &mut Vec<u8>, name: &str, value: &str) {
    body.extend_from_slice(
        format!(
            "--{MULTIPART_BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        )
        .as_bytes(),
    );
}

/// The `/inference` multipart body: the WAV as `file` (`audio.wav`) followed
/// by the fixed decoding options.
fn multipart_body(wav: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav.len() + 512);
    body.extend_from_slice(
        format!(
            "--{MULTIPART_BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(wav);
    body.extend_from_slice(b"\r\n");
    push_field(&mut body, "response_format", "json");
    push_field(&mut body, "language", "en");
    push_field(&mut body, "temperature", "0.0");
    push_field(&mut body, "temperature_inc", "0.2");
    push_field(&mut body, "suppress_nst", "true");
    body.extend_from_slice(format!("--{MULTIPART_BOUNDARY}--\r\n").as_bytes());
    body
}

fn check_ctx(ctx: &Ctx) -> Result<(), WhisperError> {
    match ctx.err() {
        None => Ok(()),
        Some(CtxErr::Canceled) => Err(WhisperError::Canceled),
        Some(CtxErr::DeadlineExceeded) => Err(WhisperError::DeadlineExceeded),
    }
}

/// Spawn `bin` with the whisper-server arguments (port of `ensureServer`'s
/// command construction).
pub(crate) fn spawn_whisper_server(
    bin: &str,
    model_path: &Path,
    sock_path: &Path,
    log_path: &Path,
) -> Result<(Child, Option<std::fs::File>), WhisperError> {
    let args: Vec<String> = vec![
        "-m".to_string(),
        model_path.to_string_lossy().into_owned(),
        "-l".to_string(),
        "en".to_string(),
        // CPU only, never touch a GPU.
        "-ng".to_string(),
        // 4 threads is whisper.cpp's default and the fastest choice in
        // practice: its thread pool spins while waiting, so on a busy machine
        // more threads make it slower (measured on this host: 10 s of audio
        // with small.en took 7.3 s with 4 threads, 9.6 s with 2 and 19.5 s
        // with 8).
        "-t".to_string(),
        WHISPER_THREADS.to_string(),
        "--host".to_string(),
        sock_path.to_string_lossy().into_owned(),
    ];

    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .ok();
    let mut cmd = Command::new(bin);
    cmd.args(&args).envs(std::env::vars());
    match &log_file {
        Some(file) => {
            match (file.try_clone(), file.try_clone()) {
                (Ok(out), Ok(err)) => {
                    cmd.stdout(Stdio::from(out));
                    cmd.stderr(Stdio::from(err));
                }
                _ => {
                    cmd.stdout(Stdio::null());
                    cmd.stderr(Stdio::null());
                }
            };
        }
        None => {
            cmd.stdout(Stdio::null());
            cmd.stderr(Stdio::null());
        }
    }
    crate::set_proc_attrs(&mut cmd);
    let child = cmd
        .spawn()
        .map_err(|e| WhisperError::ServerStart(e.to_string()))?;
    Ok((child, log_file))
}

/// The thread count whisper-server is started with.
pub(crate) const WHISPER_THREADS: u32 = 4;
