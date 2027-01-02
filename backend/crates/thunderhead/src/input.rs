//! Pointer input pushed from the session view over a channel instead of one
//! HTTP request per event (`mouse-move?x=&y=`).
//!
//! Two carriers, the same 5-byte binary frame:
//! - the WebRTC `input` data channel of `/ws/webrtc` (reliable, ordered, on
//!   the same peer connection as the video — the default when WebRTC is up);
//! - the `/ws/input` WebSocket (always available; used when the video
//!   transport is HTTP or WebRTC is not connected).
//!
//! The HTTP endpoints stay as the last-resort fallback (old servers, a client
//! whose sockets are all down), so nothing that worked before breaks.
//!
//! Frame layout (little-endian):
//! ```text
//!   [0] kind    [1..3] a: i16   [3..5] b: i16
//!   0  move     a = x,  b = y
//!   1  down     a = button (0 left, 1 right)
//!   2  up       a = button
//!   3  wheel    a = dx, b = dy
//! ```
//!
//! Moves are coalesced: only the newest pending position is applied, so a
//! slow desktop never builds a queue of stale movements. Button and wheel
//! events are barriers — the pending move is applied first, then the event,
//! in arrival order, so a click never lands at the previous position and a
//! press is never reordered with its release.

use std::collections::VecDeque;
use std::sync::{Condvar, LazyLock, Mutex};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::response::Response;

/// One pointer event decoded from a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputEvent {
    /// Absolute cursor position on the session's screen.
    Move(i32, i32),
    /// Mouse button pressed (`0` left, `1` right).
    Down(u8),
    /// Mouse button released.
    Up(u8),
    /// Wheel at the current position (`dx > 0` right, `dy > 0` down).
    Wheel(i32, i32),
}

/// Decodes one binary input frame (`None` for a malformed frame).
pub fn decode_frame(buf: &[u8]) -> Option<InputEvent> {
    if buf.len() < 5 {
        return None;
    }
    let a = i16::from_le_bytes([buf[1], buf[2]]) as i32;
    let b = i16::from_le_bytes([buf[3], buf[4]]) as i32;
    match buf[0] {
        0 => Some(InputEvent::Move(a, b)),
        1 => Some(InputEvent::Down(a.clamp(0, 1) as u8)),
        2 => Some(InputEvent::Up(a.clamp(0, 1) as u8)),
        3 => Some(InputEvent::Wheel(a, b)),
        _ => None,
    }
}

struct Queue {
    /// The newest move not applied yet (moves in between are dropped).
    pending_move: Option<(i32, i32)>,
    /// Press / release / wheel events, applied in order after the move.
    events: VecDeque<InputEvent>,
    started: bool,
}

static QUEUE: LazyLock<(Mutex<Queue>, Condvar)> = LazyLock::new(|| {
    (
        Mutex::new(Queue {
            pending_move: None,
            events: VecDeque::new(),
            started: false,
        }),
        Condvar::new(),
    )
});

/// Queues one pointer event for the input worker (starts it on first use).
pub fn submit(ev: InputEvent) {
    let (mu, cv) = &*QUEUE;
    let start = {
        let mut q = mu.lock().unwrap_or_else(|e| e.into_inner());
        match ev {
            InputEvent::Move(x, y) => q.pending_move = Some((x, y)),
            other => q.events.push_back(other),
        }
        let start = !q.started;
        q.started = true;
        start
    };
    if start {
        let _ = std::thread::Builder::new()
            .name("input".to_string())
            .spawn(input_worker);
    }
    cv.notify_one();
}

/// Applies queued events one at a time: the newest pending move first (when a
/// queued event waits behind it), then queued events in order.
fn input_worker() {
    let (mu, cv) = &*QUEUE;
    loop {
        let ev = {
            let mut q = mu.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(e) = q.events.pop_front() {
                    if let Some((x, y)) = q.pending_move.take() {
                        q.events.push_front(e);
                        break InputEvent::Move(x, y);
                    }
                    break e;
                }
                if let Some((x, y)) = q.pending_move.take() {
                    break InputEvent::Move(x, y);
                }
                q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        apply(ev);
    }
}

fn button_name(b: u8) -> &'static str {
    if b == 1 { "right" } else { "left" }
}

fn apply(ev: InputEvent) {
    let display = th_config::display();
    let res = crate::mouse::with_mouse_lock(|| match ev {
        InputEvent::Move(x, y) => th_x11::input::move_to(&display, x, y),
        InputEvent::Down(b) => th_x11::mouse_press(&display, button_name(b)),
        InputEvent::Up(b) => th_x11::mouse_release(&display, button_name(b)),
        InputEvent::Wheel(dx, dy) => th_x11::mouse_scroll(&display, None, None, dx, dy),
    });
    if let Err(e) = res {
        eprintln!("input: {e}");
    }
}

/// `GET /ws/input`: the pointer input WebSocket (the fallback carrier when
/// the WebRTC `input` data channel is not up).
pub async fn ws_input_handler(ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(handle_input_socket)
}

async fn handle_input_socket(mut socket: WebSocket) {
    while let Some(msg) = socket.recv().await {
        match msg {
            Ok(Message::Binary(buf)) => {
                if let Some(ev) = decode_frame(&buf) {
                    submit(ev);
                }
            }
            Ok(Message::Close(_)) | Err(_) => break,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: u8, a: i16, b: i16) -> Vec<u8> {
        let mut v = vec![kind];
        v.extend_from_slice(&a.to_le_bytes());
        v.extend_from_slice(&b.to_le_bytes());
        v
    }

    #[test]
    fn decodes_the_five_byte_frames() {
        assert_eq!(decode_frame(&frame(0, 100, 200)), Some(InputEvent::Move(100, 200)));
        assert_eq!(decode_frame(&frame(0, -5, 1080)), Some(InputEvent::Move(-5, 1080)));
        assert_eq!(decode_frame(&frame(1, 0, 0)), Some(InputEvent::Down(0)));
        assert_eq!(decode_frame(&frame(1, 1, 0)), Some(InputEvent::Down(1)));
        assert_eq!(decode_frame(&frame(2, 1, 0)), Some(InputEvent::Up(1)));
        assert_eq!(decode_frame(&frame(3, 0, -3)), Some(InputEvent::Wheel(0, -3)));
        assert_eq!(decode_frame(&frame(3, 2, 4)), Some(InputEvent::Wheel(2, 4)));
        // Malformed frames are ignored.
        assert_eq!(decode_frame(&[]), None);
        assert_eq!(decode_frame(&[0, 1, 2, 3]), None);
        assert_eq!(decode_frame(&frame(9, 0, 0)), None);
        // Out-of-range buttons clamp to the two the session view controls.
        assert_eq!(decode_frame(&frame(1, 7, 0)), Some(InputEvent::Down(1)));
    }
}
