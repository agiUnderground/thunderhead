//! Engine benchmarks — the port of Go's `bench_test.go` and the revision
//! benchmarks of `revisions_test.go` (see `docs/BENCHMARKS.md`).
//!
//! The workloads are synthetic and deterministic (no X server, no clock, no
//! network), so numbers from the Go engine and this port — or from two builds
//! — are directly comparable: the same 1920x1080 screens drawn by the same
//! code, the same 30 prompts, the same revision workloads.
//!
//! ```sh
//! cargo bench -p th-engine                       # ~1 s per benchmark
//! TH_BENCH_TIME_MS=300 cargo bench -p th-engine  # quick run
//! TH_BENCH_OPS=3 cargo bench -p th-engine        # fixed op count per benchmark
//! ```
//!
//! One line is printed per benchmark: name, ns/op, ops/s.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use th_engine::test_support::{
    CaptureFn, FakeActuator, FakeReporter, WdActuator, WdDesktop, WdWin, draw_page_text_font, fill,
    new_synth_screen, open_test_space, still_capture, wide_page_font,
};
use th_engine::*;

/// The 30 representative requests of Go's `benchPrompts` (menus, windows,
/// workspace, calculator, browser page, tabs, terminal, files, follow-ups).
const BENCH_PROMPTS: [&str; 30] = [
    "open a calculator",
    "press 77832 on calc",
    "close right calc",
    "move calculators side by side",
    "move the left calculator window to the right side, where entropy is low",
    "open applications menu->settings",
    "open the applications menu",
    "select worksp 1",
    "open terminal and ping 9.9.9.9",
    "in terminal, list files but arrange them in table",
    "click on the button amd64",
    "press on the orange button amd64",
    "click on checksum link, sha512 one",
    "open the download page",
    "go to freebsd.org",
    "click on About",
    "click the first result",
    "open the first result",
    "close all tabs except the active one",
    "close previous three tabs",
    "open a new tab and go to wikipedia.org",
    "show me where you see freeBSD text on the screen",
    "unpack downloaded archive",
    "exit repl",
    "open neovim",
    "create new dir on desktop named foo",
    "change background color to orange",
    "what does the calculator show?",
    "which window is active?",
    "what is the date?",
];

// ---------------------------------------------------------------------------
// Timing loop (Go: `go test -bench . -benchtime …`)
// ---------------------------------------------------------------------------

fn bench_time_ms() -> u64 {
    std::env::var("TH_BENCH_TIME_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(1000)
}

fn bench_ops() -> Option<u64> {
    std::env::var("TH_BENCH_OPS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v > 0)
}

/// Runs `f` (one operation of `ops_per_iter` ops) and prints `ns/op` and
/// `ops/s`. The warm-up (reference glyph bank, memo tables, compiled regexes)
/// is done by the caller before the timer starts, exactly as Go's benchmarks
/// do before `b.ResetTimer()`.
fn bench<F: FnMut()>(name: &str, ops_per_iter: u64, mut f: F) {
    let budget = Duration::from_millis(bench_time_ms());
    let fixed = bench_ops();
    let mut iters: u64 = 0;
    let start = Instant::now();
    loop {
        f();
        iters += 1;
        if let Some(n) = fixed {
            if iters >= n {
                break;
            }
            continue;
        }
        if start.elapsed() >= budget {
            break;
        }
    }
    let elapsed = start.elapsed();
    let ops = iters * ops_per_iter;
    let ns_op = elapsed.as_nanos() as f64 / ops as f64;
    let ops_s = if ns_op > 0.0 { 1e9 / ns_op } else { 0.0 };
    println!(
        "{name:<28} {:>15.1} ns/op {:>13.2} ops/s  ({ops} ops, {:.3} s)",
        ns_op,
        ops_s,
        elapsed.as_secs_f64()
    );
}

fn host_info() -> String {
    let cpu = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split_once(':'))
                .map(|(_, v)| v.trim().to_string())
        })
        .unwrap_or_else(|| "unknown CPU".to_string());
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    format!("{cpu} ({cpus} logical CPUs)")
}

