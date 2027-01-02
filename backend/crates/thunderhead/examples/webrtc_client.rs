//! A WebRTC data-channel client for `/ws/webrtc` — a verification and
//! diagnostic tool for the WebRTC video transport (the backend side of it).
//!
//! ```text
//! cargo run -p thunderhead --example webrtc_client -- \
//!     ws://localhost:8080/ws/webrtc?fps=10&mode=full 6
//! ```
//!
//! It negotiates the same way the browser does (offer, trickle candidates,
//! answer, "video" data channel with ordered=false / maxRetransmits=0),
//! prints the frames it receives (count, kinds, sizes), sends `ping` and
//! requests a `keyframe` on the first frame, and reports the pong RTT.
//! A tiny WebSocket client is included so the example adds no dependency.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use webrtc::api::APIBuilder;
use webrtc::api::media_engine::MediaEngine;
use webrtc::api::setting_engine::{SctpMaxMessageSize, SettingEngine};
use webrtc::data_channel::data_channel_init::RTCDataChannelInit;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::ice_transport::ice_candidate::{RTCIceCandidate, RTCIceCandidateInit};
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

// A minimal RFC 6455 text-frame WebSocket client (enough for the signalling
// messages: < 126 byte and 126+ byte payloads, server → client unmasked).
struct Ws {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl Ws {
    async fn connect(url: &str) -> Result<Ws, String> {
        let rest = url.strip_prefix("ws://").ok_or("only ws:// URLs")?;
        let (host_port, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let addr = if host_port.contains(':') { host_port.to_string() } else { format!("{host_port}:80") };
        let mut stream = TcpStream::connect(&addr).await.map_err(|e| format!("connect {addr}: {e}"))?;
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: {host_port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await.map_err(|e| e.to_string())?;
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).await.map_err(|e| e.to_string())?;
            head.push(byte[0]);
        }
        if !head.starts_with(b"HTTP/1.1 101") {
            return Err(format!("upgrade refused: {}", String::from_utf8_lossy(&head)));
        }
        Ok(Ws { stream, buf: Vec::new() })
    }

    async fn send_text(&mut self, text: &str) -> Result<(), String> {
        let payload = text.as_bytes();
        let mut frame = vec![0x81u8]; // FIN + text
        if payload.len() < 126 {
            frame.push(0x80 | payload.len() as u8);
        } else if payload.len() <= 0xffff {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        let mask = [0x12u8, 0x34, 0x56, 0x78];
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.stream.write_all(&frame).await.map_err(|e| e.to_string())
    }

    async fn read_exact_buf(&mut self, n: usize) -> Result<Vec<u8>, String> {
        while self.buf.len() < n {
            let mut chunk = [0u8; 8192];
            let got = self.stream.read(&mut chunk).await.map_err(|e| e.to_string())?;
            if got == 0 {
                return Err("ws closed".into());
            }
            self.buf.extend_from_slice(&chunk[..got]);
        }
        let out = self.buf.drain(..n).collect();
        Ok(out)
    }

    /// Next text message (ping/close frames are skipped/answered).
    async fn next_text(&mut self) -> Result<String, String> {
        loop {
            let h = self.read_exact_buf(2).await?;
            let opcode = h[0] & 0x0f;
            let masked = h[1] & 0x80 != 0;
            let mut len = (h[1] & 0x7f) as usize;
            if len == 126 {
                let b = self.read_exact_buf(2).await?;
                len = u16::from_be_bytes([b[0], b[1]]) as usize;
            } else if len == 127 {
                let b = self.read_exact_buf(8).await?;
                len = u64::from_be_bytes(b.try_into().unwrap()) as usize;
            }
            let mask = if masked { Some(self.read_exact_buf(4).await?) } else { None };
            let mut payload = self.read_exact_buf(len).await?;
            if let Some(m) = mask {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= m[i % 4];
                }
            }
            match opcode {
                0x1 => return Ok(String::from_utf8_lossy(&payload).into_owned()),
                0x8 => return Err("ws close frame".into()),
                0x9 => {
                    // ping → pong
                    let mut frame = vec![0x8a, 0x80 | payload.len() as u8];
                    let m = [0u8; 4];
                    frame.extend_from_slice(&m);
                    frame.extend_from_slice(&payload);
                    let _ = self.stream.write_all(&frame).await;
                }
                _ => {}
            }
        }
    }
}

#[tokio::main]
async fn main() {
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "ws://localhost:8080/ws/webrtc?fps=10&mode=full".into());
    let secs: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(6);

