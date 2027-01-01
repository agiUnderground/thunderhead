//! Port of `backend/internal/execution-engine/concept-space/v1/crashwatch.go`.
//!
//! Proactive crash watch: a crashed browser tab is restored when it is seen —
//! not only while a task is running. While the engine is idle a watcher looks
//! at the screen every few seconds and, while a browser window is open and its
//! crash page is there, clicks Restore This Tab the way a person would. A task
//! that is running does its own restoring; the watcher keeps out of its way.

use crate::*;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;

/// How often the idle watcher looks at the screen.
pub const CRASH_WATCH_PERIOD: Duration = Duration::from_secs(2);
/// No new look before this after a restore: the page is loading.
pub const CRASH_WATCH_COOLDOWN: Duration = Duration::from_secs(20);

type CaptureFn = Arc<dyn Fn(&Ctx) -> anyhow::Result<Arc<Frame>> + Send + Sync>;
type WindowsFn = Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync>;

struct WatchState {
    sample: Vec<Rgb>,
    restored: i32,
    cooldown_until: Option<Instant>,
}

/// The idle crash watcher a space starts (Go's `crashWatch`).
pub struct CrashWatch {
    cancel: Arc<std::sync::atomic::AtomicBool>,
    state: Mutex<WatchState>,
}

impl std::fmt::Debug for CrashWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CrashWatch").finish()
    }
}

static WATCH_LOCK: Mutex<()> = Mutex::new(());

impl CrashWatch {
    fn new() -> CrashWatch {
        CrashWatch {
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            state: Mutex::new(WatchState { sample: Vec::new(), restored: 0, cooldown_until: None }),
        }
    }

    /// Stops the watcher.
    pub fn stop(&self) {
        self.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// How many tabs the watcher restored.
    pub fn restored(&self) -> i32 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).restored
    }

    fn state(&self) -> std::sync::MutexGuard<'_, WatchState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the frame differs from the one last looked at (a coarse grid
    /// of samples, so a blinking cursor or a clock is not a change). The frame
    /// is remembered as the one looked at.
    fn changed(&self, img: &Frame) -> bool {
        let (pix, bw, bh) = to_rgb(img);
        if bw <= 0 || bh <= 0 {
            return false;
        }
        const COLS: i32 = 16;
        const ROWS: i32 = 8;
        let mut cur: Vec<Rgb> = Vec::with_capacity((COLS * ROWS) as usize);
        for gy in 0..ROWS {
            let y = (bh - 1).min((2 * gy + 1) * bh / (2 * ROWS));
            for gx in 0..COLS {
                let x = (bw - 1).min((2 * gx + 1) * bw / (2 * COLS));
                cur.push(pix.get((y * bw + x) as usize).copied().unwrap_or_default());
            }
        }
        let mut st = self.state();
        let mut same = st.sample.len() == cur.len();
        if same {
            let diff = cur.iter().zip(st.sample.iter()).filter(|(a, b)| dist(**a, **b) > 24).count();
            same = diff <= 2;
        }
        st.sample = cur;
        !same
    }
}

impl Space {
    /// Starts the idle crash watcher (idempotent). `capture` and `windows`
    /// are the session's screen and its window list; `actuator` clicks the
    /// restore button (Go's `Space.StartCrashWatch`).
    pub fn start_crash_watch(self: &Arc<Self>, capture: CaptureFn, windows: WindowsFn, actuator: Option<Arc<dyn Actuator>>) {
        let Some(actuator) = actuator else {
            return;
        };
        let _guard = WATCH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if self.crash_watch().is_some() {
            return;
        }
        let w = Arc::new(CrashWatch::new());
        self.set_crash_watch(Some(w.clone()));
        let s = self.clone();
        let cancel = w.cancel.clone();
        std::thread::spawn(move || {
            let mut next = Instant::now() + CRASH_WATCH_PERIOD;
            loop {
                if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let now = Instant::now();
                if now < next {
                    std::thread::sleep((next - now).min(Duration::from_millis(250)));
                    continue;
                }
                next = Instant::now() + CRASH_WATCH_PERIOD;
                let ctx = Ctx::background();
                tick(&w, &s, &capture, &windows, &actuator, &ctx);
            }
        });
    }

    /// Stops the idle crash watcher (Go's `Space.StopCrashWatch`).
    pub fn stop_crash_watch(&self) {
        let _guard = WATCH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(w) = self.crash_watch() {
            w.stop();
            self.set_crash_watch(None);
        }
    }

    /// Whether the window manager lists a browser window (not minimized):
    /// only a browser shows a tab crash page (Go's `browserWindowOpen`).
    pub fn browser_window_open(&self, win_json: &str) -> bool {
        if win_json.is_empty() {
            return false;
        }
        let g = self.graph();
        let mut names: Vec<String> = Vec::new();
        let mut add = |id: &str| {
            if let Some(c) = g.get(id) {
                for n in std::iter::once(&c.name).chain(c.aliases.iter()) {
                    let n = n.trim().to_lowercase();
                    if !n.is_empty() {
                        names.push(n);
                    }
                }
            }
        };
        add("desktop.web-browser");
        for e in g.in_("desktop.web-browser", REL_IS_A) {
            add(&e.from);
        }
        let obs = Observation::new_shared(0, None, None);
        obs.set_windows(win_json);
        for w in x11_windows_of(&obs) {
            if !w.app() || w.minimized {
                continue;
            }
            let hay = format!("{} {} {}", w.title, w.class, w.instance).to_lowercase();
            if names.iter().any(|n| hay.contains(n)) {
                return true;
            }
        }
        false
    }
}

/// Looks once for a crashed browser tab and restores it.
fn tick(
    w: &Arc<CrashWatch>,
    s: &Arc<Space>,
    capture: &CaptureFn,
    windows: &WindowsFn,
    actuator: &Arc<dyn Actuator>,
    ctx: &Ctx,
) {
    if ctx.is_done() || s.tasks_active() > 0 {
        return; // a task is running: it restores a crash page it meets itself
    }
    {
        let st = w.state();
        if let Some(until) = st.cooldown_until {
            if Instant::now() < until {
                return; // a tab was just restored: the page is loading
            }
        }
    }
    let win = windows(ctx).unwrap_or_default();
    if !win.is_empty() && !s.browser_window_open(&win) {
        return; // no browser window: there is no tab to crash
    }
    let Ok(img) = capture(ctx) else {
        return;
    };
    if !w.changed(&img) {
        return; // the screen is what was looked at last: nothing new to see
    }
    // A private observation: the watcher runs on its own goroutine, and a task
    // that starts meanwhile reads the latest frame of the shared ring.
    if s.tasks_active() > 0 {
        return;
    }
    let obs = s.new_private_observation(Some(img), &win);
    let prev = s.current_episode();
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        request: "restore crashed tab".to_string(),
        capture: Some(capture.clone()),
        windows: Some(windows.clone()),
        actuator: Some(actuator.clone()),
        ..Default::default()
    });
    let ok = r.recover_crashed_tab(ctx, Some(obs));
    s.set_current_episode(prev);
    if !ok {
        return;
    }
    // Give the browser time to load the page before looking again; the frame
    // remembered is dropped so the next look starts afresh.
    let mut st = w.state();
    st.restored += 1;
    st.cooldown_until = Some(Instant::now() + CRASH_WATCH_COOLDOWN);
    st.sample.clear();
    let _ = Utc::now();
}
