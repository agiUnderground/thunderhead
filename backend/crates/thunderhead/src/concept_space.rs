//! The concept-space inspection endpoints (port of
//! `backend/internal/http/concept_space.go`).
//!
//! Every endpoint is ported: the handlers read from the process-wide concept
//! space (`th_engine::default`) — the revision ledger, the entropy survey, the
//! observation ring and the X11 snapshot, the graph views, the live
//! observation runner, teaching and the debug/step state.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{OriginalUri, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use th_core::{Ctx, Point, Rect};
use th_engine::{
    Runner, RunnerDeps, Space, default_sentinel_config, host_capture, host_cursor, host_windows,
};

use crate::respond::{json_ok, parse_json, raw_json, text_error, write_json_error};
use crate::state::AppState;
use crate::websocket::parse_query;

/// The process-wide concept space, or the 500 response.
fn concept_space() -> Result<Arc<Space>, Response> {
    th_engine::default().map_err(|e| {
        write_json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("concept space unavailable: {e}"),
        )
    })
}

/// Parse a query time: RFC 3339 (with nanoseconds) or a unix timestamp,
/// falling back to the Go zero time (the `parseTime` helper).
fn parse_time(v: &str) -> DateTime<Utc> {
    let v = v.trim();
    if v.is_empty() {
        return th_engine::zero_time();
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(v) {
        return t.with_timezone(&Utc);
    }
    if let Ok(n) = v.parse::<i64>()
        && let Some(t) = DateTime::<Utc>::from_timestamp(n, 0)
    {
        return t;
    }
    th_engine::zero_time()
}

/// `GET /concept-space/state`: the snapshot, recent episodes and the catalog
/// summary.
pub async fn concept_space_state_handler(method: Method) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    blocking_space(state_body).await
}

/// The JSON shape of `GET /concept-space/state`.
///
/// The snapshot and the episode history are serialised straight from the
/// engine's own structures (borrowed, not converted into a `serde_json::Value`
/// tree first): the response is several megabytes, and the intermediate
/// `Value` tree of the whole body cost roughly ten times the wire size in
/// peak memory on every poll of the endpoint.
#[derive(serde::Serialize)]
struct StateBody<'a> {
    snapshot: &'a th_engine::Snapshot,
    episodes: &'a [th_engine::EpisodeRecord],
    probers: &'a [Value],
    #[serde(rename = "conceptCount")]
    concept_count: usize,
    revisions: &'a th_engine::RevisionStats,
    memory: StateMemory,
}

/// The `memory` block of `/concept-space/state`.
#[derive(serde::Serialize)]
struct StateMemory {
    #[serde(rename = "heapAllocMB")]
    heap_alloc_mb: u64,
    #[serde(rename = "heapSysMB")]
    heap_sys_mb: u64,
    #[serde(rename = "sysMB")]
    sys_mb: u64,
    objects: u64,
    goroutines: u64,
    #[serde(rename = "framesKept")]
    frames_kept: usize,
}

/// Builds the `GET /concept-space/state` response (runs on the blocking pool).
fn state_body() -> Response {
    let s = match concept_space() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
s.touch_debug();
    // Only the newest 30 are cloned and sent (episodes carry their detail JSON).
    let episodes = s.episodes_limited(30);
    let episodes = &episodes[..];
    // Go marshals `s.Registry().List()` — a `[]Prober` of empty structs — so
    // every element is `{}`; the prober details live in the snapshot.
    let probers: Vec<Value> = vec![json!({}); s.registry().list().len()];
    let mem = process_memory();
    let snapshot = s.snapshot(None);
    let revisions = s.revisions().stats();
    let body = StateBody {
        snapshot: &snapshot,
        episodes,
        probers: &probers,
        concept_count: s.graph().concept_count(),
        revisions: &revisions,
        memory: StateMemory {
            heap_alloc_mb: mem.heap_alloc_mb,
            heap_sys_mb: mem.heap_sys_mb,
            sys_mb: mem.sys_mb,
            objects: mem.objects,
            goroutines: mem.threads,
            frames_kept: s.frames_kept(),
        },
    };
    json_ok(&body)
}

