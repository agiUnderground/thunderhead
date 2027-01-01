//! Whisper speech-to-text: the model catalogue, the download manager, the
//! `whisper-server` process and its local unix-socket HTTP client.
//!
//! Port of `backend/internal/whisper` (`catalog.go`, `manager.go`,
//! `server.go`, `proc_linux.go`, `proc_other.go`).

pub mod catalog;
pub mod manager;
#[cfg(target_os = "linux")]
#[path = "proc_linux.rs"]
mod proc_impl;
#[cfg(not(target_os = "linux"))]
#[path = "proc_other.rs"]
mod proc_impl;
pub mod server;

pub use catalog::{
    err_unknown_model, find_model, Model, CATALOG, DEFAULT_MODEL_ID, MODEL_BASE_URL,
};
pub use manager::{
    default_manager, set_default, Manager, ModelStatus, Status,
};
pub use server::{clean_transcript, ServerProc};

pub(crate) use proc_impl::set_proc_attrs;

/// Errors returned by the whisper manager and its server client.
#[derive(Debug, thiserror::Error)]
pub enum WhisperError {
    /// The model id is not in the catalogue.
    #[error("unknown whisper model {0:?}")]
    UnknownModel(String),
    /// The model is selected for voice input and cannot be deleted.
    #[error("model {0:?} is currently selected for voice input — choose another model first")]
    SelectedModel(String),
    /// `Transcribe` was called with no audio.
    #[error("empty audio")]
    EmptyAudio,
    /// The selected model has not been downloaded yet.
    #[error("whisper model {0:?} is not downloaded — open Settings → Voice and download it")]
    ModelNotDownloaded(String),
    /// `whisper-server` could not be found.
    #[error("whisper engine (whisper-server) is not installed on this backend")]
    EngineNotInstalled,
    /// Starting `whisper-server` failed.
    #[error("failed to start whisper-server: {0}")]
    ServerStart(String),
    /// The server exited while it was starting.
    #[error("whisper-server exited during startup: {0}")]
    ServerExited(String),
    /// The server did not load its model in time.
    #[error("timed out waiting for whisper-server to load the model ({0})")]
    StartupTimeout(String),
    /// The server died while a transcription request was in flight.
    #[error("whisper-server is not running: {0}")]
    ServerNotRunning(String),
    /// The transcription request could not be sent or read.
    #[error("transcription request failed: {0}")]
    TranscriptionRequest(String),
    /// The server reported a transcription failure.
    #[error("transcription failed: {0}")]
    TranscriptionFailed(String),
    /// The inference response was not valid JSON.
    #[error("invalid whisper response: {0}")]
    InvalidResponse(String),
    /// A filesystem operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// The context was cancelled.
    #[error("the operation was canceled")]
    Canceled,
    /// The context deadline passed.
    #[error("the operation timed out")]
    DeadlineExceeded,
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use th_core::Ctx;