// ---------------------------------------------------------------------------
// Synthetic screens (Go: bench_test.go `benchDesktopScreen`,
// `benchBrowserPageScreen`, `benchBrowserWindowJSON`)
// ---------------------------------------------------------------------------

/// A 1920x1080 desktop: panel with the applications button, two windows with
/// title bars and window buttons, and a couple of desktop labels.
fn bench_desktop_screen() -> Frame {
    let mut img = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .with_window(Rect::new(160, 180, 900, 760))
        .with_window(Rect::new(1040, 260, 1500, 720))
        .img;
    if let Some(raw) = wide_page_font() {
        draw_page_text_font(&mut img, &raw, "Terminal - root@host: ~", 13.0, [30, 30, 30, 255], 200, 700);
        draw_page_text_font(&mut img, &raw, "calculator", 13.0, [30, 30, 30, 255], 1100, 650);
    }
    img
}

/// A maximised browser window: a page with a coloured navigation bar, a
/// heading, a row of three gold buttons and a three-column paragraph row.
fn bench_browser_page_screen() -> Frame {
    let mut img = new_synth_screen(1920, 1080).img;
    fill(&mut img, Rect::new(0, 0, 1920, 1080), [255, 255, 255, 255]);
    fill(&mut img, Rect::new(0, 27, 1920, 61), [211, 227, 253, 255]); // tab strip
    fill(&mut img, Rect::new(0, 61, 1920, 105), [240, 240, 240, 255]); // toolbar
    fill(&mut img, Rect::new(100, 70, 1400, 98), [255, 255, 255, 255]);
    fill(&mut img, Rect::new(0, 110, 1920, 142), [171, 43, 40, 255]); // nav bar
    let Some(raw) = wide_page_font() else {
        return img;
    };
    let small = 14.0;
    let big = 20.0;
    draw_page_text_font(&mut img, &raw, "The FreeBSD Project - Chromium", small, [40, 40, 40, 255], 72, 38);
    draw_page_text_font(&mut img, &raw, "freebsd.org", small, [40, 40, 40, 255], 150, 78);
    draw_page_text_font(&mut img, &raw, "Documentation", small, [255, 255, 255, 255], 300, 116);
    draw_page_text_font(&mut img, &raw, "Donate", small, [171, 43, 40, 255], 1462, 117);
    draw_page_text_font(&mut img, &raw, "Download FreeBSD 15.2", big, [34, 34, 34, 255], 830, 300);
    let gold = [250, 204, 46, 255];
    let red = [153, 0, 0, 255];
    let mut x = 480;
    for (text, w) in [("amd64", 62), ("aarch64", 74), ("other", 56)] {
        fill(&mut img, Rect::new(x, 420, x + w, 446), gold);
        draw_page_text_font(&mut img, &raw, text, small, red, x + 8, 424);
        x += w + 6;
    }
    let lines = [
        "FreeBSD is widely recognized",
        "for its network performance",
        "hypervisor support",
        "and stability at scale",
    ];
    for col in 0..3 {
        for (line, txt) in lines.iter().enumerate() {
            draw_page_text_font(
                &mut img,
                &raw,
                txt,
                small,
                [50, 50, 50, 255],
                300 + col * 540,
                520 + line as i32 * 24,
            );
        }
    }
    img
}

/// Go's `browserX11JSON`: one normal window of the window manager's list.
fn browser_x11_json(id: u32, title: &str, class: &str, active: bool, w: Rect) -> String {
    json!({
        "windows": [{
            "id": id,
            "title": title,
            "class": class,
            "instance": class,
            "type": "normal",
            "x": w.x0,
            "y": w.y0,
            "width": w.w(),
            "height": w.h(),
            "active": active,
            "state": [],
        }]
    })
    .to_string()
}

fn bench_browser_window_json() -> String {
    browser_x11_json(
        7,
        "The FreeBSD Project - Chromium",
        "Chromium-browser",
        true,
        Rect::new(0, 27, 1920, 1080),
    )
}