    let mut ws = Ws::connect(&url).await.expect("ws connect");
    println!("signalling: {url}");

    let mut media = MediaEngine::default();
    media.register_default_codecs().expect("codecs");
    let mut setting = SettingEngine::default();
    setting.set_sctp_max_message_size_can_send(SctpMaxMessageSize::Unbounded);
    if std::env::var("CLIENT_MDNS").is_ok() {
        // Like a browser: gather host candidates obfuscated with mDNS names.
        setting.set_ice_multicast_dns_mode(webrtc::ice::mdns::MulticastDnsMode::QueryAndGather);
    }
    // Advertise room for whole-frame JPEGs (the default is 64 KiB). Browsers
    // advertise their own limit (Firefox 1 GiB, Chrome 256 KiB).
    setting.set_sctp_max_message_size_can_receive(4 << 20);
    let api = APIBuilder::new().with_media_engine(media).with_setting_engine(setting).build();
    let pc = api
        .new_peer_connection(RTCConfiguration::default())
        .await
        .expect("peer connection");

    let dc = pc
        .create_data_channel(
            "video",
            Some(RTCDataChannelInit {
                ordered: Some(false),
                max_retransmits: Some(0),
                ..Default::default()
            }),
        )
        .await
        .expect("data channel");

    // Optional: exercise the pointer-input data channel (the same channel a
    // browser opens next to "video"): INPUT_MOVE=640,480 moves the cursor.
    if let Ok(spec) = std::env::var("INPUT_MOVE") {
        let mut it = spec.split(',');
        let x: i16 = it.next().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        let y: i16 = it.next().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        let input = pc
            .create_data_channel(
                "input",
                Some(RTCDataChannelInit {
                    ordered: Some(true),
                    ..Default::default()
                }),
            )
            .await
            .expect("input channel");
        let input_open = std::sync::Arc::clone(&input);
        input.on_open(Box::new(move || {
            let channel = std::sync::Arc::clone(&input_open);
            Box::pin(async move {
                let mut f = Vec::with_capacity(5);
                f.push(0u8); // move
                f.extend_from_slice(&x.to_le_bytes());
                f.extend_from_slice(&y.to_le_bytes());
                match channel.send(&bytes::Bytes::from(f)).await {
                    Ok(n) => println!("input: sent move ({x},{y}) ({n} bytes) on the data channel"),
                    Err(e) => println!("input: send failed: {e}"),
                }
            })
        }));
    }

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    let ice_tx = out_tx.clone();
    pc.on_ice_candidate(Box::new(move |cand: Option<RTCIceCandidate>| {
        let tx = ice_tx.clone();
        Box::pin(async move {
            if let Some(c) = cand
                && let Ok(init) = c.to_json()
            {
                println!("local candidate: {}", init.candidate);
                let _ = tx.send(json!({ "type": "candidate", "candidate": init }).to_string());
            }
        })
    }));

    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<()>();
    let stats = std::sync::Arc::new(std::sync::Mutex::new((0usize, 0usize, std::collections::BTreeMap::<u8, usize>::new(), 0usize)));
    let stats_msg = std::sync::Arc::clone(&stats);
    let started = Instant::now();
    let ping_sent = std::sync::Arc::new(std::sync::Mutex::new(Option::<Instant>::None));
    let ping_sent_msg = std::sync::Arc::clone(&ping_sent);
    let channel_for_open = std::sync::Arc::clone(&dc);
    dc.on_open(Box::new(move || {
        println!("data channel open after {:?}", started.elapsed());
        Box::pin(async move {
            let _ = channel_for_open
                .send_text(json!({ "type": "ping", "t": 1.25 }).to_string())
                .await;
            *ping_sent_msg.lock().unwrap() = Some(Instant::now());
        })
    }));
    let channel_for_msg = std::sync::Arc::clone(&dc);
    let ping_sent_reply = std::sync::Arc::clone(&ping_sent);
    let done_reply = done_tx.clone();
    dc.on_message(Box::new(move |msg: DataChannelMessage| {
        let ping_sent = std::sync::Arc::clone(&ping_sent_reply);
        let done = done_reply.clone();
        let stats_msg = std::sync::Arc::clone(&stats_msg);
        let channel_for_msg = std::sync::Arc::clone(&channel_for_msg);
        Box::pin(async move {
            if msg.is_string {
                if let Ok(v) = serde_json::from_slice::<Value>(&msg.data) {
                    if v["type"] == "pong" {
                        let rtt = ping_sent.lock().unwrap().map(|t| t.elapsed());
                        println!("pong t={} rtt={:?}", v["t"], rtt);
                        let _ = done.send(());
                        return;
                    }
                }
                println!("text: {}", String::from_utf8_lossy(&msg.data));
                return;
            }
            let first = {
                let mut s = stats_msg.lock().unwrap();
                s.0 += 1;
                s.1 += msg.data.len();
                let kind = *msg.data.first().unwrap_or(&0);
                *s.2.entry(kind).or_insert(0) += 1;
                if s.0 == 1 {
                    s.3 = msg.data.len();
                    println!(
                        "first frame: kind={kind} bytes={} (header {:02x?})",
                        msg.data.len(),
                        &msg.data[..s.3.min(13)]
                    );
                    true
                } else {
                    false
                }
            };
            if first {
                // Mid-stream controls: ask for a keyframe (static screens send
                // nothing in delta mode otherwise) and change the rate.
                let _ = channel_for_msg.send_text(json!({ "type": "keyframe" }).to_string()).await;
                let _ = channel_for_msg.send_text(json!({ "type": "fps", "fps": 5 }).to_string()).await;
            }
        })
    }));