/// Process-level figures for the `/concept-space/state` memory block (Go's
/// `runtime.MemStats` / `runtime.NumGoroutine()`). Rust has no GC heap stats,
/// so the resident/virtual sizes of the process stand in for the heap
/// figures and the live thread count for the goroutine count.
struct ProcessMemory {
    heap_alloc_mb: u64,
    heap_sys_mb: u64,
    sys_mb: u64,
    objects: u64,
    threads: u64,
}

fn process_memory() -> ProcessMemory {
    let mut out = ProcessMemory {
        heap_alloc_mb: 0,
        heap_sys_mb: 0,
        sys_mb: 0,
        objects: 0,
        threads: 0,
    };
    // /proc/self/statm: size resident shared text lib data dt (pages).
    if let Ok(text) = std::fs::read_to_string("/proc/self/statm") {
        let mut fields = text.split_whitespace();
        let page = 4096u64;
        if let Some(size) = fields.next().and_then(|v| v.parse::<u64>().ok()) {
            out.heap_sys_mb = size * page / 1048576;
            out.sys_mb = out.heap_sys_mb;
        }
        if let Some(resident) = fields.next().and_then(|v| v.parse::<u64>().ok()) {
            out.heap_alloc_mb = resident * page / 1048576;
        }
    }
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(v) = line.strip_prefix("Threads:") {
                out.threads = v.trim().parse().unwrap_or(0);
            }
        }
    }
    out
}

/// Runs a concept-space handler body on tokio's blocking pool, carrying the
/// calling thread's concept space over to the blocking thread: the engine's
/// thread-local space (`th_engine::with_thread_space`, which the tests use to
/// isolate themselves) would otherwise be lost when the work moves threads.
/// The space is resolved on this thread first (the same call the handlers used
/// to make), so the first-request open of the process-wide space stays where
/// it was.
async fn blocking_space<F>(f: F) -> Response
where
    F: FnOnce() -> Response + Send + 'static,
{
    let space = th_engine::default();
    crate::respond::blocking(move || match &space {
        Ok(s) => th_engine::with_thread_space(s, f),
        Err(_) => f(),
    })
    .await
}

/// `GET /concept-space/goroutines`: a dump of every thread, for finding leaks
/// (Go: `runtime.Stack(buf, true)` of every goroutine; Rust: every OS thread
/// plus the request thread's stack).
pub async fn concept_space_goroutines_handler() -> Response {
    blocking_space(move || {
        let mut resp = crate::threads::dump().into_bytes().into_response();
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; charset=utf-8"),
        );
        resp
    }).await
}

/// Encodes an RGBA frame as JPEG at the given quality (Go's
/// `jpeg.Encode(&buf, img, &jpeg.Options{Quality: 70})`).
fn encode_jpeg(frame: &th_core::Frame, quality: u8) -> anyhow::Result<Vec<u8>> {
    th_video::encode_jpeg_frame(frame, quality)
        .ok_or_else(|| anyhow::anyhow!("jpeg encode failed"))
}