/// Go's `browserPageCtx`: a browser page shown in context (duckduckgo.com
/// search results, browser chrome on screen).
fn browser_page_ctx() -> ResolveContext {
    ResolveContext {
        site: "duckduckgo.com".to_string(),
        on_screen: Some(Arc::new(|id: &str| {
            matches!(
                id,
                "desktop.web-browser"
                    | "browser.tab"
                    | "browser.tab-bar"
                    | "browser.chrome"
                    | "web.page"
                    | "web.site"
                    | "browser.viewport"
            )
        })),
        ..Default::default()
    }
}

fn bench_open_space() -> Arc<Space> {
    open_test_space("1920x1080").expect("open space")
}

fn windows_fn(ws: String) -> Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> {
    Arc::new(move |_ctx: &Ctx| Ok(ws.clone()))
}

// ---------------------------------------------------------------------------
// Observation
// ---------------------------------------------------------------------------

/// One full observation (every prober and evaluator) of a 1920x1080 desktop
/// with two windows — Go's `BenchmarkObserveDesktop`.
fn bench_observe_desktop() {
    let s = bench_open_space();
    let img: Arc<Frame> = Arc::new(bench_desktop_screen());
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "bench".to_string(),
        request: "what is on the screen?".to_string(),
        reporter: Some(FakeReporter::new()),
        actuator: Some(FakeActuator::new()),
        no_sentinel: true,
        capture: Some(still_capture(img)),
        windows: Some(windows_fn(String::new())),
        ..Default::default()
    });
    let ctx = Ctx::background();
    let _ = r.observe(&ctx, true); // warm-up: reference glyph bank, caches
    bench("ObserveDesktop", 1, || {
        if r.observe(&ctx, true).is_none() {
            panic!("no observation");
        }
    });
}

/// One full observation of a maximised 1920x1080 browser page (page text
/// prober + browser chrome + everything else) — Go's `BenchmarkObserveBrowserPage`.
fn bench_observe_browser_page() {
    let s = bench_open_space();
    let img: Arc<Frame> = Arc::new(bench_browser_page_screen());
    let win = bench_browser_window_json();
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "bench".to_string(),
        request: "show me where you see FreeBSD text".to_string(),
        reporter: Some(FakeReporter::new()),
        actuator: Some(FakeActuator::new()),
        no_sentinel: true,
        capture: Some(still_capture(img)),
        windows: Some(windows_fn(win)),
        ..Default::default()
    });
    let ctx = Ctx::background();
    let _ = r.observe(&ctx, true); // warm-up: reference glyph bank, caches
    bench("ObserveBrowserPage", 1, || {
        if r.observe(&ctx, true).is_none() {
            panic!("no observation");
        }
    });
}

/// The page text prober alone on the wide page (rows, bars, buttons, links)
/// — Go's `BenchmarkPageTextProber`.
fn bench_page_text_prober() {
    let s = bench_open_space();
    let img = bench_browser_page_screen();
    let page = Rect::new(0, 105, 1920, 1080);
    let ctx = Ctx::background();
    {
        // warm-up (glyph bank, caches)
        let obs = s.new_observation(Some(Arc::new(img.clone())), "", Point::default(), false, Duration::ZERO);
        let px = Pixels::new(obs.clone(), "pixel.page-text");
        let scope = Scope { space: Some(s.clone()), rect: page, concept_id: "web.page.button".to_string(), ..Default::default() };
        let _ = PageTextProber.probe(&ctx, &obs, &px, &scope);
    }
    bench("PageTextProber", 1, || {
        let obs = s.new_observation(Some(Arc::new(img.clone())), "", Point::default(), false, Duration::ZERO);
        let px = Pixels::new(obs.clone(), "pixel.page-text");
        let scope = Scope { space: Some(s.clone()), rect: page, concept_id: "web.page.button".to_string(), ..Default::default() };
        if let Err(e) = PageTextProber.probe(&ctx, &obs, &px, &scope) {
            panic!("page text prober: {e}");
        }
    });
}

/// The letter reader on one rendered line of text — Go's `BenchmarkReadLine`.
fn bench_read_line() {
    let s = bench_open_space();
    let img = bench_browser_page_screen();
    let obs = s.new_observation(Some(Arc::new(img)), "", Point::default(), false, Duration::ZERO);
    let px = Pixels::new(obs.clone(), "pixel.letters");
    let vocab = s.words();
    let line = Rect::new(826, 302, 1130, 334);
    let _ = read_line_text(&px, line, Some(vocab.as_ref())); // warm-up: reference glyph bank, caches
    bench("ReadLine", 1, || {
        let text = read_line_text(&px, line, Some(vocab.as_ref()));
        if text.trim().is_empty() {
            panic!("the line read as empty");
        }
    });
}

