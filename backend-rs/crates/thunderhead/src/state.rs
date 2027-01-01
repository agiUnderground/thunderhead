//! Process-wide server state: the WebSocket hub, the whisper manager hook and
//! the docker-controller client hook.

use std::sync::{Arc, LazyLock, Mutex, RwLock};

use th_whisper::Manager as WhisperManager;

use crate::disposable::DisposableClient;
use crate::websocket::WsHub;

/// The state shared by every HTTP handler.
pub struct AppState {
    /// The WebSocket hub (installed as `th_task`'s broadcaster).
    pub hub: Arc<WsHub>,
    whisper: RwLock<Option<Arc<WhisperManager>>>,
    disposable: RwLock<Arc<DisposableClient>>,
}

impl AppState {
    /// Build the state, install the hub as the task broadcaster and use the
    /// process-wide whisper manager and the environment-configured disposable
    /// client.
    pub fn new() -> Arc<AppState> {
        let hub = WsHub::new();
        if let Some(previous) = previous_hub() {
            let _ = previous;
        }
        th_task::set_broadcaster(Some(Arc::clone(&hub) as Arc<dyn th_task::Broadcaster>));
        let state = Arc::new(AppState {
            hub,
            whisper: RwLock::new(None),
            disposable: RwLock::new(Arc::new(DisposableClient::from_env())),
        });
        store_hub(Arc::clone(&state));
        state
    }

    /// Replace the whisper manager used by the voice endpoints (Go's
    /// `SetWhisperManager`; used by tests).
    ///
    /// The manager is also kept in a process-wide slot: a whisper manager owns
    /// a blocking HTTP client (with its own runtime) that must outlive any
    /// async task — dropping it inside a tokio runtime would panic.
    pub fn set_whisper_manager(&self, manager: Arc<WhisperManager>) {
        KEEP_WHISPER.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::clone(&manager));
        *self.whisper.write().unwrap_or_else(|e| e.into_inner()) = Some(manager);
    }

    /// The whisper manager (`whisper.Default` unless replaced).
    pub fn whisper_manager(&self) -> Arc<WhisperManager> {
        if let Some(m) = self.whisper.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
            return Arc::clone(m);
        }
        th_whisper::default_manager()
    }

    /// Override the docker-controller client (Go's `SetDisposableClient`).
    pub fn set_disposable_client(&self, client: DisposableClient) {
        *self.disposable.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(client);
    }

    /// The docker-controller client.
    pub fn disposable(&self) -> Arc<DisposableClient> {
        Arc::clone(&self.disposable.read().unwrap_or_else(|e| e.into_inner()))
    }
}

impl Default for AppState {
    fn default() -> Self {
        // `new` returns Arc; this is only for completeness.
        AppState {
            hub: WsHub::new(),
            whisper: RwLock::new(None),
            disposable: RwLock::new(Arc::new(DisposableClient::from_env())),
        }
    }
}

/// The most recently created state, so a test or the binary can reach it
/// without plumbing (mirrors Go's process-wide hooks).
static LAST_STATE: LazyLock<RwLock<Option<Arc<AppState>>>> = LazyLock::new(|| RwLock::new(None));

/// Managers installed through [`AppState::set_whisper_manager`], kept alive
/// for the process lifetime (their blocking HTTP clients must not be dropped
/// inside an async runtime).
static KEEP_WHISPER: LazyLock<Mutex<Vec<Arc<WhisperManager>>>> =
    LazyLock::new(|| Mutex::new(Vec::new()));

fn store_hub(state: Arc<AppState>) {
    *LAST_STATE.write().unwrap_or_else(|e| e.into_inner()) = Some(state);
}

fn previous_hub() -> Option<Arc<AppState>> {
    LAST_STATE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The last [`AppState`] created by [`AppState::new`].
pub fn last_state() -> Option<Arc<AppState>> {
    previous_hub()
}
