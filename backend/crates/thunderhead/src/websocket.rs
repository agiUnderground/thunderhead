//! The WebSocket hub and the `/ws` endpoint (port of
//! `backend/internal/websocket/handler.go`).
//!
//! Every connected client receives every broadcast as a JSON text message, in
//! strict FIFO order, with a 2 second write deadline per message. The hub is
//! installed as `th_task`'s broadcaster, so task updates, subtask/action
//! updates, execution-engine updates, token updates and log lines all go
//! through here.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use tokio::sync::broadcast;

use crate::state::AppState;

/// Deadline for writing one WebSocket message.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// The process-wide WebSocket hub.
pub struct WsHub {
    tx: broadcast::Sender<String>,
}

impl WsHub {
    /// Create the hub.
    pub fn new() -> Arc<WsHub> {
        let (tx, _rx) = broadcast::channel(4096);
        Arc::new(WsHub { tx })
    }

    /// Send a text message to every connected client.
    pub fn broadcast_text(&self, text: String) {
        let _ = self.tx.send(text);
    }

    /// How many clients are connected (receivers with live subscribers).
    pub fn receiver_count(&self) -> usize {
        self.tx.receiver_count()
    }

    /// Subscribe to every broadcast message (the `/ws` handler and tests).
    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.tx.subscribe()
    }
}

impl th_task::Broadcaster for WsHub {
    fn broadcast(&self, payload: Value) {
        self.broadcast_text(payload.to_string());
    }
}

/// `GET /ws`: upgrade to WebSocket, register the connection, start the
/// session log and send the current time every 2 seconds.
pub async fn ws_handler(
    State(app): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    let hub = Arc::clone(&app.hub);
    let client_ip = addr.ip().to_string();
    // tungstenite panics when max_write_buffer_size <= write_buffer_size
    // ("WebSocketConfig::max_write_buffer_size must be greater than
    // write_buffer_size"): the task died right after the upgrade and the
    // stream sent nothing. 1 KiB flush unit, 1 MiB cap for a slow reader.
    ws.write_buffer_size(1024)
        .max_write_buffer_size(1 << 20)
        .on_upgrade(move |socket| async move {
            handle_socket(socket, hub, client_ip).await;
        })
        .into_response()
}

async fn handle_socket(socket: WebSocket, hub: Arc<WsHub>, client_ip: String) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    th_storage::start_session_log(&client_ip, &format!("ws-{now}"));

    let (mut sink, mut stream) = socket.split();
    use futures_util::{SinkExt, StreamExt};

    let mut rx = hub.tx.subscribe();
    let writer = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(2));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The first tick fires immediately; skip it so the first time string
        // is sent 2 seconds after connecting, like Go's ticker.
        ticker.tick().await;
        loop {
            tokio::select! {
                msg = rx.recv() => {
                    let text = match msg {
                        Ok(text) => text,
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    };
                    if tokio::time::timeout(WRITE_TIMEOUT, sink.send(Message::Text(text.into())))
                        .await
                        .map(|r| r.is_err())
                        .unwrap_or(true)
                    {
                        break;
                    }
                }
                _ = ticker.tick() => {
                    // Go's `time.Now().Format("2006-01-02 15:04:05")`: local time.
                    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                    if tokio::time::timeout(WRITE_TIMEOUT, sink.send(Message::Text(now.into())))
                        .await
                        .map(|r| r.is_err())
                        .unwrap_or(true)
                    {
                        break;
                    }
                }
            }
        }
    });

    // Read until the client closes the connection (messages are ignored).
    while let Some(Ok(msg)) = stream.next().await {
        if matches!(msg, Message::Close(_)) {
            break;
        }
    }
    writer.abort();
}