/// Entropy sampling over a full 1920x1080 frame — Go's `BenchmarkRegionEntropy`.
fn bench_region_entropy() {
    let s = bench_open_space();
    let obs = s.new_observation(Some(Arc::new(bench_desktop_screen())), "", Point::default(), false, Duration::ZERO);
    let full = Rect::new(0, 0, 1920, 1080);
    bench("RegionEntropy", 1, || {
        std::hint::black_box(region_entropy(&obs, full, 8));
    });
}

/// Request → concept/action/params resolution for the 30 prompts — Go's
/// `BenchmarkResolveLocal`.
fn bench_resolve_local() {
    let s = bench_open_space();
    let rc = browser_page_ctx();
    for p in BENCH_PROMPTS {
        let _ = resolve_local_ctx(s.graph(), p, &rc); // warm-up: compiled patterns, fuzzy caches
    }
    let resolved = BENCH_PROMPTS.iter().filter(|p| resolve_local_ctx(s.graph(), p, &rc).is_some()).count();
    eprintln!("ResolveLocal sanity: {resolved}/{} prompts resolved", BENCH_PROMPTS.len());
    bench("ResolveLocal", BENCH_PROMPTS.len() as u64, || {
        for p in BENCH_PROMPTS {
            std::hint::black_box(resolve_local_ctx(s.graph(), p, &rc));
        }
    });
}

/// Semantic frame parsing of the same 30 prompts — Go's `BenchmarkParseSemantics`.
fn bench_parse_semantics() {
    let s = bench_open_space();
    for p in BENCH_PROMPTS {
        let _ = parse_semantics(s.graph(), p); // warm-up
    }
    bench("ParseSemantics", BENCH_PROMPTS.len() as u64, || {
        for p in BENCH_PROMPTS {
            std::hint::black_box(parse_semantics(s.graph(), p));
        }
    });
}

/// One whole task end to end against the fake desktop ("close the
/// calculator" with a terminal and a calculator on screen), including the
/// fake desktop's own screen painting — Go's `BenchmarkRunCloseWindowTask`.
fn bench_run_close_window_task() {
    let s = bench_open_space();
    let ctx = Ctx::background();
    let run_once = |s: &Arc<Space>| {
        let d = WdDesktop::new();
        d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
        d.add(WdWin {
            id: 301,
            title: "Terminal - root@host: ~".to_string(),
            class: "Xfce4-terminal".to_string(),
            instance: "xfce4-terminal".to_string(),
            rect: Rect::new(100, 100, 900, 700),
            ..Default::default()
        });
        d.add(WdWin {
            id: 302,
            title: "calculator".to_string(),
            class: "Galculator".to_string(),
            instance: "galculator".to_string(),
            rect: Rect::new(1000, 300, 1350, 700),
            active: true,
            ..Default::default()
        });
        let act = WdActuator::new(d.clone());
        let cap: CaptureFn = {
            let d = d.clone();
            Arc::new(move |_ctx: &Ctx| Ok(d.screen()))
        };
        let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> = {
            let d = d.clone();
            Arc::new(move |_ctx: &Ctx| Ok(d.windows_json()))
        };
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "bench-close".to_string(),
            request: "close the calculator".to_string(),
            reporter: Some(FakeReporter::new()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(cap),
            windows: Some(wins),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(2),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(60),
            ..Default::default()
        });
        let _ = r.run(&ctx);
    };
    run_once(&s); // warm-up
    bench("RunCloseWindowTask", 1, || run_once(&s));
}

// ---------------------------------------------------------------------------
// Revision ledger (Go: revisions_test.go benchmarks)
// ---------------------------------------------------------------------------