/// `?crop=x0,y0,x1,y1[&scale=N]`: a region of the frame as PNG, enlarged
/// (nearest neighbour) — the close look at what the detectors drew. `None`
/// when the crop is unparsable, empty or the data does not decode (the caller
/// then answers the plain JPEG, as Go does).
fn crop_png(data: &[u8], crop: &str, scale_in: i64) -> Option<Response> {
    let nums: Vec<i32> = crop
        .split(',')
        .map(|p| p.trim().parse::<i32>().ok())
        .collect::<Option<Vec<_>>>()?;
    if nums.len() != 4 {
        return None;
    }
    let img = image::load_from_memory(data).ok()?;
    let w = img.width() as i32;
    let h = img.height() as i32;
    let x0 = nums[0].max(0).min(w);
    let y0 = nums[1].max(0).min(h);
    let x1 = nums[2].max(0).min(w);
    let y1 = nums[3].max(0).min(h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let scale = if scale_in > 1 && scale_in <= 8 { scale_in as u32 } else { 1 };
    let cr = image::imageops::crop_imm(&img, x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32)
        .to_image();
    let scaled = if scale > 1 {
        image::imageops::resize(
            &cr,
            cr.width() * scale,
            cr.height() * scale,
            image::imageops::FilterType::Nearest,
        )
    } else {
        cr
    };
    let mut buf = Vec::new();
    let mut cur = std::io::Cursor::new(&mut buf);
    image::DynamicImage::ImageRgba8(scaled)
        .write_to(&mut cur, image::ImageFormat::Png)
        .ok()?;
    let mut resp = buf.into_response();
    resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Some(resp)
}

fn header_u32(name: &'static str, v: impl ToString) -> (header::HeaderName, HeaderValue) {
    (
        header::HeaderName::from_static(name),
        HeaderValue::from_str(&v.to_string()).unwrap_or(HeaderValue::from_static("0")),
    )
}

/// `GET /concept-space/frame?id=N`: a JPEG of an observation (the latest frame
/// when `id` is omitted). `?overlay=1` draws what the engine sees, `?live=1`
/// keeps a fresh capture flowing, `?crop=x0,y0,x1,y1[&scale=N]` returns an
/// enlarged PNG of a region.
pub async fn concept_space_frame_handler(
    State(_app): State<Arc<AppState>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
) -> Response {
    blocking_space(move || {
        if method != Method::GET {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        let q = parse_query(uri.query().unwrap_or(""));
        let live = q.get("live").map(String::as_str) == Some("1");
        let overlay = q.get("overlay").map(String::as_str) == Some("1");
        let pixels = q.get("pixels").map(String::as_str) == Some("1");
        let q_num = |k: &str| q.get(k).and_then(|v| v.parse::<i64>().ok());
        if live {
            let mut max_age = Duration::from_millis(500);
            if let Some(v) = q_num("maxAge")
                && v >= 60
            {
                max_age = Duration::from_millis(v as u64);
            }
            s.refresh_observation_async(max_age);
        }
        let mut obs = s.latest_frame();
        if let Some(id) = q.get("id")
            && let Ok(n) = id.parse::<i64>()
            && let Some(f) = s.frame(n)
        {
            obs = Some(f);
        }
        // The live engine view has a frame even before the first observation has
        // landed (the fresh capture alone, no overlays yet).
        if obs.is_none() && !(live && overlay) {
            return write_json_error(StatusCode::NOT_FOUND, "no observation yet");
        }
        let data: Result<Vec<u8>, String> = if overlay && live {
            s.live_overlay_image(pixels)
                .and_then(|img| encode_jpeg(&img, 70))
                .map_err(|e| e.to_string())
        } else if overlay {
            s.overlay(pixels).map_err(|e| e.to_string())
        } else {
            match &obs {
                Some(o) => o.thumbnail(960).map_err(|e| e.to_string()),
                None => Err("no observation yet".to_string()),
            }
        };
        let data = match data {
            Ok(d) => d,
            Err(e) => return write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e),
        };
        if let Some(crop) = q.get("crop")
            && let Some(resp) = crop_png(&data, crop, q_num("scale").unwrap_or(1))
        {
            return resp;
        }
        let mut resp = data.into_response();
        resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
        resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        if let Some(o) = &obs {
            let (k, v) = header_u32("x-frame-id", o.id);
            resp.headers_mut().insert(k, v);
            let (k, v) = header_u32("x-frame-width", o.w);
            resp.headers_mut().insert(k, v);
            let (k, v) = header_u32("x-frame-height", o.h);
            resp.headers_mut().insert(k, v);
        }
        resp
    }).await
}

/// `GET /concept-space/graph?concept=ID&depth=N`: the concept neighborhood
/// with effective probabilities, plus the concept's full state when `detail`
/// is requested (Go's `ConceptSpaceGraphHandler`).
pub async fn concept_space_graph_handler(
    method: Method,
    OriginalUri(uri): OriginalUri,
) -> Response {
    blocking_space(move || {
        if method != Method::GET {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        let q = parse_query(uri.query().unwrap_or(""));
        if q.get("all").map(String::as_str) == Some("1") {
            return json_ok(&s.all_view());
        }
        let concept = q.get("concept").map(String::as_str).unwrap_or("");
        let depth = q
            .get("depth")
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|d| *d > 0 && *d <= 4)
            .unwrap_or(2);
        let graph = s.graph_view(concept, depth);
        let root = graph
            .get("root")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let mut resp = serde_json::Map::new();
        resp.insert("graph".to_string(), graph);
        if let Some(detail) = s.concept_detail(&root) {
            if let Ok(v) = serde_json::to_value(&detail) {
                resp.insert("detail".to_string(), v);
            }
        }
        json_ok(&Value::Object(resp))
    }).await
}

/// `POST /concept-space/observe[?concept=ID]`: one full observation of the
/// live screen (salient concepts plus the optional concept), without acting.
pub async fn concept_space_observe_handler(
    State(_app): State<Arc<AppState>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
) -> Response {
    blocking_space(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        let q = parse_query(uri.query().unwrap_or(""));
        let concept = q.get("concept").map(String::as_str).unwrap_or("");
        s.start_sentinel(Arc::new(host_capture), default_sentinel_config());
        let mut rn = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            capture: Some(Arc::new(host_capture)),
            cursor: Some(Arc::new(host_cursor)),
            windows: Some(Arc::new(host_windows)),
            ..Default::default()
        });
        let ctx = Ctx::background().with_timeout(Duration::from_secs(20));
        match rn.observe_once(&ctx, concept) {
            Ok(()) => json_ok(&serde_json::to_value(s.snapshot(None)).unwrap_or(Value::Null)),
            Err(e) => write_json_error(StatusCode::BAD_GATEWAY, &e.to_string()),
        }
    }).await
}

