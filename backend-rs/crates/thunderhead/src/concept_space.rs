//! The concept-space inspection endpoints (port of
//! `backend/internal/http/concept_space.go`).
//!
//! The handlers read from the process-wide concept space (`th_engine::default`).
//! Everything that only needs the revision ledger, the entropy survey, the
//! observation ring and the X11 snapshot is ported in full; the endpoints that
//! need the engine's graph views, live observation runner, teaching and debug
//! state are wired to the route and answer `501 Not Implemented` until the
//! engine exposes those APIs (the routes and error bodies are the same shape
//! as the rest of the API).

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{OriginalUri, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use th_engine::Space;

use crate::respond::{json_ok, json_raw, parse_json, raw_json, text_error, write_json_error};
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

/// The shared answer for endpoints whose engine API has not landed yet.
fn not_available(what: &str) -> Response {
    write_json_error(
        StatusCode::NOT_IMPLEMENTED,
        &format!("{what} is not available in this build"),
    )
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
    let s = match concept_space() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let mut episodes = s.episodes();
    episodes.truncate(30);
    let probers: Vec<Value> = s
        .registry()
        .list()
        .iter()
        .map(|p| json!({"id": p.id(), "kind": p.kind(), "desc": p.desc()}))
        .collect();
    let body = json!({
        "snapshot": Value::Null,
        "episodes": episodes,
        "probers": probers,
        "conceptCount": s.graph().concept_count(),
        "revisions": s.revisions().stats(),
        "memory": {
            "framesKept": s.frames_kept(),
        },
    });
    json_ok(&body)
}

/// `GET /concept-space/goroutines`: a stack dump of every thread, for finding
/// leaks (Rust has no runtime stack dump, so this returns a short note).
pub async fn concept_space_goroutines_handler() -> Response {
    let mut resp = b"thread stack dumps are not available in the Rust build\n".to_vec().into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp
}

/// `GET /concept-space/frame?id=N`: a JPEG of an observation (the latest frame
/// when `id` is omitted).
pub async fn concept_space_frame_handler(
    State(_app): State<Arc<AppState>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    let s = match concept_space() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let q = parse_query(uri.query().unwrap_or(""));
    let live = q.get("live").map(String::as_str) == Some("1");
    let overlay = q.get("overlay").map(String::as_str) == Some("1");
    if live || overlay {
        return not_available("the concept-space overlay view");
    }
    let mut obs = s.latest_frame();
    if let Some(id) = q.get("id")
        && let Ok(n) = id.parse::<i64>()
        && let Some(f) = s.frame(n)
    {
        obs = Some(f);
    }
    let Some(obs) = obs else {
        return write_json_error(StatusCode::NOT_FOUND, "no observation yet");
    };
    match obs.thumbnail(960) {
        Ok(data) => {
            let mut resp = data.into_response();
            resp.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
            resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            resp.headers_mut().insert(
                header::HeaderName::from_static("x-frame-height"),
                HeaderValue::from_str(&obs.h.to_string()).unwrap_or(HeaderValue::from_static("0")),
            );
            resp
        }
        Err(e) => write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// `GET /concept-space/graph`: the concept neighborhood.
pub async fn concept_space_graph_handler(method: Method) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    not_available("the concept-space graph view")
}

/// `POST /concept-space/observe`: one full observation of the live screen.
pub async fn concept_space_observe_handler(method: Method) -> Response {
    if method != Method::POST {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    not_available("the concept-space observe endpoint")
}

/// `POST /concept-space/teach`: store a rectangle's pixels as a concept's
/// example.
pub async fn concept_space_teach_handler(method: Method) -> Response {
    if method != Method::POST {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    not_available("the concept-space teach endpoint")
}

/// `POST /concept-space/teach/import`: learn from the labeled examples in the
/// samples directory.
pub async fn concept_space_teach_import_handler(method: Method) -> Response {
    if method != Method::POST {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    let s = match concept_space() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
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
}

/// `GET /concept-space/debug`.
pub async fn concept_space_debug_handler(method: Method) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    not_available("the concept-space debug endpoint")
}

/// `POST /concept-space/debug/tunables`.
pub async fn concept_space_debug_tunables_handler(method: Method) -> Response {
    if method != Method::POST {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    not_available("the concept-space tunables endpoint")
}

/// `POST /concept-space/debug/step`.
pub async fn concept_space_debug_step_handler(method: Method) -> Response {
    if method != Method::POST {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    not_available("the concept-space step endpoint")
}

/// `POST /concept-space/debug/pixels`: `{"record":bool}` starts/stops
/// recording the individual pixels probers read.
pub async fn concept_space_debug_pixels_handler(method: Method, body: Bytes) -> Response {
    if method != Method::POST {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    let s = match concept_space() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    #[derive(serde::Deserialize, Default)]
    struct Req {
        #[serde(default)]
        record: bool,
    }
    let Some(req) = parse_json::<Req>(&body) else {
        return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
    };
    s.set_record_pixels(req.record);
    json_ok(&json!({"recordPixels": s.record_pixels()}))
}

/// `POST /concept-space/debug/not-agi`: `{"on":bool}`.
pub async fn concept_space_debug_not_agi_handler(method: Method, body: Bytes) -> Response {
    if method != Method::POST {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    let s = match concept_space() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    #[derive(serde::Deserialize, Default)]
    struct Req {
        #[serde(default)]
        on: bool,
    }
    let Some(req) = parse_json::<Req>(&body) else {
        return write_json_error(StatusCode::BAD_REQUEST, "Invalid JSON payload");
    };
    s.set_not_agi(req.on);
    json_ok(&json!({"notAgi": s.not_agi()}))
}

/// `POST /concept-space/debug/verdict`.
pub async fn concept_space_debug_verdict_handler(method: Method) -> Response {
    if method != Method::POST {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    not_available("the concept-space verdict endpoint")
}

/// `POST /concept-space/feedback`.
pub async fn concept_space_feedback_handler(method: Method) -> Response {
    if method != Method::POST {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    not_available("the concept-space feedback endpoint")
}

/// `GET /concept-space/entropy`: the entropy map of the latest frame.
pub async fn concept_space_entropy_handler(
    State(_app): State<Arc<AppState>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    let s = match concept_space() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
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
}

/// `POST /concept-space/entropy/region`: the entropy of one rectangle of the
/// latest frame.
pub async fn concept_space_entropy_region_handler(method: Method, body: Bytes) -> Response {
    if method != Method::POST {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    let s = match concept_space() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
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
}

/// `GET /concept-space/entropy/glyphs`: every letter of every text label on
/// the latest frame with its entropy.
pub async fn concept_space_entropy_glyphs_handler(method: Method) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    let s = match concept_space() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let ctx = th_core::Ctx::background();
    json_ok(&json!({ "labels": s.glyph_entropy_survey(&ctx) }))
}

/// `GET /concept-space/entropy/reference`: the reference glyphs with their
/// entropy.
pub async fn concept_space_entropy_reference_handler(method: Method) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    match th_engine::glyph_reference() {
        Ok(table) => json_ok(&*table),
        Err(e) => write_json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// `GET /concept-space/layers`: the z-ordered layer model of the latest frame.
pub async fn concept_space_layers_handler(method: Method) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    not_available("the concept-space layers endpoint")
}

/// `GET /concept-space/x11`: the window manager snapshot as the engine reads
/// it right now.
pub async fn concept_space_x11_handler(method: Method) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    match th_x11::x11_snapshot("") {
        Ok(snap) => raw_json(StatusCode::OK, snap.into_bytes()),
        Err(e) => write_json_error(StatusCode::BAD_GATEWAY, &e.to_string()),
    }
}

/// `GET /concept-space/evidence`: the evidence of the latest observation.
///
/// Without the full observation view this answers with the raw evidence of
/// the latest frame when one exists.
pub async fn concept_space_evidence_handler(
    method: Method,
    OriginalUri(uri): OriginalUri,
) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    let s = match concept_space() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(obs) = s.latest_frame() else {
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
        "x11": [],
    }))
}

/// `GET /concept-space/revisions`: the version history of concepts and
/// working-memory elements.
pub async fn concept_space_revisions_handler(
    State(_app): State<Arc<AppState>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
) -> Response {
    if method != Method::GET {
        return write_json_error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
    }
    let s = match concept_space() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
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
    json_raw(StatusCode::OK, &body)
}

/// Keep `text_error` reachable for endpoints that only need a plain error.
pub fn plain_error(status: StatusCode, msg: &str) -> Response {
    text_error(status, msg)
}