/// `GET /ws/video`: the screen delta stream (port of
/// `backend/internal/video/handler.go`'s `Handler`).
///
/// The stream captures the screen at `?fps=N` (1..30, default 15) and sends
/// only the tiles that changed since the previous frame, as binary WebSocket
/// messages. Clients can adjust the rate mid-stream by sending
/// `{"type":"fps","fps":N}` and request a keyframe with `{"type":"keyframe"}`.
/// `?engine=1` selects the engine view (the concept space's live overlay
/// over a fresh capture); `?pixels=1` adds the pixels the probers read.
pub async fn ws_video_handler(
    State(_app): State<Arc<AppState>>,
    ws: WebSocketUpgrade,
    query: axum::extract::RawQuery,
) -> Response {
    let params = parse_query(query.0.as_deref().unwrap_or(""));
    let fps = params
        .get("fps")
        .and_then(|v| v.parse::<i64>().ok())
        .map(|n| n.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
    let engine_view = params.get("engine").map(|v| v == "1").unwrap_or(false);
    let pixels = params.get("pixels").map(|v| v == "1").unwrap_or(false);
    // tungstenite panics when max_write_buffer_size <= write_buffer_size
    // ("WebSocketConfig::max_write_buffer_size must be greater than
    // write_buffer_size"): the task died right after the upgrade and the
    // stream sent nothing. 1 KiB flush unit, 1 MiB cap for a slow reader.
    ws.write_buffer_size(1024)
        .max_write_buffer_size(1 << 20)
        .on_upgrade(move |socket| async move {
            handle_video_socket(socket, fps, engine_view, pixels).await;
        })
        .into_response()
}

/// One frame of the stream: the raw host screen, or with `?engine=1` the
/// engine view — the concept space's live overlay image over a fresh capture
/// (Go's `engineViewFrame`: request a background observation when the latest
/// one is stale, then draw the overlay over what it holds).
pub(crate) async fn video_frame(display: &str, engine_view: bool, pixels: bool, max_age: std::time::Duration) -> anyhow::Result<th_core::Frame> {
    if engine_view {
        let s = th_engine::default()?;
        s.refresh_observation_async(max_age);
        let frame = tokio::task::spawn_blocking(move || s.live_overlay_image(pixels)).await??;
        Ok(frame)
    } else {
        let d = display.to_string();
        match tokio::task::spawn_blocking(move || th_x11::capture_x11_frame(&d)).await {
            Ok(Ok(f)) => Ok(f),
            Ok(Err(e)) => Err(anyhow::anyhow!("{e}")),
            Err(e) => Err(anyhow::anyhow!("{e}")),
        }
    }
}

async fn handle_video_socket(
    socket: WebSocket,
    fps: Option<i32>,
    engine_view: bool,
    pixels: bool,
) {
    use futures_util::{SinkExt, StreamExt};
    let (mut sink, mut stream) = socket.split();
    let mut video = th_video::VideoStream::new(fps, engine_view, pixels);
    let display = th_config::display();
    let mut ticker = tokio::time::interval(video.frame_interval());
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // `tokio::time::interval` fires immediately; Go's `time.NewTicker` waits
    // one interval before its first tick.
    ticker.tick().await;
    let mut last_err_log: Option<std::time::Instant> = None;
    loop {
        tokio::select! {
            msg = stream.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        // Latency probe for the transport toggle's http badge:
                        // `{"type":"ping","t":<n>}` → `{"type":"pong","t":<n>}`.
                        // (`apply_control_text` ignores unknown types, so this
                        // never changes the stream state.)
                        if let Some(reply) = crate::webrtc_link::pong_reply(text.as_str()) {
                            let sent = tokio::time::timeout(
                                th_video::WRITE_TIMEOUT,
                                sink.send(Message::Text(reply.into())),
                            )
                            .await;
                            if sent.map(|r| r.is_err()).unwrap_or(true) {
                                break;
                            }
                        } else if video.apply_control_text(text.as_str()) {
                            ticker = tokio::time::interval(video.frame_interval());
                            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                            // skip the immediate tick of the fresh interval (Go's Reset waits one period)
                            ticker.tick().await;
                        }
                    }
                    Some(Ok(Message::Binary(_))) | Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                }
            }
            _ = ticker.tick() => {
                let frame = match video_frame(&display, engine_view, pixels, video.engine_frame_max_age()).await {
                    Ok(f) => f,
                    Err(e) => {
                        // A broken display would otherwise log at the stream rate.
                        let now = std::time::Instant::now();
                        if last_err_log.map(|t| now.duration_since(t) >= std::time::Duration::from_secs(5)).unwrap_or(true) {
                            eprintln!("video: capture failed: {e}");
                            last_err_log = Some(now);
                        }
                        continue;
                    }
                };
                if let Some(bytes) = video.encode_frame(&frame) {
                    let sent = tokio::time::timeout(
                        th_video::WRITE_TIMEOUT,
                        sink.send(Message::Binary(bytes.into())),
                    ).await;
                    if sent.map(|r| r.is_err()).unwrap_or(true) {
                        break;
                    }
                }
            }
        }
    }
}

/// Parse a URL query string into decoded key/value pairs.
pub fn parse_query(query: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        out.insert(percent_decode(k), percent_decode(v));
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 3;
                        continue;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Unused status helper to keep the status import used in one place.
pub fn ws_required_status() -> StatusCode {
    StatusCode::SWITCHING_PROTOCOLS
}
