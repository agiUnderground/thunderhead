//! Port of `backend/internal/execution-engine/concept-space/v1/sentinel.go`.
//!
//! The background sentinel: captures frames at an adaptive interval, samples a
//! fixed grid per cell and reports entropy per screen square. High entropy
//! (something moving, appearing) speeds it up; a stable screen slows it down.
//! Focus watchers get denser reports on their own regions at their own
//! frequencies.

use crate::*;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use th_core::Frame;

/// The change statistics of one square of the screen between two sentinel
/// frames.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EntropyCell {
    pub index: i32,
    pub rect: Rect,
    /// Fraction of samples that changed.
    pub changed: f64,
    /// Changed above the spike threshold.
    pub spike: bool,
}

/// One sentinel pass: per-cell change statistics of the whole screen, not a
/// single number.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EntropyReport {
    pub at: DateTime<Utc>,
    #[serde(with = "duration_nanos")]
    pub interval: Duration,
    #[serde(with = "duration_nanos")]
    pub next: Duration,
    pub frame_id: i64,
    pub cells: Vec<EntropyCell>,
    pub mean: f64,
    pub max: f64,
    pub spikes: i32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub focus: String,
    pub pixels: i32,
    /// How much the color distribution of the samples moved since the previous
    /// frame (0 = same colors everywhere, 1 = every sample changed color
    /// class).
    pub color_shift: f64,
    /// The dominant colors of the frame among the samples, most common first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub colors: Vec<ColorShare>,
}

/// A named watcher on a screen region probed at its own frequency.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Focus {
    pub name: String,
    pub rect: Rect,
    #[serde(with = "duration_nanos")]
    pub interval: Duration,
    #[serde(skip)]
    pub last: DateTime<Utc>,
}

impl Focus {
    pub fn new(name: &str, rect: Rect, interval: Duration) -> Focus {
        Focus { name: name.to_string(), rect, interval, last: zero_time() }
    }
}

/// Tunes the sentinel.
#[derive(Clone, Debug)]
pub struct SentinelConfig {
    /// Initial interval.
    pub interval: Duration,
    /// Fastest probing while the screen changes.
    pub min_interval: Duration,
    /// Slowest probing while the screen is stable.
    pub max_interval: Duration,
    /// Screen squares.
    pub cols: i32,
    pub rows: i32,
    /// Changed fraction that counts as a spike.
    pub spike: f64,
}

impl Default for SentinelConfig {
    fn default() -> Self {
        default_sentinel_config()
    }
}

/// The default tuning (Go `DefaultSentinelConfig`).
pub fn default_sentinel_config() -> SentinelConfig {
    SentinelConfig {
        interval: Duration::from_millis(500),
        min_interval: Duration::from_millis(80),
        max_interval: Duration::from_millis(2500),
        cols: 12,
        rows: 8,
        spike: 0.08,
    }
}

/// A receiver of entropy reports (Go `func(EntropyReport)`).
pub type EntropySub = Arc<dyn Fn(EntropyReport) + Send + Sync>;

/// A frame capture for the sentinel (Go `func(ctx) (image.Image, error)`).
pub type SentinelCapture = Arc<dyn Fn(&Ctx) -> anyhow::Result<Arc<Frame>> + Send + Sync>;

#[derive(Default)]
struct SentinelInner {
    cancel: Option<Ctx>,
    interval: Duration,
    last_mem_log: DateTime<Utc>,
    last_err_log: DateTime<Utc>,
    /// Color distribution of the previous frame per focus.
    hist: HashMap<String, [f64; 64]>,
    min_interval: Duration,
    max_interval: Duration,
    cols: i32,
    rows: i32,
    spike: f64,
    prev: Option<Arc<Observation>>,
    seq: i64,
    focus: HashMap<String, Focus>,
    subs: HashMap<i32, EntropySub>,
    next_sub: i32,
    latest: Option<EntropyReport>,
    latest_obs: Option<Arc<Observation>>,
}

/// The background goroutine that continuously probes the screen.
pub struct Sentinel {
    space: Weak<Space>,
    capture: SentinelCapture,
    running: AtomicBool,
    done: Mutex<bool>,
    inner: Mutex<SentinelInner>,
}

