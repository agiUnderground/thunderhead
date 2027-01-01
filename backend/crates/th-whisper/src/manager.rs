//! The whisper model manager: the models on disk, the selected model, the
//! downloads and the lazily started `whisper-server` process (port of
//! `manager.go`).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use th_core::Ctx;

use crate::catalog::{err_unknown_model, find_model, Model, CATALOG, DEFAULT_MODEL_ID};
use crate::server::{spawn_whisper_server, ServerProc, DEFAULT_STARTUP_TIMEOUT};
use crate::WhisperError;

/// The JSON file (next to the models) that remembers which model the user
/// selected.
const SETTINGS_FILE: &str = "settings.json";
/// The copy buffer size (`256 << 10` in the Go downloader).
const DOWNLOAD_BUFFER: usize = 256 * 1024;

/// One catalog model plus its local state, as reported to the UI.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelStatus {
    pub id: String,
    pub name: String,
    #[serde(rename = "sizeBytes")]
    pub size_bytes: i64,
    pub downloaded: bool,
    #[serde(rename = "downloadedBytes")]
    pub downloaded_bytes: i64,
    pub downloading: bool,
    /// 0..1 while downloading.
    pub progress: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// The whole whisper state shown in Settings → Voice.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub models: Vec<ModelStatus>,
    pub selected: String,
    #[serde(rename = "engineReady")]
    pub engine_ready: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub engine_path: String,
}

#[derive(Debug, Default, Deserialize, Serialize)]
struct Settings {
    #[serde(default)]
    selected: String,
}

#[derive(Debug)]
struct DownloadState {
    active: bool,
    done: i64,
    total: i64,
    err: String,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct ManagerState {
    selected: String,
    selected_ok: bool,
    downloads: HashMap<String, DownloadState>,
    server: Option<Arc<ServerProc>>,
}

/// Outcome of one download attempt.
enum DownloadOutcome {
    Done,
    Canceled,
    Failed(String),
}

/// The manager owning the whisper models on disk, the selected model,
/// downloads and the lazily started `whisper-server` process.
pub struct Manager {
    models_dir: PathBuf,
    bin_path: String,
    state: Mutex<ManagerState>,
    /// Serializes server start/stop and transcription (`procMu`).
    proc_lock: Mutex<()>,
    /// Used for model downloads. Built lazily on the first download thread:
    /// `reqwest::blocking::Client::build` must not run inside an async runtime.
    http_client: std::sync::OnceLock<reqwest::blocking::Client>,
    model_url: Box<dyn Fn(&Model) -> String + Send + Sync>,
    startup_timeout: Duration,
}

impl Manager {
    /// Build a manager rooted at `models_dir` (created on demand). `bin_path`
    /// is the `whisper-server` executable; an empty value falls back to
    /// `$WHISPER_SERVER_BIN` and then to `whisper-server` on `$PATH`.
    pub fn new(models_dir: impl Into<PathBuf>, bin_path: &str) -> Manager {
        let mut bin = bin_path.to_string();
        if bin.is_empty() {
            bin = std::env::var("WHISPER_SERVER_BIN").unwrap_or_default();
        }
        if bin.is_empty() {
            bin = "whisper-server".to_string();
        }
        Manager {
            models_dir: models_dir.into(),
            bin_path: bin,
            state: Mutex::new(ManagerState::default()),
            proc_lock: Mutex::new(()),
            http_client: std::sync::OnceLock::new(),
            model_url: Box::new(|m: &Model| m.url.clone()),
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
        }
    }

    /// Override how a model's download URL is computed (a test seam: the Go
    /// tests replace `Manager.modelURL`).
    pub fn with_model_url<F>(mut self, f: F) -> Manager
    where
        F: Fn(&Model) -> String + Send + Sync + 'static,
    {
        self.model_url = Box::new(f);
        self
    }

    /// Override how long a starting server may take to load its model.
    pub fn with_startup_timeout(mut self, timeout: Duration) -> Manager {
        self.startup_timeout = timeout;
        self
    }

    /// The directory holding the model files.
    pub fn models_dir(&self) -> &Path {
        &self.models_dir
    }

    /// The path of a model file once downloaded.
    pub fn model_path(&self, model: &Model) -> PathBuf {
        self.models_dir.join(model.file_name())
    }

    /// The currently selected model id.
    pub fn selected_model(&self) -> String {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.selected_locked(&mut st)
    }