/// `POST /concept-space/teach`: stores the pixel pattern of a rectangle of the
/// latest observation as a concept's example ("this icon is the file
/// manager"): `{"concept":"desktop.file-manager","rect":{"x0":920,...}}`.
pub async fn concept_space_teach_handler(method: Method, body: Bytes) -> Response {
    blocking_space(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        #[derive(serde::Deserialize, Default)]
        struct RectReq {
            #[serde(default)]
            x0: i32,
            #[serde(default)]
            y0: i32,
            #[serde(default)]
            x1: i32,
            #[serde(default)]
            y1: i32,
        }
        #[derive(serde::Deserialize, Default)]
        struct Req {
            #[serde(default)]
            concept: String,
            #[serde(default)]
            rect: RectReq,
        }
        let Some(req) = parse_json::<Req>(&body) else {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        };
        if req.concept.is_empty() || req.rect.x1 <= req.rect.x0 || req.rect.y1 <= req.rect.y0 {
            return write_json_error(
                StatusCode::BAD_REQUEST,
                "concept and a non-empty rect are required",
            );
        }
        let obs = match s.latest_frame() {
            Some(o) => o,
            None => {
                let ctx = Ctx::background().with_timeout(Duration::from_secs(10));
                let img = match host_capture(&ctx) {
                    Ok(img) => img,
                    Err(e) => return write_json_error(StatusCode::BAD_GATEWAY, &e.to_string()),
                };
                s.new_observation(Some(img), "", Point::new(0, 0), false, Duration::ZERO)
            }
        };
        let rect = Rect::new(req.rect.x0, req.rect.y0, req.rect.x1, req.rect.y1);
        if let Err(e) = s.teach_frame(&req.concept, &obs, rect) {
            return write_json_error(StatusCode::BAD_REQUEST, &e.to_string());
        }
        if let Err(e) = s.flush() {
            return write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
        }
        json_ok(&json!({
            "result": "taught",
            "concept": req.concept,
            "patterns": s.count_prototypes(&req.concept),
        }))
    }).await
}

/// `POST /concept-space/teach/import`: learn from the labeled examples in the
/// samples directory.
pub async fn concept_space_teach_import_handler(method: Method) -> Response {
    blocking_space(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        let dir = s.samples_dir();
        if dir.is_empty() {
            return write_json_error(StatusCode::CONFLICT, "no samples directory configured");
        }
        match s.import_samples(&dir) {
            Ok(n) => {
                let _ = s.flush();
                json_ok(&json!({ "result": "imported", "patterns": n, "dir": dir }))
            }
            Err(e) => write_json_error(StatusCode::BAD_REQUEST, &e.to_string()),
        }
    }).await
}