impl Sentinel {
    fn lock(&self) -> std::sync::MutexGuard<'_, SentinelInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// Stops the sentinel's background thread (Go's `(*Sentinel).Stop`).
    pub fn stop(&self) {
        if !self.is_running() {
            return;
        }
        self.running.store(false, Ordering::SeqCst);
        let cancel = self.lock().cancel.take();
        if let Some(c) = cancel {
            c.cancel();
        }
        // Wait for the loop thread to finish.
        for _ in 0..400 {
            if *self.done.lock().unwrap_or_else(|e| e.into_inner()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        logf("sentinel stopped");
    }

    /// Returns the most recent entropy report (None when none).
    pub fn latest(&self) -> Option<EntropyReport> {
        self.lock().latest.clone()
    }

    /// Returns the most recent sentinel frame (None when none).
    pub fn frame(&self) -> Option<Arc<Observation>> {
        self.lock().latest_obs.clone()
    }

    /// Registers (or updates) a region watcher with its own frequency.
    pub fn add_focus(&self, name: &str, r: Rect, interval: Duration) {
        let mut inner = self.lock();
        let interval = if interval.is_zero() { inner.min_interval } else { interval };
        if let Some(f) = inner.focus.get_mut(name) {
            f.rect = r;
            f.interval = interval;
            return;
        }
        inner.focus.insert(name.to_string(), Focus::new(name, r, interval));
    }

    /// Drops a region watcher.
    pub fn remove_focus(&self, name: &str) {
        self.lock().focus.remove(name);
    }

    /// Lists the region watchers.
    pub fn foci(&self) -> Vec<Focus> {
        self.lock().focus.values().cloned().collect()
    }

    fn remove_sub(&self, id: i32) {
        self.lock().subs.remove(&id);
    }

    /// Performs one pass and returns the next interval.
    fn tick(&self, ctx: &Ctx) -> Duration {
        let interval = self.lock().interval;
        let img = match (self.capture)(ctx) {
            Ok(f) => f,
            Err(err) => {
                let now = Utc::now();
                let mut inner = self.lock();
                if (now - inner.last_err_log).num_milliseconds() > 5000 {
                    inner.last_err_log = now;
                    logf(format!("sentinel capture failed: {}", err));
                }
                return interval;
            }
        };
        let (obs, prev, foci, subs, cols, rows) = {
            let mut inner = self.lock();
            inner.seq += 1;
            let seq = inner.seq;
            let prev = inner.prev.clone();
            let obs = Arc::new(Observation::new(seq, Some(img), prev.clone()));
            inner.prev = Some(obs.clone());
            inner.latest_obs = Some(obs.clone());
            (obs, prev, inner.focus.values().cloned().collect::<Vec<_>>(), inner.subs.values().cloned().collect::<Vec<_>>(), inner.cols, inner.rows)
        };
        // Cells: a regular grid of samples per screen square.
        let mut report = self.report(&obs, prev.as_deref(), Rect::new(0, 0, obs.w, obs.h), cols, rows, "");
        report.interval = interval;
        report.at = obs.at;
        // Dynamic tuning: spikes speed probing up, stability slows it down.
        let mut next = interval;
        if report.spikes > 0 {
            next = Duration::from_secs_f64(interval.as_secs_f64() * 0.5);
        } else if report.max < self.lock().spike / 4.0 {
            next = Duration::from_secs_f64(interval.as_secs_f64() * 1.25);
        }
        {
            let inner = self.lock();
            next = clamp_dur(next, inner.min_interval, inner.max_interval);
        }
        report.next = next;
        // Focus watchers: denser reports on their regions when due.
        for f in foci {
            let due = Utc::now().signed_duration_since(f.last).to_std().map(|d| d >= f.interval).unwrap_or(true);
            if !due {
                continue;
            }
            {
                let mut inner = self.lock();
                if let Some(ff) = inner.focus.get_mut(&f.name) {
                    ff.last = Utc::now();
                }
            }
            let mut fr = self.report(&obs, prev.as_deref(), f.rect, 8, 6, &f.name);
            fr.interval = f.interval;
            fr.at = obs.at;
            fr.next = next;
            fr.frame_id = obs.id;
            report.pixels += fr.pixels;
            for sub in &subs {
                sub(fr.clone());
            }
        }
        {
            let mut inner = self.lock();
            inner.interval = next;
            inner.latest = Some(report.clone());
        }
        // The frame carries how much its colors moved, for whoever reuses it.
        obs.set_color_shift(report.color_shift);
        obs.set_colors(report.colors.clone());
        if (Utc::now() - self.lock().last_mem_log).num_milliseconds() > 10_000 {
            self.lock().last_mem_log = Utc::now();
            let frames = self.space.upgrade().map(|s| s.frames_kept()).unwrap_or(0);
            logf(format!("memory: {} frames kept", frames));
        }
        for sub in &subs {
            sub(report.clone());
        }
        next
    }

    /// Samples a grid of cells and compares each sample with the previous
    /// frame.
    fn report(&self, obs: &Observation, prev: Option<&Observation>, area: Rect, cols: i32, rows: i32, focus: &str) -> EntropyReport {
        let area = area.clamp(obs.w, obs.h);
        let mut rep = EntropyReport { frame_id: obs.id, focus: focus.to_string(), ..Default::default() };
        if area.area() == 0 {
            return rep;
        }
        let cw = area.w() / cols.max(1);
        let ch = area.h() / rows.max(1);
        if cw < 2 || ch < 2 {
            return rep;
        }
        let spike = if focus.is_empty() { self.lock().spike } else { self.lock().spike / 2.0 };
        for gy in 0..rows {
            for gx in 0..cols {
                let cell = Rect::new(area.x0 + gx * cw, area.y0 + gy * ch, area.x0 + (gx + 1) * cw, area.y0 + (gy + 1) * ch);
                let mut changed = 0i32;
                let mut n = 0i32;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let x = cell.x0 + (2 * sx + 1) * cell.w() / 8;
                        let y = cell.y0 + (2 * sy + 1) * cell.h() / 8;
                        let c = match obs.pix.get((y * obs.w + x) as usize) {
                            Some(c) => *c,
                            None => continue,
                        };
                        n += 1;
                        if let Some(p) = prev {
                            if p.w == obs.w && p.h == obs.h {
                                if let Some(pc) = p.pix.get((y * obs.w + x) as usize) {
                                    if dist(c, *pc) > 40 {
                                        changed += 1;
                                    }
                                }
                            }
                        }
                    }
                }
                let frac = changed as f64 / n.max(1) as f64;
                rep.pixels += n;
                rep.cells.push(EntropyCell { index: gy * cols + gx, rect: cell, changed: round_to(frac, 3), spike: frac >= spike });
                if frac > rep.max {
                    rep.max = frac;
                }
                if frac >= spike {
                    rep.spikes += 1;
                }
            }
        }
        rep.mean = round_to(mean_changed(&rep.cells), 4);
        // Color distribution of the same sparse samples (4 bits per channel):
        // compared with the previous frame's, it tells a change of tone from a
        // change of structure.
        let mut hist = [0.0f64; 64];
        let mut samples: Vec<Rgb> = Vec::with_capacity(256);
        let mut dominant: HashMap<(u8, u8, u8), i32> = HashMap::new();
        for gy in 0..rows {
            for gx in 0..cols {
                let cell = Rect::new(area.x0 + gx * cw, area.y0 + gy * ch, area.x0 + (gx + 1) * cw, area.y0 + (gy + 1) * ch);
                for sy in 0..2 {
                    for sx in 0..2 {
                        let x = (obs.w - 1).min(cell.x0 + (2 * sx + 1) * cell.w() / 4);
                        let y = (obs.h - 1).min(cell.y0 + (2 * sy + 1) * cell.h() / 4);
                        let c = match obs.pix.get((y * obs.w + x) as usize) {
                            Some(c) => *c,
                            None => continue,
                        };
                        // quantized to 4 levels per channel
                        hist[((c.r as usize) >> 6) * 16 + ((c.g as usize) >> 6) * 4 + ((c.b as usize) >> 6)] += 1.0;
                        samples.push(c);
                        let q = ((c.r >> 4) << 4, (c.g >> 4) << 4, (c.b >> 4) << 4);
                        *dominant.entry(q).or_insert(0) += 1;
                    }
                }
            }
        }
        let total = samples.len().max(1) as f64;
        for h in hist.iter_mut() {
            *h /= total;
        }
        let prev_hist = {
            let mut inner = self.lock();
            let prev_hist = inner.hist.insert(focus.to_string(), hist);
            prev_hist
        };
        if let Some(prev_hist) = prev_hist {
            let mut l1 = 0.0f64;
            for i in 0..64 {
                l1 += (hist[i] - prev_hist[i]).abs();
            }
            rep.color_shift = round_to(l1 / 2.0, 4);
        }
        let mut counts: Vec<((u8, u8, u8), i32)> = dominant.into_iter().collect();
        counts.sort_by(|a, b| b.1.cmp(&a.1));
        for (q, n) in counts.into_iter().take(5) {
            rep.colors.push(ColorShare {
                color: Rgb::new(q.0, q.1, q.2),
                share: round_to(n as f64 / total, 3),
                n: samples.len() as i32,
            });
        }
        rep
    }
}

/// The mean changed fraction of a report's cells.
pub fn mean_changed(cells: &[EntropyCell]) -> f64 {
    if cells.is_empty() {
        return 0.0;
    }
    let sum: f64 = cells.iter().map(|c| c.changed).sum();
    sum / cells.len() as f64
}

/// Clamps a duration to `[lo, hi]`.
pub fn clamp_dur(d: Duration, lo: Duration, hi: Duration) -> Duration {
    if d < lo {
        lo
    } else if d > hi {
        hi
    } else {
        d
    }
}

/// The number of sentinel samples that changed between two observations (a
/// difference above 40 per channel), Go's `sentinelDiff`.
pub fn sentinel_diff(a: &Observation, b: &Observation) -> i32 {
    if a.w != b.w || a.h != b.h {
        return 0;
    }
    let sa = a.sentinel();
    let sb = b.sentinel();
    let mut changed = 0;
    for i in 0..sa.len().min(sb.len()) {
        if dist(sa[i], sb[i]) > 40 {
            changed += 1;
        }
    }
    changed
}

impl Space {
    /// Starts continuous entropy probing (idempotent).
    pub fn start_sentinel(&self, capture: SentinelCapture, cfg: SentinelConfig) {
        if let Some(sent) = self.sentinel() {
            if sent.is_running() {
                return;
            }
        }
        let cfg = if cfg.min_interval.is_zero() { default_sentinel_config() } else { cfg };
        let weak = self.arc_opt().map(|a| Arc::downgrade(&a));
        let space = match weak {
            Some(w) => w,
            None => return,
        };
        let ctx = Ctx::background().with_cancel();
        let sent = Arc::new(Sentinel {
            space,
            capture,
            running: AtomicBool::new(true),
            done: Mutex::new(false),
            inner: Mutex::new(SentinelInner {
                cancel: Some(ctx.clone()),
                interval: cfg.interval,
                min_interval: cfg.min_interval,
                max_interval: cfg.max_interval,
                cols: cfg.cols,
                rows: cfg.rows,
                spike: cfg.spike,
                ..Default::default()
            }),
        });
        self.set_sentinel(Some(sent.clone()));
        let s2 = sent.clone();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            // loop: capture, sample every cell, report, adapt.
            let mut next = Duration::from_millis(0);
            loop {
                if ctx2.is_done() {
                    break;
                }
                if !next.is_zero() {
                    sleep_ctx(&ctx2, next);
                }
                if ctx2.is_done() {
                    break;
                }
                next = s2.tick(&ctx2);
            }
            *s2.done.lock().unwrap_or_else(|e| e.into_inner()) = true;
            let _ = &s2.space;
        });
        logf(format!(
            "sentinel started: interval {:?}..{:?}, grid {}x{}",
            cfg.min_interval, cfg.max_interval, cfg.cols, cfg.rows
        ));
    }

    /// Stops the background probing.
    pub fn stop_sentinel(&self) {
        let sent = self.sentinel();
        self.set_sentinel(None);
        if let Some(s) = sent {
            s.stop();
        }
    }

    /// Returns the latest whole-screen entropy report (None when the sentinel
    /// is off).
    pub fn entropy_report(&self) -> Option<EntropyReport> {
        self.sentinel()?.latest()
    }

    /// Registers a receiver of entropy reports.
    pub fn subscribe_entropy(&self, f: EntropySub) -> Box<dyn Fn() + Send + Sync> {
        match self.sentinel() {
            Some(sent) => {
                let weak = Arc::downgrade(&sent);
                let id = {
                    let mut inner = sent.lock();
                    inner.next_sub += 1;
                    let id = inner.next_sub;
                    inner.subs.insert(id, f);
                    id
                };
                Box::new(move || {
                    if let Some(s) = weak.upgrade() {
                        s.remove_sub(id);
                    }
                })
            }
            None => Box::new(|| {}),
        }
    }

    /// Returns the latest sentinel frame (None when the sentinel is off).
    pub fn sentinel_frame(&self) -> Option<Arc<Observation>> {
        self.sentinel()?.frame()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_values() {
        let c = default_sentinel_config();
        assert_eq!(c.interval, Duration::from_millis(500));
        assert_eq!(c.min_interval, Duration::from_millis(80));
        assert_eq!(c.max_interval, Duration::from_millis(2500));
        assert_eq!((c.cols, c.rows), (12, 8));
        assert!((c.spike - 0.08).abs() < 1e-12);
    }

    #[test]
    fn clamp_and_mean() {
        assert_eq!(clamp_dur(Duration::from_millis(1), Duration::from_millis(80), Duration::from_millis(2500)), Duration::from_millis(80));
        assert_eq!(clamp_dur(Duration::from_secs(9), Duration::from_millis(80), Duration::from_millis(2500)), Duration::from_millis(2500));
        assert_eq!(mean_changed(&[]), 0.0);
        let cells = vec![
            EntropyCell { changed: 0.5, ..Default::default() },
            EntropyCell { changed: 0.25, ..Default::default() },
        ];
        assert!((mean_changed(&cells) - 0.375).abs() < 1e-12);
    }
}