    /// Lazily read the selection from `settings.json` (default: `base.en`).
    /// The caller holds the state lock.
    fn selected_locked(&self, state: &mut ManagerState) -> String {
        if !state.selected_ok {
            state.selected_ok = true;
            state.selected = DEFAULT_MODEL_ID.to_string();
            if let Ok(data) = std::fs::read(self.models_dir.join(SETTINGS_FILE))
                && let Ok(s) = serde_json::from_slice::<Settings>(&data)
                && find_model(&s.selected).is_some()
            {
                state.selected = s.selected;
            }
        }
        state.selected.clone()
    }

    /// Return the `whisper-server` path if it exists.
    pub fn resolve_bin(&self) -> String {
        if self.bin_path.contains(std::path::MAIN_SEPARATOR) {
            if let Ok(meta) = std::fs::metadata(&self.bin_path)
                && meta.is_file()
            {
                return self.bin_path.clone();
            }
            return String::new();
        }
        find_in_path(&self.bin_path).unwrap_or_default()
    }

    /// Report the catalog, the local state of every model and whether the
    /// whisper engine binary is available.
    pub fn status(&self) -> Status {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Status { selected: self.selected_locked(&mut st), ..Default::default() };
        let bin = self.resolve_bin();
        if !bin.is_empty() {
            out.engine_ready = true;
            out.engine_path = bin;
        }
        for model in CATALOG.iter() {
            let mut ms = ModelStatus {
                id: model.id.clone(),
                name: model.name.clone(),
                size_bytes: model.size_bytes,
                ..Default::default()
            };
            if let Ok(meta) = std::fs::metadata(self.model_path(model))
                && meta.is_file()
                && meta.len() > 0
            {
                ms.downloaded = true;
                ms.downloaded_bytes = meta.len() as i64;
            }
            if let Some(d) = st.downloads.get(&model.id) {
                ms.downloading = d.active;
                ms.downloaded_bytes = d.done;
                ms.error = d.err.clone();
                let mut total = d.total;
                if total <= 0 {
                    total = model.size_bytes;
                }
                if total > 0 {
                    ms.progress = d.done as f64 / total as f64;
                    if ms.progress > 1.0 {
                        ms.progress = 1.0;
                    }
                }
            }
            out.models.push(ms);
        }
        out
    }

    /// Persist the selected model and stop the running `whisper-server` so
    /// the next transcription loads the new model.
    pub fn select(self: &Arc<Self>, id: &str) -> Result<(), WhisperError> {
        if find_model(id).is_none() {
            return Err(err_unknown_model(id));
        }
        let _proc = self.proc_lock.lock().unwrap_or_else(|e| e.into_inner());

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.selected = id.to_string();
            st.selected_ok = true;
        }

        self.save_settings(id)?;
        self.stop_server();
        // Start loading the newly selected model right away, in the background.
        let mgr = Arc::clone(self);
        std::thread::spawn(move || mgr.warmup());
        Ok(())
    }

    fn save_settings(&self, selected: &str) -> Result<(), WhisperError> {
        std::fs::create_dir_all(&self.models_dir)?;
        let mut data = serde_json::to_string_pretty(&Settings { selected: selected.to_string() })
            .map_err(|e| WhisperError::Io(std::io::Error::other(e.to_string())))?;
        data.push('\n');
        let tmp = self.models_dir.join(format!("{SETTINGS_FILE}.tmp"));
        std::fs::write(&tmp, data.as_bytes())?;
        std::fs::rename(&tmp, self.models_dir.join(SETTINGS_FILE))?;
        Ok(())
    }

    /// Start downloading a model in the background. It is a no-op if the
    /// model is already downloaded or already downloading.
    pub fn start_download(self: &Arc<Self>, id: &str) -> Result<(), WhisperError> {
        let model = find_model(id).ok_or_else(|| err_unknown_model(id))?.clone();
        std::fs::create_dir_all(&self.models_dir)?;

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Ok(meta) = std::fs::metadata(self.model_path(&model))
                && meta.is_file()
                && meta.len() > 0
            {
                return Ok(());
            }
            if st.downloads.get(id).is_some_and(|d| d.active) {
                return Ok(());
            }
            st.downloads.insert(
                id.to_string(),
                DownloadState {
                    active: true,
                    done: 0,
                    total: model.size_bytes,
                    err: String::new(),
                    cancel: Arc::new(AtomicBool::new(false)),
                },
            );
        }