fn revision_fact(entity: &str, old: i64, new: i64) -> Revision {
    Revision {
        scope: REV_SCOPE_FACT.to_string(),
        entity: entity.to_string(),
        kind: REV_VALUE.to_string(),
        changes: vec![Change {
            field: "value".to_string(),
            old: Some(json!(old)),
            new: Some(json!(new)),
        }],
        ..Default::default()
    }
}

fn bench_revisions() {
    // BenchmarkRevisionRecord
    {
        let log = RevisionLog::new();
        log.set_limits(96, 4096);
        let mut i = 0i64;
        bench("RevisionRecord", 1, || {
            log.record(revision_fact("bench", i, i + 1));
            i += 1;
        });
    }
    // BenchmarkRevisionRecordDedupe
    {
        let log = RevisionLog::new();
        let rev = revision_fact("bench", 1, 2);
        log.record(rev.clone());
        bench("RevisionRecordDedupe", 1, || {
            log.record(rev.clone());
        });
    }
    // BenchmarkConceptAttributeRevision
    {
        let s = open(":memory:", "1920x1080").expect("space");
        let meta = RevisionMeta {
            cause: "learned".to_string(),
            source: "website".to_string(),
            confidence: 0.9,
            ..Default::default()
        };
        let mut i = 0u64;
        bench("ConceptAttributeRevision", 1, || {
            let v = format!("1.{}", i % 1000);
            if let Err(e) = s.set_concept_attribute("app.firefox", "latestVersion", Some(json!(v)), &meta) {
                panic!("setConceptAttribute: {e}");
            }
            i += 1;
        });
    }
    // BenchmarkFactSetUnchanged
    {
        let s = open(":memory:", "1920x1080").expect("space");
        let value = json!({"x0": 10, "y0": 10, "x1": 500, "y1": 400});
        s.memory().set_fact("focused.rect", "window", value.clone(), 0.9, "action", Duration::ZERO);
        bench("FactSetUnchanged", 1, || {
            s.memory().set_fact("focused.rect", "window", value.clone(), 0.9, "action", Duration::ZERO);
        });
    }
    // BenchmarkRevisionStateAtVersion
    {
        let log = RevisionLog::new();
        let mut snap: HashMap<String, serde_json::Value> = HashMap::new();
        snap.insert("name".to_string(), json!("C"));
        snap.insert("attributes.x".to_string(), json!(0));
        log.ensure_snapshot(REV_SCOPE_CONCEPT, "c", &snap, "");
        for i in 1..=50 {
            log.record(Revision {
                scope: REV_SCOPE_CONCEPT.to_string(),
                entity: "c".to_string(),
                kind: REV_ATTRIBUTE.to_string(),
                changes: vec![Change {
                    field: "attributes.x".to_string(),
                    old: Some(json!(i - 1)),
                    new: Some(json!(i)),
                }],
                ..Default::default()
            });
        }
        let mut i = 0i64;
        bench("RevisionStateAtVersion", 1, || {
            let v = 1 + (i % 50);
            if log.state_at_version(REV_SCOPE_CONCEPT, "c", v).is_none() {
                panic!("missing state at version {v}");
            }
            i += 1;
        });
    }
    // BenchmarkRevisionSearch
    {
        let log = RevisionLog::new();
        for i in 0..500i64 {
            log.record(revision_fact(&format!("k{}", i % 20), i, i + 1));
        }
        let q = RevisionQuery {
            scope: REV_SCOPE_FACT.to_string(),
            entity: "k3".to_string(),
            desc: true,
            limit: 10,
            ..Default::default()
        };
        bench("RevisionSearch", 1, || {
            if log.search(&q).is_empty() {
                panic!("no results");
            }
        });
    }
}

fn main() {
    println!("th-engine benchmarks — {}", host_info());
    println!(
        "budget: {} ms per benchmark{}",
        bench_time_ms(),
        match bench_ops() {
            Some(n) => format!(" (fixed {n} ops)"),
            None => String::new(),
        }
    );
    println!("{:<28} {:>20} {:>19}", "benchmark", "ns/op", "ops/s");

    bench_observe_desktop();
    bench_observe_browser_page();
    bench_page_text_prober();
    bench_read_line();
    bench_region_entropy();
    bench_resolve_local();
    bench_parse_semantics();
    bench_run_close_window_task();
    bench_revisions();
}