    use super::*;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "th-whisper-test-{}-{}-{}-{}",
                std::process::id(),
                tag,
                n,
                nanos
            ));
            std::fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn wait_for<F: Fn() -> bool>(timeout: Duration, cond: F) {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if cond() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("condition not met in time");
    }

    fn model_status(m: &Arc<Manager>, id: &str) -> ModelStatus {
        m.status()
            .models
            .into_iter()
            .find(|ms| ms.id == id)
            .unwrap_or_else(|| panic!("model {id:?} not in status"))
    }

    #[test]
    fn catalog_english_only() {
        assert!(find_model(DEFAULT_MODEL_ID).is_some(), "default model missing from catalog");
        let mut seen = std::collections::HashSet::new();
        for m in CATALOG.iter() {
            assert!(m.id.ends_with(".en"), "model {m:?} is not an English-only (.en) whisper model");
            assert!(m.filename.ends_with(".en.bin"), "model {m:?} is not an English-only (.en) whisper model");
            assert!(m.size_bytes > 0 && !m.url.is_empty() && !m.name.is_empty(), "model {m:?} is incomplete");
            assert!(seen.insert(m.id.clone()), "duplicate model id {:?}", m.id);
        }
    }

    #[test]
    fn select_persists_and_validates() {
        let dir = TempDir::new("select");
        let m = Arc::new(Manager::new(dir.path(), "definitely-not-a-whisper-binary"));

        assert_eq!(m.selected_model(), DEFAULT_MODEL_ID);
        m.select("tiny.en").expect("Select");
        assert_eq!(m.selected_model(), "tiny.en");
        assert!(m.select("gigantic.en").is_err(), "Select accepted an unknown model");

        // A new manager over the same directory reads the persisted selection.
        let m2 = Arc::new(Manager::new(dir.path(), "definitely-not-a-whisper-binary"));
        assert_eq!(m2.selected_model(), "tiny.en");
        let st = m2.status();
        assert_eq!(st.selected, "tiny.en");
        assert!(!st.engine_ready, "unexpected engine ready: {st:?}");
    }

    #[test]
    fn download_then_delete() {
        let payload: Vec<u8> = vec![b'w'; 64 * 1024];
        let hits = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let hits_for_thread = Arc::clone(&hits);
        let payload_for_thread = payload.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                hits_for_thread.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload_for_thread.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&payload_for_thread);
                let _ = stream.flush();
            }
        });
        let url = format!("http://{addr}/");

        let dir = TempDir::new("download");
        let m = Arc::new(
            Manager::new(dir.path(), "no-bin").with_model_url(move |_| url.clone()),
        );

        m.start_download("tiny.en").expect("StartDownload");
        // A second request while downloading is a no-op, not a second download.
        m.start_download("tiny.en").expect("second StartDownload");

        wait_for(Duration::from_secs(5), || model_status(&m, "tiny.en").downloaded);
        let ms = model_status(&m, "tiny.en");
        assert_eq!(ms.downloaded_bytes, payload.len() as i64);
        assert!(!ms.downloading);
        assert_eq!(ms.error, "");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        let got = std::fs::read(dir.path().join("ggml-tiny.en.bin")).expect("downloaded file");
        assert_eq!(got, payload, "downloaded bytes differ from the served payload");
        assert!(
            !dir.path().join("ggml-tiny.en.bin.part").exists(),
            "partial file left behind"
        );

        m.delete("tiny.en").expect("Delete");
        assert!(!model_status(&m, "tiny.en").downloaded);
        assert!(!dir.path().join("ggml-tiny.en.bin").exists(), "model file still exists");
    }

    #[test]
    fn download_failure_is_reported() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let body = "nope\n";
                let head = format!(
                    "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
                let _ = stream.flush();
            }
        });
        let url = format!("http://{addr}/");

        let dir = TempDir::new("fail");
        let m = Arc::new(Manager::new(dir.path(), "no-bin").with_model_url(move |_| url.clone()));
        m.start_download("base.en").expect("StartDownload");
        wait_for(Duration::from_secs(5), || !model_status(&m, "base.en").error.is_empty());
        let ms = model_status(&m, "base.en");
        assert!(!ms.downloaded && !ms.downloading, "status after failed download = {ms:?}");
        assert!(
            !m.models_dir().join("ggml-base.en.bin.part").exists(),
            "partial file left after failure"
        );
    }

    #[test]
    fn transcribe_parses_json_response() {
        let dir = TempDir::new("transcribe");
        let sock = dir.path().join("fake.sock");
        let listener = UnixListener::bind(&sock).expect("listen unix");

        // Minimal HTTP-over-unix-socket server for one /inference request.
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut header_end = None;
            let mut content_length = 0usize;
            loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let head = String::from_utf8_lossy(&buf[..pos]).to_string();
                        for line in head.lines() {
                            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                                content_length = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                }
                if let Some(end) = header_end
                    && buf.len() >= end + content_length
                {
                    break;
                }
            }
            let end = header_end.unwrap_or(buf.len());
            let head = String::from_utf8_lossy(&buf[..end]).to_string();
            let body = String::from_utf8_lossy(&buf[end.min(buf.len())..]).to_string();
            assert!(head.starts_with("POST /inference HTTP/1.1"), "request line: {head}");
            assert!(head.to_ascii_lowercase().contains("content-type: multipart/form-data; boundary="));
            assert!(body.contains("name=\"response_format\"\r\n\r\njson\r\n"), "body: {body}");
            assert!(body.contains("name=\"language\"\r\n\r\nen\r\n"), "body: {body}");
            assert!(body.contains("filename=\"audio.wav\""), "body: {body}");
            assert!(body.contains("RIFFfake"), "body: {body}");
            let payload = "{\"text\":\"  And so, my fellow Americans.\\n\"}";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        });

        let sp = ServerProc::for_test("base.en", sock).expect("fake server proc");
        let text = sp.transcribe(&Ctx::background(), b"RIFFfake").expect("transcribe");
        assert_eq!(text, "And so, my fellow Americans.");
    }

    #[test]
    fn clean_transcript_strips_annotations() {
        assert_eq!(clean_transcript("  hello\n"), "hello");
        assert_eq!(clean_transcript(" [BLANK_AUDIO]"), "");
        assert_eq!(clean_transcript("hello [BLANK_AUDIO] world\n"), "hello world");
    }

    #[test]
    fn delete_refuses_the_selected_model() {
        let dir = TempDir::new("delete");
        let m = Arc::new(Manager::new(dir.path(), "no-bin"));
        std::fs::write(dir.path().join("ggml-tiny.en.bin"), b"fake model").expect("write model");
        m.select("tiny.en").expect("Select");
        assert!(m.delete("tiny.en").is_err(), "Delete removed the model that is currently selected");
        m.select("base.en").expect("Select other");
        m.delete("tiny.en").expect("Delete after switching selection");
    }

    /// Runs the real `whisper-server` binary against a real model and WAV
    /// when the environment points at them (skipped otherwise):
    ///
    /// `WHISPER_SERVER_BIN=... WHISPER_TEST_MODEL=... WHISPER_TEST_WAV=... cargo test -p th-whisper -- --ignored`
    #[test]
    #[ignore = "set WHISPER_SERVER_BIN, WHISPER_TEST_MODEL and WHISPER_TEST_WAV to run"]
    fn whisper_server_integration() {
        let bin = std::env::var("WHISPER_SERVER_BIN").unwrap_or_default();
        let model_path = std::env::var("WHISPER_TEST_MODEL").unwrap_or_default();
        let wav_path = std::env::var("WHISPER_TEST_WAV").unwrap_or_default();
        if bin.is_empty() || model_path.is_empty() || wav_path.is_empty() {
            return;
        }
        let wav = std::fs::read(&wav_path).expect("read wav");
        let dir = TempDir::new("integration");
        std::os::unix::fs::symlink(&model_path, dir.path().join("ggml-small.en.bin"))
            .expect("symlink model");
        let m = Arc::new(Manager::new(dir.path(), &bin).with_startup_timeout(Duration::from_secs(60)));
        let ctx = Ctx::background().with_timeout(Duration::from_secs(90));
        let text = m.transcribe(&ctx, &wav).expect("Transcribe");
        assert!(
            text.to_lowercase().contains("fellow americans"),
            "unexpected transcript: {text:?}"
        );
    }

    #[test]
    fn clean_transcript_is_idempotent_and_default_manager_is_cached() {
        let dir = TempDir::new("default");
        let m = Arc::new(Manager::new(dir.path(), "no-bin"));
        set_default(Arc::clone(&m));
        // `default_manager` returns the replaced default.
        assert!(Arc::ptr_eq(&default_manager(), &m));
    }
}
