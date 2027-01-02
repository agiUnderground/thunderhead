//! `GET /ws/webrtc`: the session video over a WebRTC data channel.
//!
//! The WebSocket only carries JSON signalling; the frames travel over an
//! unreliable, unordered SCTP data channel called `video`:
//!
//! ```text
//! client → server  {"type":"offer","sdp":{...}}
//!                  {"type":"candidate","candidate":{...}}
//! server → client  {"type":"answer","sdp":{...}}
//!                  {"type":"candidate","candidate":{...}}
//!                  {"type":"error","message":"..."}
//! ```
//!
//! Query parameters match `/ws/video` (`fps=1..30` default 15, `engine=1`,
//! `pixels=1`) plus `mode=delta|full` (default `delta`): delta sends the tile
//! wire format (`/ws/video`), full sends a kind-2 whole-frame JPEG on every
//! tick. Once the data channel is open the frame loop is the same as
//! `handle_video_socket` in [`crate::websocket`]; frames are dropped while
//! more than [`MAX_BUFFERED`] bytes are still queued on the channel. Text
//! control messages on the data channel are `{"type":"fps","fps":N}`,
//! `{"type":"keyframe"}` (as on `/ws/video`) and `{"type":"ping","t":<n>}`,
//! which is answered with `{"type":"pong","t":<n>}` for the client's latency
//! badge.
//!
//! The browser creates the data channel (an SDP answer cannot add a new
//! m-line); this side picks it up with `on_data_channel`, so its
//! `ordered=false, max_retransmits=0` parameters come from the DCEP OPEN
//! message. ICE uses no STUN/TURN servers (host candidates only): peers on
//! the same host/network connect directly. webrtc-rs has no ICE UDP mux, so
//! the server binds an ephemeral UDP port (the browser on the host reaches
//! the container's bridge address directly).

use std::sync::{Arc, Mutex as SyncMutex};
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{RawQuery, State};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use webrtc::api::APIBuilder;
use webrtc::api::media_engine::MediaEngine;
use webrtc::api::setting_engine::{SctpMaxMessageSize, SettingEngine};
use webrtc::data_channel::RTCDataChannel;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::data_channel::data_channel_state::RTCDataChannelState;
use webrtc::ice_transport::ice_candidate::{RTCIceCandidate, RTCIceCandidateInit};
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

use crate::state::AppState;
use crate::websocket::{parse_query, video_frame};

/// Drop a frame instead of queueing it when this many bytes are still
/// buffered on the data channel (a slow link stays real-time instead of
/// building a backlog).
pub const MAX_BUFFERED: usize = 1 << 20;

/// `GET /ws/webrtc`: upgrade to a signalling WebSocket and negotiate the
/// WebRTC data-channel video stream.
pub async fn ws_webrtc_handler(
    State(_app): State<Arc<AppState>>,
    ws: WebSocketUpgrade,
    query: RawQuery,
) -> Response {
    let params = parse_query(query.0.as_deref().unwrap_or(""));
    let fps = params
        .get("fps")
        .and_then(|v| v.parse::<i64>().ok())
        .map(|n| n.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
    let full_mode = params.get("mode").map(|v| v == "full").unwrap_or(false);
    let engine_view = params.get("engine").map(|v| v == "1").unwrap_or(false);
    let pixels = params.get("pixels").map(|v| v == "1").unwrap_or(false);
    // Same tungstenite buffer settings as /ws/video (see websocket.rs).
    ws.write_buffer_size(1024)
        .max_write_buffer_size(1 << 20)
        .on_upgrade(move |socket| async move {
            handle_webrtc_socket(socket, fps, full_mode, engine_view, pixels).await;
        })
        .into_response()
}

fn error_json(message: &str) -> String {
    json!({ "type": "error", "message": message }).to_string()
}

/// Latency probe shared by `/ws/video` and the WebRTC data channel: a text
/// message `{"type":"ping","t":<n>}` is answered with `{"type":"pong","t":<n>}`
/// (the client echoes the same `t`, so its RTT is `now - t`).
pub(crate) fn pong_reply(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v.get("type").and_then(Value::as_str) != Some("ping") {
        return None;
    }
    let t = v.get("t")?;
    Some(json!({ "type": "pong", "t": t }).to_string())
}

fn new_ticker(interval: Duration) -> tokio::time::Interval {
    let mut t = tokio::time::interval(interval);
    t.set_missed_tick_behavior(MissedTickBehavior::Delay);
    t
}

/// Awaits the next tick of the frame ticker; never resolves until the data
/// channel is open and the ticker exists.
async fn next_tick(ticker: &mut Option<tokio::time::Interval>) {
    match ticker {
        Some(t) => {
            t.tick().await;
        }
        None => std::future::pending::<()>().await,
    }
}

/// The `mid` of the offer's application (data channel) m-line, if any.
fn application_mid(sdp: &str) -> Option<String> {
    let mut in_application = false;
    for line in sdp.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with("m=") {
            in_application = line.starts_with("m=application");
            continue;
        }
        if in_application
            && let Some(mid) = line.strip_prefix("a=mid:")
        {
            let mid = mid.trim();
            if !mid.is_empty() {
                return Some(mid.to_string());
            }
        }
    }
    None
}