        let mgr = Arc::clone(self);
        let id = id.to_string();
        std::thread::spawn(move || mgr.run_download(model, id));
        Ok(())
    }

    /// Stop an in-flight download, if any, and remove the partial file.
    pub fn cancel_download(&self, id: &str) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(d) = st.downloads.get(id)
            && d.active
        {
            d.cancel.store(true, Ordering::SeqCst);
            st.downloads.remove(id);
        }
    }

    fn run_download(self: &Arc<Self>, model: Model, id: String) {
        let cancel = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match st.downloads.get(&id) {
                Some(d) => Arc::clone(&d.cancel),
                None => return,
            }
        };
        let outcome = self.download_to_file(&model, &cancel);
        self.finish_download(&model, &id, outcome);
    }

    fn download_to_file(&self, model: &Model, cancel: &AtomicBool) -> DownloadOutcome {
        let url = (self.model_url)(model);
        let client = self
            .http_client
            .get_or_init(|| reqwest::blocking::Client::builder().build().unwrap_or_default());
        let response = client
            .get(url)
            .header(reqwest::header::USER_AGENT, "thunderhead-whisper")
            .send();
        let mut response = match response {
            Ok(r) => r,
            Err(e) => {
                if cancel.load(Ordering::SeqCst) {
                    return DownloadOutcome::Canceled;
                }
                return DownloadOutcome::Failed(e.to_string());
            }
        };
        let status = response.status();
        if status.as_u16() != 200 {
            return DownloadOutcome::Failed(format!(
                "model download failed: {} {}",
                status.as_u16(),
                status.canonical_reason().unwrap_or("")
            ));
        }
        if let Some(len) = response.content_length()
            && len > 0
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(d) = st.downloads.get_mut(&model.id) {
                d.total = len as i64;
            }
        }

        let final_path = self.model_path(model);
        let part_path = PathBuf::from(format!("{}.part", final_path.display()));
        let mut file = match std::fs::File::create(&part_path) {
            Ok(f) => f,
            Err(e) => return DownloadOutcome::Failed(e.to_string()),
        };
        let mut buf = vec![0u8; DOWNLOAD_BUFFER];
        let mut failed: Option<String> = None;
        loop {
            if cancel.load(Ordering::SeqCst) {
                drop(file);
                let _ = std::fs::remove_file(&part_path);
                return DownloadOutcome::Canceled;
            }
            match response.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Err(e) = file.write_all(&buf[..n]) {
                        failed = Some(e.to_string());
                        break;
                    }
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(d) = st.downloads.get_mut(&model.id) {
                        d.done += n as i64;
                    }
                }
                Err(e) => {
                    failed = Some(e.to_string());
                    break;
                }
            }
        }
        drop(file);
        if let Some(err) = failed {
            let _ = std::fs::remove_file(&part_path);
            return DownloadOutcome::Failed(err);
        }
        if cancel.load(Ordering::SeqCst) {
            let _ = std::fs::remove_file(&part_path);
            return DownloadOutcome::Canceled;
        }
        if let Err(e) = std::fs::rename(&part_path, &final_path) {
            let _ = std::fs::remove_file(&part_path);
            return DownloadOutcome::Failed(e.to_string());
        }
        DownloadOutcome::Done
    }

    fn finish_download(&self, model: &Model, id: &str, outcome: DownloadOutcome) {
        let (err_text, cancelled) = match outcome {
            DownloadOutcome::Done => (None, false),
            DownloadOutcome::Canceled => (Some("context canceled".to_string()), true),
            DownloadOutcome::Failed(msg) => (Some(msg), false),
        };
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match &err_text {
                Some(text) => {
                    if let Some(d) = st.downloads.get_mut(id) {
                        d.active = false;
                        d.err = text.clone();
                    }
                }
                None => {
                    st.downloads.remove(id);
                }
            }
        }
        if let Some(text) = err_text
            && !cancelled
        {
            eprintln!("whisper: download of {} failed: {}", model.id, text);
        }
    }

    /// Remove a downloaded model (and cancel an in-flight download). The model
    /// currently selected for voice input cannot be deleted: select another
    /// model first. If `whisper-server` is using the model it is stopped
    /// first.
    pub fn delete(&self, id: &str) -> Result<(), WhisperError> {
        let model = find_model(id).ok_or_else(|| err_unknown_model(id))?;
        if self.selected_model() == id {
            return Err(WhisperError::SelectedModel(id.to_string()));
        }
        self.cancel_download(id);

        let _proc = self.proc_lock.lock().unwrap_or_else(|e| e.into_inner());

        let in_use = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.server.as_ref().is_some_and(|sp| sp.model_id == id)
        };
        if in_use {
            self.stop_server();
        }

        let path = self.model_path(model);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(WhisperError::Io(e)),
        }
        let _ = std::fs::remove_file(format!("{}.part", path.display()));
        Ok(())
    }

    /// Send a PCM WAV (16-bit mono, ideally 16 kHz) to `whisper-server` and
    /// return the transcribed text. English only, CPU only.
    pub fn transcribe(&self, ctx: &Ctx, wav: &[u8]) -> Result<String, WhisperError> {
        if wav.is_empty() {
            return Err(WhisperError::EmptyAudio);
        }
        let _proc = self.proc_lock.lock().unwrap_or_else(|e| e.into_inner());

        let id = self.selected_model();
        let model = find_model(&id).ok_or_else(|| err_unknown_model(&id))?;
        let available = match std::fs::metadata(self.model_path(model)) {
            Ok(meta) => meta.is_file() && meta.len() > 0,
            Err(_) => false,
        };
        if !available {
            return Err(WhisperError::ModelNotDownloaded(id));
        }

        let sp = self.ensure_server(model)?;
        sp.transcribe(ctx, wav)
    }

    /// Start `whisper-server` for the selected model ahead of the first
    /// transcription request, so the first words do not wait for the model
    /// load.
    pub fn warmup(self: &Arc<Self>) {
        let _proc = self.proc_lock.lock().unwrap_or_else(|e| e.into_inner());

        let id = self.selected_model();
        let Some(model) = find_model(&id) else { return };
        let available = match std::fs::metadata(self.model_path(model)) {
            Ok(meta) => meta.is_file() && meta.len() > 0,
            Err(_) => false,
        };
        if !available {
            return;
        }
        if self.resolve_bin().is_empty() {
            return;
        }
        if let Err(e) = self.ensure_server(model) {
            eprintln!("whisper: warm-up failed: {e}");
        }
    }

    /// Return a running `whisper-server` for the model, starting it if needed.
    /// The caller holds `proc_lock`.
    fn ensure_server(&self, model: &Model) -> Result<Arc<ServerProc>, WhisperError> {
        let existing = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.server.clone()
        };
        if let Some(sp) = existing
            && sp.model_id == model.id
            && sp.is_alive()
        {
            return Ok(sp);
        }
        self.stop_server();

        let bin = self.resolve_bin();
        if bin.is_empty() {
            return Err(WhisperError::EngineNotInstalled);
        }

        let sock = self.models_dir.join("whisper-server.sock");
        let _ = std::fs::remove_file(&sock);
        let log_path = self.models_dir.join("whisper-server.log");

        let (child, log_file) =
            spawn_whisper_server(&bin, &self.model_path(model), &sock, &log_path)?;
        let sp = Arc::new(ServerProc::spawn(&model.id, sock, child)?);
        // The child holds its own copies of the log descriptor.
        drop(log_file);

        if let Err(e) = self.wait_ready(&sp) {
            sp.stop();
            return Err(e);
        }

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.server = Some(Arc::clone(&sp));
        }
        Ok(sp)
    }

    /// Poll the server's `/health` endpoint until the model is loaded.
    fn wait_ready(&self, sp: &Arc<ServerProc>) -> Result<(), WhisperError> {
        let timeout = if self.startup_timeout.is_zero() {
            DEFAULT_STARTUP_TIMEOUT
        } else {
            self.startup_timeout
        };
        let deadline = Instant::now() + timeout;
        loop {
            if !sp.is_alive() {
                return Err(WhisperError::ServerExited(
                    sp.err().unwrap_or_else(|| "process exited".to_string()),
                ));
            }
            if sp.health() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(WhisperError::StartupTimeout(sp.model_id.clone()));
            }
            if sp.wait_exited(Duration::from_millis(75)) {
                return Err(WhisperError::ServerExited(
                    sp.err().unwrap_or_else(|| "process exited".to_string()),
                ));
            }
        }
    }

    /// Stop the current `whisper-server`, if any. The caller holds
    /// `proc_lock`.
    fn stop_server(&self) {
        let sp = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.server.take()
        };
        if let Some(sp) = sp {
            sp.stop();
        }
        let _ = std::fs::remove_file(self.models_dir.join("whisper-server.sock"));
    }
}

/// Find an executable on `$PATH` (Go's `exec.LookPath`).
fn find_in_path(name: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if is_executable_file(&candidate) {
            return Some(candidate.to_string_lossy().into_owned());
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

static DEFAULT_MANAGER: LazyLock<Mutex<Option<Arc<Manager>>>> = LazyLock::new(|| Mutex::new(None));

/// The process-wide manager rooted at `<data-dir>/models/whisper` (Go's
/// `Default`).
pub fn default_manager() -> Arc<Manager> {
    let mut slot = DEFAULT_MANAGER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(m) = slot.as_ref() {
        return Arc::clone(m);
    }
    let dir = Path::new(&th_config::get_data_dir()).join("models").join("whisper");
    let m = Arc::new(Manager::new(dir, ""));
    *slot = Some(Arc::clone(&m));
    m
}

/// Replace the process-wide manager (Go's `SetDefault`).
pub fn set_default(m: Arc<Manager>) {
    *DEFAULT_MANAGER.lock().unwrap_or_else(|e| e.into_inner()) = Some(m);
}