    let offer = pc.create_offer(None).await.expect("offer");
    pc.set_local_description(offer.clone()).await.expect("set local offer");
    ws.send_text(&json!({ "type": "offer", "sdp": offer }).to_string())
        .await
        .expect("send offer");

    let deadline = tokio::time::sleep(Duration::from_secs(secs));
    tokio::pin!(deadline);
    let mut ws_open = true;
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            Some(text) = out_rx.recv() => {
                if ws_open && let Err(e) = ws.send_text(&text).await {
                    println!("ws send failed: {e}");
                    ws_open = false;
                }
            }
            r = ws.next_text(), if ws_open => {
                match r {
                    Ok(text) => {
                        let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                        match v["type"].as_str() {
                            Some("answer") => {
                                let desc: RTCSessionDescription = serde_json::from_value(v["sdp"].clone()).expect("answer sdp");
                                println!("answer: {} bytes", desc.sdp.len());
                                pc.set_remote_description(desc).await.expect("set answer");
                            }
                            Some("candidate") => {
                                let init: RTCIceCandidateInit = serde_json::from_value(v["candidate"].clone()).expect("candidate");
                                println!("remote candidate: {}", init.candidate);
                                if let Err(e) = pc.add_ice_candidate(init).await {
                                    println!("add candidate failed: {e}");
                                }
                            }
                            Some("error") => println!("server error: {}", v["message"]),
                            other => println!("signalling: {other:?} {text}"),
                        }
                    }
                    Err(e) => { println!("ws closed: {e}"); ws_open = false; }
                }
            }
            Some(()) = done_rx.recv() => { /* pong seen; keep counting until deadline */ }
        }
    }

    let s = stats.lock().unwrap();
    println!(
        "frames={} bytes={} kinds={:?} first_size={} dc_state={:?} ice={:?} conn={:?}",
        s.0, s.1, s.2, s.3, dc.ready_state(), pc.ice_connection_state(), pc.connection_state()
    );
    let _ = dc.close().await;
    let _ = pc.close().await;
    if s.0 == 0 { std::process::exit(1); }
}