/// `GET /concept-space/debug`: the tunables, the step state, and what every
/// prober did on the latest frame and where.
pub async fn concept_space_debug_handler(method: Method) -> Response {
    blocking_space(move || {
        if method != Method::GET {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        json_ok(&serde_json::to_value(s.debug()).unwrap_or(Value::Null))
    }).await
}

/// `POST /concept-space/debug/tunables`: applies and persists the tunables.
pub async fn concept_space_debug_tunables_handler(method: Method, body: Bytes) -> Response {
    blocking_space(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        let Some(t) = parse_json::<th_engine::Tunables>(&body) else {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        };
        if let Err(e) = s.set_tunables(t) {
            return write_json_error(StatusCode::BAD_REQUEST, &e.to_string());
        }
        json_ok(&serde_json::to_value(s.debug()).unwrap_or(Value::Null))
    }).await
}

/// `POST /concept-space/debug/step`: `{"enabled":bool}` turns investigation
/// on/off; `{"deny":bool}` lets a waiting engine take one step (deny: refuse
/// the action it was about to take).
pub async fn concept_space_debug_step_handler(method: Method, body: Bytes) -> Response {
    blocking_space(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        #[derive(serde::Deserialize, Default)]
        struct Req {
            #[serde(default)]
            enabled: Option<bool>,
            #[serde(default)]
            deny: bool,
            #[serde(default)]
            step: bool,
        }
        let Some(req) = parse_json::<Req>(&body) else {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        };
        if let Some(enabled) = req.enabled {
            s.step().set(enabled);
        }
        if req.step || req.deny {
            s.step().release(req.deny);
        }
        json_ok(&serde_json::to_value(s.debug()).unwrap_or(Value::Null))
    }).await
}

/// `POST /concept-space/debug/pixels`: `{"record":bool}` starts/stops
/// recording the individual pixels probers read.
pub async fn concept_space_debug_pixels_handler(method: Method, body: Bytes) -> Response {
    blocking_space(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        #[derive(serde::Deserialize, Default)]
        struct Req {
            #[serde(default)]
            record: bool,
        }
        let Some(req) = parse_json::<Req>(&body) else {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        };
        s.set_record_pixels(req.record);
        json_ok(&serde_json::to_value(s.debug()).unwrap_or(Value::Null))
    }).await
}

/// `POST /concept-space/debug/not-agi`: `{"on":bool}` — the engine uses the
/// desktop's own window list as ground truth to tune its pixel window
/// detection.
pub async fn concept_space_debug_not_agi_handler(method: Method, body: Bytes) -> Response {
    blocking_space(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        #[derive(serde::Deserialize, Default)]
        struct Req {
            #[serde(default)]
            on: bool,
        }
        let Some(req) = parse_json::<Req>(&body) else {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        };
        if let Err(e) = s.set_not_agi(req.on) {
            return write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string());
        }
        json_ok(&serde_json::to_value(s.debug()).unwrap_or(Value::Null))
    }).await
}

/// `POST /concept-space/debug/verdict`: the operator's judgement of an attempt
/// (`{"index":N,"success":bool,"note"}`), which the engine adopts as if it had
/// verified the outcome itself.
pub async fn concept_space_debug_verdict_handler(method: Method, body: Bytes) -> Response {
    blocking_space(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        #[derive(serde::Deserialize, Default)]
        struct Req {
            #[serde(default)]
            index: i32,
            #[serde(default)]
            success: bool,
            #[serde(default)]
            note: String,
        }
        let Some(req) = parse_json::<Req>(&body) else {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        };
        if let Err(e) = s.apply_verdict(req.index, req.success, &req.note) {
            return write_json_error(StatusCode::BAD_REQUEST, &e.to_string());
        }
        json_ok(&json!({
            "result": "adopted",
            "index": req.index,
            "success": req.success,
        }))
    }).await
}