/// Local ICE candidates queued until the answer was sent: a candidate must
/// never reach the browser before the remote description it belongs to.
#[derive(Default)]
struct CandidateQueue {
    answer_sent: bool,
    pending: Vec<String>,
}

/// The candidate message for the browser. webrtc-rs reports `sdpMid` as an
/// empty string; browsers look the m-line up by its `mid`, so send the
/// application mid of the offer instead.
fn candidate_message(cand: &RTCIceCandidate, mid: &str) -> Option<String> {
    let mut init = cand.to_json().ok()?;
    init.sdp_mid = if mid.is_empty() { None } else { Some(mid.to_string()) };
    Some(json!({ "type": "candidate", "candidate": init }).to_string())
}

fn attach_data_channel(
    dc: &Arc<RTCDataChannel>,
    ctrl_tx: &mpsc::UnboundedSender<String>,
    open_tx: &mpsc::UnboundedSender<()>,
    stop_tx: &mpsc::UnboundedSender<()>,
) {
    let ctrl_tx = ctrl_tx.clone();
    let channel_for_msg = Arc::clone(dc);
    dc.on_message(Box::new(move |msg: DataChannelMessage| {
        let ctrl_tx = ctrl_tx.clone();
        let channel = Arc::clone(&channel_for_msg);
        Box::pin(async move {
            if !msg.is_string {
                return;
            }
            let text = String::from_utf8_lossy(&msg.data).into_owned();
            // Latency probe: answer at once with the same timestamp.
            if let Some(reply) = pong_reply(&text) {
                let _ = channel.send_text(reply).await;
                return;
            }
            let _ = ctrl_tx.send(text);
        })
    }));

    let open_tx = open_tx.clone();
    dc.on_open(Box::new(move || {
        let open_tx = open_tx.clone();
        Box::pin(async move {
            let _ = open_tx.send(());
        })
    }));

    let stop_tx = stop_tx.clone();
    dc.on_close(Box::new(move || {
        let stop_tx = stop_tx.clone();
        Box::pin(async move {
            let _ = stop_tx.send(());
        })
    }));
}