/// `POST /concept-space/feedback`: the user's verdict of a finished task
/// (`{"taskId":"...","approved":bool}`), which the engine adopts (ways and
/// recognitions reinforced or weakened).
pub async fn concept_space_feedback_handler(method: Method, body: Bytes) -> Response {
    blocking_space(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        #[derive(serde::Deserialize, Default)]
        struct Req {
            #[serde(default, rename = "taskId")]
            task_id: String,
            #[serde(default)]
            approved: bool,
            #[serde(default)]
            note: String,
        }
        let Some(req) = parse_json::<Req>(&body) else {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        };
        if req.task_id.trim().is_empty() {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        }
        if let Err(e) = s.apply_task_verdict(&req.task_id, req.approved, &req.note) {
            return write_json_error(StatusCode::BAD_REQUEST, &e.to_string());
        }
        json_ok(&json!({
            "result": "adopted",
            "taskId": req.task_id,
            "approved": req.approved,
        }))
    }).await
}

/// `GET /concept-space/entropy`: the entropy map of the latest frame.
pub async fn concept_space_entropy_handler(
    State(_app): State<Arc<AppState>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
) -> Response {
    blocking_space(move || {
        if method != Method::GET {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        let q = parse_query(uri.query().unwrap_or(""));
        let mut tile: i32 = q.get("tile").and_then(|v| v.parse().ok()).unwrap_or(0);
        let mut step: i32 = q.get("step").and_then(|v| v.parse().ok()).unwrap_or(0);
        let min_e: f64 = q.get("min").and_then(|v| v.parse().ok()).unwrap_or(0.0);
        if tile <= 0 {
            tile = 64;
        }
        if step <= 0 {
            step = 2;
        }
        let ctx = th_core::Ctx::background();
        let survey = if q.get("all").map(String::as_str) == Some("1") {
            s.survey_entropy_all(&ctx, None, tile, step, min_e)
        } else {
            s.survey_entropy(&ctx, None, tile, step, min_e)
        };
        match survey {
            Some(sv) => json_ok(&sv),
            None => write_json_error(StatusCode::SERVICE_UNAVAILABLE, "no frame yet"),
        }
    }).await
}

/// `POST /concept-space/entropy/region`: the entropy of one rectangle of the
/// latest frame.
pub async fn concept_space_entropy_region_handler(method: Method, body: Bytes) -> Response {
    blocking_space(move || {
        if method != Method::POST {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        #[derive(serde::Deserialize, Default)]
        struct Req {
            #[serde(default)]
            x0: i32,
            #[serde(default)]
            y0: i32,
            #[serde(default)]
            x1: i32,
            #[serde(default)]
            y1: i32,
            #[serde(default)]
            step: i32,
            #[serde(default)]
            cols: i32,
            #[serde(default)]
            rows: i32,
        }
        let Some(req) = parse_json::<Req>(&body) else {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        };
        if req.x1 <= req.x0 || req.y1 <= req.y0 {
            return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
        }
        let Some(obs) = s.latest_frame() else {
            return write_json_error(StatusCode::SERVICE_UNAVAILABLE, "no frame yet");
        };
        let rect = th_core::Rect::new(req.x0, req.y0, req.x1, req.y1);
        let (h, ink) = th_engine::dual_entropy(&obs, rect, req.step, 0);
        let cols = if req.cols <= 0 { 4 } else { req.cols };
        let rows = if req.rows <= 0 { 3 } else { req.rows };
        json_ok(&json!({
            "rect": rect,
            "colorEntropy": th_engine::region_entropy(&obs, rect, req.step),
            "dualEntropy": h,
            "ink": ink,
            "granularity": req.step,
            "inkGrid": th_engine::ink_grid(&obs, rect, cols, rows, 0),
            "matches": s.matches_for_entropy(rect),
        }))
    }).await
}

/// `GET /concept-space/entropy/glyphs`: every letter of every text label on
/// the latest frame with its entropy.
pub async fn concept_space_entropy_glyphs_handler(method: Method) -> Response {
    blocking_space(move || {
        if method != Method::GET {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        let ctx = th_core::Ctx::background();
        json_ok(&json!({ "labels": s.glyph_entropy_survey(&ctx) }))
    }).await
}

/// `GET /concept-space/entropy/reference`: the reference glyphs with their
/// entropy.
pub async fn concept_space_entropy_reference_handler(method: Method) -> Response {
    blocking_space(move || {
        if method != Method::GET {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        match th_engine::glyph_reference() {
            Ok(table) => json_ok(&*table),
            Err(e) => write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        }
    }).await
}

/// `GET /concept-space/layers`: the z-ordered layer model of the latest frame
/// (what covers what, visible fragments of a split object, menus over working
/// areas, inferred occluded windows).
pub async fn concept_space_layers_handler(method: Method) -> Response {
    blocking_space(move || {
        if method != Method::GET {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        let Some(obs) = s.latest_frame() else {
            return write_json_error(StatusCode::SERVICE_UNAVAILABLE, "no frame yet");
        };
        let m = obs.layers();
        json_ok(&json!({
            "frame": obs.id,
            "width": m.w,
            "height": m.h,
            "layers": m.layers,
        }))
    }).await
}

/// `GET /concept-space/x11`: the window manager snapshot as the engine reads
/// it right now.
pub async fn concept_space_x11_handler(method: Method) -> Response {
    blocking_space(move || {
        if method != Method::GET {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        match th_x11::x11_snapshot(&th_config::display()) {
            Ok(snap) => raw_json(StatusCode::OK, snap.into_bytes()),
            Err(e) => write_json_error(StatusCode::BAD_GATEWAY, &e.to_string()),
        }
    }).await
}

/// `GET /concept-space/evidence`: the evidence of the latest observation.
///
/// Without the full observation view this answers with the raw evidence of
/// the latest frame when one exists.
pub async fn concept_space_evidence_handler(
    method: Method,
    OriginalUri(uri): OriginalUri,
) -> Response {
    blocking_space(move || {
        if method != Method::GET {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        let Some(obs) = latest_probed_frame(&s) else {
            return write_json_error(StatusCode::SERVICE_UNAVAILABLE, "no frame yet");
        };
        let q = parse_query(uri.query().unwrap_or(""));
        let concept_filter = q.get("concept").cloned().unwrap_or_default();
        let prober_filter = q.get("prober").cloned().unwrap_or_default();
        let mut out = serde_json::Map::new();
        for (cid, evs) in obs.raw_evidence() {
            if !concept_filter.is_empty() && concept_filter != cid {
                continue;
            }
            for e in evs {
                if !prober_filter.is_empty() && prober_filter != e.prober_id {
                    continue;
                }
                out.insert(e.id.clone(), json!(e));
            }
        }
        let mut gated: Vec<String> = Vec::new();
        for cid in ["desktop.window", "desktop.window-header", "desktop.label", "desktop.panel", "desktop.menu"] {
            for e in obs.evidence(cid) {
                gated.push(e.id.clone());
            }
        }
        json_ok(&json!({
            "frame": obs.id,
            "evidence": Value::Object(out),
            "passedGate": gated,
            "x11": obs.x11_windows(),
        }))
    }).await
}

/// Go's `Space.LatestProbedFrame`: the most recent frame the probers ran on
/// (`ReadText` with evidence), falling back to the latest frame. The
/// sentinel's light frames carry no evidence; the engine view's evidence and
/// the debugging endpoints show the last full look.
fn latest_probed_frame(s: &Arc<Space>) -> Option<Arc<th_engine::Observation>> {
    let latest = s.latest_frame()?;
    let kept = s.frames_kept() as i64;
    // The engine does not expose its frame ring; frame ids are assigned in
    // order (private observations leave gaps), so walk back from the newest
    // id until the whole ring has been checked.
    let mut seen = 0i64;
    let mut id = latest.id;
    let mut steps = 0i64;
    while id > 0 && seen < kept && steps < kept + 256 {
        if let Some(f) = s.frame(id) {
            seen += 1;
            if f.read_text() && f.evidence_count() > 0 {
                return Some(f);
            }
        }
        id -= 1;
        steps += 1;
    }
    Some(latest)
}

/// `GET /concept-space/revisions`: the version history of concepts and
/// working-memory elements.
pub async fn concept_space_revisions_handler(
    State(_app): State<Arc<AppState>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
) -> Response {
    blocking_space(move || {
        if method != Method::GET {
            return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        let s = match concept_space() {
            Ok(s) => s,
            Err(resp) => return resp,
        };
s.touch_debug();
        let q = parse_query(uri.query().unwrap_or(""));
        let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("").to_string();
        let scope = get("scope").trim().to_string();
        let entity = get("entity").trim().to_string();

        if !get("version").is_empty() && !scope.is_empty() && !entity.is_empty() {
            let Ok(ver) = get("version").parse::<i64>() else {
                return write_json_error(StatusCode::BAD_REQUEST, "version must be a number");
            };
            let rev = s.revision_version(&scope, &entity, ver);
            let found = rev.is_some();
            let mut body = json!({ "scope": scope, "entity": entity, "version": ver, "found": found });
            if let Some(rev) = rev {
                let at = rev.at;
                body["revision"] = json!(rev);
                body["state"] = json!(s.revision_state_at(&scope, &entity, at));
            }
            return json_ok(&body);
        }
        if !get("at").is_empty() && !scope.is_empty() && !entity.is_empty() {
            let at = parse_time(&get("at"));
            if th_engine::is_zero_time(&at) {
                return write_json_error(StatusCode::BAD_REQUEST, "at must be RFC3339 or a unix timestamp");
            }
            let rev = s.revision_at(&scope, &entity, at);
            let found = rev.is_some();
            let mut body = json!({ "scope": scope, "entity": entity, "at": at, "found": found });
            if let Some(rev) = rev {
                body["revision"] = json!(rev);
                body["state"] = json!(s.revision_state_at(&scope, &entity, at));
            }
            return json_ok(&body);
        }
        if !get("from").is_empty() && !get("to").is_empty() {
            if scope.is_empty() || entity.is_empty() {
                return write_json_error(StatusCode::BAD_REQUEST, "from/to need scope and entity");
            }
            let (Ok(v1), Ok(v2)) = (get("from").parse::<i64>(), get("to").parse::<i64>()) else {
                return write_json_error(StatusCode::BAD_REQUEST, "from and to must be version numbers");
            };
            let mut body = json!({
                "scope": scope, "entity": entity, "from": v1, "to": v2,
                "changes": s.diff_revisions(&scope, &entity, v1, v2),
            });
            if let Some(st) = s.revisions().state_at_version(&scope, &entity, v1) {
                body["stateFrom"] = json!(st);
            }
            if let Some(st) = s.revisions().state_at_version(&scope, &entity, v2) {
                body["stateTo"] = json!(st);
            }
            return json_ok(&body);
        }

        let limit: i32 = {
            let v = get("limit").parse::<i32>().ok();
            match v {
                Some(v) if (1..=1000).contains(&v) => v,
                _ => 50,
            }
        };
        let mut query = th_engine::RevisionQuery {
            scope: scope.clone(),
            entity: entity.clone(),
            entity_prefix: String::new(),
            kind: get("kind"),
            cause: get("cause"),
            source: get("source"),
            contains: get("contains"),
            since: parse_time(&get("since")),
            until: parse_time(&get("until")),
            desc: get("desc") != "0",
            limit,
            min_anomaly: 0.0,
        };
        if get("anomalies") == "1" || !get("minAnomaly").is_empty() {
            query.min_anomaly = get("minAnomaly").parse::<f64>().unwrap_or(0.5);
        }
        let revs = s.search_revisions(&query);
        let mut body = json!({
            "revisions": revs,
            "count": revs.len(),
            "stats": s.revisions().stats(),
        });
        if !scope.is_empty() && !entity.is_empty() && get("state") == "1" {
            body["state"] = json!(s.revision_state_at(&scope, &entity, parse_time(&get("at"))));
        }
        json_ok(&body)
    }).await
}

/// Keep `text_error` reachable for endpoints that only need a plain error.
pub fn plain_error(status: StatusCode, msg: &str) -> Response {
    text_error(status, msg)
}