async fn handle_webrtc_socket(
    socket: WebSocket,
    fps: Option<i32>,
    full_mode: bool,
    engine_view: bool,
    pixels: bool,
) {
    use futures_util::{SinkExt, StreamExt};
    let (mut sink, mut stream) = socket.split();

    // Outgoing signalling JSON goes through one channel so the answer is
    // always written before any candidate of its generation.
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    let mut writer = tokio::spawn(async move {
        while let Some(text) = out_rx.recv().await {
            if sink.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });

    // 1. Wait for the offer.
    let mut offer: Option<RTCSessionDescription> = None;
    while let Some(msg) = stream.next().await {
        match msg {
            Ok(Message::Text(text)) => {
                let Ok(v) = serde_json::from_str::<Value>(text.as_str()) else {
                    continue;
                };
                if v.get("type").and_then(Value::as_str) != Some("offer") {
                    continue;
                }
                match v
                    .get("sdp")
                    .cloned()
                    .map(serde_json::from_value::<RTCSessionDescription>)
                {
                    Some(Ok(desc)) if !desc.sdp.is_empty() => {
                        offer = Some(desc);
                        break;
                    }
                    Some(Err(e)) => {
                        let _ = out_tx.send(error_json(&format!("invalid offer sdp: {e}")));
                    }
                    _ => {
                        let _ = out_tx.send(error_json("offer is missing its sdp"));
                    }
                }
            }
            Ok(Message::Close(_)) | Err(_) => break,
            _ => {}
        }
    }
    let Some(offer) = offer else {
        drop(out_tx);
        let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
        return;
    };

    // 2. PeerConnection: no STUN/TURN servers, SCTP messages as large as the
    // browser accepts (whole-frame JPEGs are far larger than the 64 KiB
    // default send limit).
    let mut media = MediaEngine::default();
    let pc = match media.register_default_codecs() {
        Ok(()) => {
            let mut setting = SettingEngine::default();
            setting.set_sctp_max_message_size_can_send(SctpMaxMessageSize::Unbounded);
            let api = APIBuilder::new()
                .with_media_engine(media)
                .with_setting_engine(setting)
                .build();
            let config = RTCConfiguration {
                ice_servers: vec![],
                ..Default::default()
            };
            match api.new_peer_connection(config).await {
                Ok(pc) => Ok(pc),
                Err(e) => Err(format!("peer connection: {e}")),
            }
        }
        Err(e) => Err(format!("media engine: {e}")),
    };
    let pc = match pc {
        Ok(pc) => pc,
        Err(e) => {
            let _ = out_tx.send(error_json(&e));
            drop(out_tx);
            let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
            return;
        }
    };

    let (dc_tx, mut dc_rx) = mpsc::unbounded_channel::<Arc<RTCDataChannel>>();
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<String>();
    let (open_tx, mut open_rx) = mpsc::unbounded_channel::<()>();
    let (stop_tx, mut stop_rx) = mpsc::unbounded_channel::<()>();

    // The browser announces its data channel in-band (DCEP); webrtc-rs hands
    // it to us once the SCTP association is up.
    {
        let dc_tx = dc_tx.clone();
        pc.on_data_channel(Box::new(move |dc: Arc<RTCDataChannel>| {
            // The browser opens two channels on this connection: "video" (the
            // frames, unreliable/unordered) and "input" (pointer events,
            // reliable/ordered — binary frames decoded by input::decode_frame
            // into the same coalescing queue as /ws/input). Anything that is
            // not "input" is the video channel, as before.
            if dc.label() == "input" {
                dc.on_message(Box::new(move |msg: DataChannelMessage| {
                    Box::pin(async move {
                        if msg.is_string {
                            return;
                        }
                        if let Some(ev) = crate::input::decode_frame(&msg.data) {
                            crate::input::submit(ev);
                        }
                    })
                }));
                return Box::pin(async {});
            }
            let dc_tx = dc_tx.clone();
            Box::pin(async move {
                let _ = dc_tx.send(dc);
            })
        }));
    }
    {
        let stop_tx = stop_tx.clone();
        pc.on_peer_connection_state_change(Box::new(move |state: RTCPeerConnectionState| {
            let stop_tx = stop_tx.clone();
            Box::pin(async move {
                if matches!(
                    state,
                    RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed
                ) {
                    let _ = stop_tx.send(());
                }
            })
        }));
    }

    // Trickle our candidates over the signalling socket, buffered until the
    // answer went out.
    let mid = application_mid(&offer.sdp).unwrap_or_default();
    let cand_queue = Arc::new(SyncMutex::new(CandidateQueue::default()));
    {
        let out_tx = out_tx.clone();
        let cand_queue = Arc::clone(&cand_queue);
        let mid = mid.clone();
        pc.on_ice_candidate(Box::new(move |cand: Option<RTCIceCandidate>| {
            let out_tx = out_tx.clone();
            let cand_queue = Arc::clone(&cand_queue);
            let mid = mid.clone();
            Box::pin(async move {
                let Some(cand) = cand else {
                    return;
                };
                let Some(text) = candidate_message(&cand, &mid) else {
                    return;
                };
                let send_now = {
                    let mut q = cand_queue.lock().unwrap_or_else(|e| e.into_inner());
                    if q.answer_sent {
                        true
                    } else {
                        q.pending.push(text.clone());
                        false
                    }
                };
                if send_now {
                    let _ = out_tx.send(text);
                }
            })
        }));
    }

    // 3. Offer → answer.
    let setup: Result<(), String> = async {
        pc.set_remote_description(offer)
            .await
            .map_err(|e| format!("set remote description: {e}"))?;
        let answer = pc
            .create_answer(None)
            .await
            .map_err(|e| format!("create answer: {e}"))?;
        pc.set_local_description(answer.clone())
            .await
            .map_err(|e| format!("set local description: {e}"))?;
        let local = pc.local_description().await.unwrap_or(answer);
        let _ = out_tx.send(json!({ "type": "answer", "sdp": local }).to_string());
        let pending = {
            let mut q = cand_queue.lock().unwrap_or_else(|e| e.into_inner());
            q.answer_sent = true;
            std::mem::take(&mut q.pending)
        };
        for text in pending {
            let _ = out_tx.send(text);
        }
        Ok(())
    }
    .await;
    if let Err(e) = setup {
        let _ = out_tx.send(error_json(&e));
        let _ = pc.close().await;
        drop(pc);
        drop(out_tx);
        let _ = tokio::time::timeout(Duration::from_secs(1), writer).await;
        return;
    }

    // 4. Stream frames over the data channel until the WS or the channel
    // closes (same loop as `handle_video_socket`).
    let mut video = th_video::VideoStream::new_mode(fps, engine_view, pixels, full_mode);
    let display = th_config::display();
    let mut ticker: Option<tokio::time::Interval> = None;
    let mut channel: Option<Arc<RTCDataChannel>> = None;
    let mut last_err_log: Option<Instant> = None;
    let mut last_send_err_log: Option<Instant> = None;

    loop {
        tokio::select! {
            msg = stream.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(v) = serde_json::from_str::<Value>(text.as_str())
                            && v.get("type").and_then(Value::as_str) == Some("candidate")
                        {
                            let init = v
                                .get("candidate")
                                .cloned()
                                .map(serde_json::from_value::<RTCIceCandidateInit>);
                            if let Some(Ok(init)) = init
                                && !init.candidate.trim().is_empty()
                                && let Err(e) = pc.add_ice_candidate(init).await
                            {
                                eprintln!("webrtc: add_ice_candidate: {e}");
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
            Some(dc) = dc_rx.recv() => {
                if channel.is_none() {
                    attach_data_channel(&dc, &ctrl_tx, &open_tx, &stop_tx);
                    channel = Some(dc);
                }
            }
            Some(()) = open_rx.recv() => {
                // The channel is open: start the frame ticker (skip tokio's
                // immediate first tick, like handle_video_socket).
                let mut t = new_ticker(video.frame_interval());
                t.tick().await;
                ticker = Some(t);
            }
            Some(text) = ctrl_rx.recv() => {
                if video.apply_control_text(&text) {
                    let mut t = new_ticker(video.frame_interval());
                    t.tick().await;
                    ticker = Some(t);
                }
            }
            _ = next_tick(&mut ticker) => {
                let Some(dc) = channel.as_ref() else { continue; };
                let frame = match video_frame(
                    &display,
                    engine_view,
                    pixels,
                    video.engine_frame_max_age(),
                ).await {
                    Ok(f) => f,
                    Err(e) => {
                        let now = Instant::now();
                        if last_err_log
                            .map(|t| now.duration_since(t) >= Duration::from_secs(5))
                            .unwrap_or(true)
                        {
                            eprintln!("webrtc: capture failed: {e}");
                            last_err_log = Some(now);
                        }
                        continue;
                    }
                };
                if let Some(bytes) = video.encode_frame(&frame) {
                    // Drop the frame when the channel is still draining the
                    // previous ones.
                    if dc.buffered_amount().await > MAX_BUFFERED {
                        continue;
                    }
                    if let Err(e) = dc.send(&Bytes::from(bytes)).await {
                        if dc.ready_state() != RTCDataChannelState::Open {
                            break;
                        }
                        // One oversized frame (larger than the browser's SCTP
                        // limit, Chrome advertises 256 KiB) must not end the
                        // stream or flood the log.
                        let now = Instant::now();
                        if last_send_err_log
                            .map(|t| now.duration_since(t) >= Duration::from_secs(5))
                            .unwrap_or(true)
                        {
                            eprintln!("webrtc: send failed: {e}");
                            last_send_err_log = Some(now);
                        }
                    }
                }
            }
            Some(()) = stop_rx.recv() => break,
        }
    }

    // 5. Tear down.
    ticker = None;
    if let Some(dc) = channel.take() {
        let _ = dc.close().await;
    }
    let _ = pc.close().await;
    drop(pc);
    drop(out_tx);
    let _ = tokio::time::timeout(Duration::from_millis(500), &mut writer).await;
    if !writer.is_finished() {
        writer.abort();
    }
}
