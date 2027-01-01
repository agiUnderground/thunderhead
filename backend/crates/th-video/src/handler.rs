//! Stream protocol pieces of the `/ws/video` delta stream (port of
//! `backend/internal/video/handler.go`).
//!
//! The HTTP upgrade, the WebSocket write loop, the screen capture and the
//! engine-view frame source live in `thunderhead`; this module provides the
//! state machine and helpers that loop needs so the rate control and the wire
//! behaviour stay identical to Go.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use th_core::Frame;

use crate::delta::Differ;

/// Frame rate used when `?fps=` is missing or not a number.
pub const DEFAULT_FPS: i32 = 15;
/// Lowest accepted frame rate.
pub const MIN_FPS: i32 = 1;
/// Highest accepted frame rate.
pub const MAX_FPS: i32 = 30;

/// Deadline for writing one binary frame message.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// The minimum age of the latest observation before the engine-view stream
/// runs a new full observation (see [`engine_frame_max_age`]).
pub const ENGINE_FRAME_MIN_AGE: Duration = Duration::from_millis(120);

/// A text message sent by the client over the delta stream:
/// `{"type":"fps","fps":N}` or `{"type":"keyframe"}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlMessage {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub fps: i32,
}

/// Parses a text control message; invalid JSON is ignored (`None`), like the
/// Go reader goroutine.
pub fn parse_control_message(data: &[u8]) -> Option<ControlMessage> {
    serde_json::from_slice::<ControlMessage>(data).ok()
}

/// Clamps a requested frame rate to `[MIN_FPS, MAX_FPS]`.
pub fn clamp_fps(fps: i32) -> i32 {
    if fps < MIN_FPS {
        return MIN_FPS;
    }
    if fps > MAX_FPS {
        return MAX_FPS;
    }
    fps
}

/// How old the latest observation may be before the engine-view stream runs a
/// new full observation — the same rule as the polled
/// `/concept-space/frame?live=1` endpoint (never more often than 120 ms).
pub fn engine_frame_max_age(fps: i32) -> Duration {
    let fps = if fps <= 0 { 1 } else { fps };
    let age = Duration::from_millis((1000 / fps) as u64);
    if age < ENGINE_FRAME_MIN_AGE { ENGINE_FRAME_MIN_AGE } else { age }
}

/// The per-connection state of one `/ws/video` stream: the current frame
/// rate, the view mode and the tile [`Differ`].
///
/// Mirrors the loop of Go's `video.Handler`:
///
/// 1. `?fps=N` (1..30, default 15) selects the ticker interval
///    ([`frame_interval`](VideoStream::frame_interval)).
/// 2. Text control messages are applied with
///    [`apply_control_text`](VideoStream::apply_control_text); when it returns
///    `true` the caller resets its ticker to the new interval.
/// 3. On every tick the caller captures a frame (`screenshot` for the raw host
///    screen, or the engine view: `RefreshObservationAsync(max_age)` +
///    `LiveOverlayImage(pixels)` with
///    [`engine_frame_max_age`](VideoStream::engine_frame_max_age)) and calls
///    [`encode_frame`](VideoStream::encode_frame); `Some(bytes)` is one binary
///    WebSocket message to send, `None` means nothing changed.
#[derive(Debug)]
pub struct VideoStream {
    differ: Differ,
    fps: i32,
    engine_view: bool,
    pixels: bool,
    full_mode: bool,
}

impl VideoStream {
    /// Creates a stream for a connection. `fps` is the parsed `?fps=` query
    /// parameter (`None` when absent or invalid → [`DEFAULT_FPS`]).
    pub fn new(fps: Option<i32>, engine_view: bool, pixels: bool) -> VideoStream {
        VideoStream::new_mode(fps, engine_view, pixels, false)
    }

    /// Creates a stream that sends whole frames (`full_mode`, the `mode=full`
    /// of the WebRTC transport: every encoded frame is a kind-2 message) or
    /// tile deltas (`full_mode == false`, `/ws/video`).
    pub fn new_mode(
        fps: Option<i32>,
        engine_view: bool,
        pixels: bool,
        full_mode: bool,
    ) -> VideoStream {
        let mut differ = Differ::new();
        differ.set_full_only(full_mode);
        VideoStream {
            differ,
            fps: clamp_fps(fps.unwrap_or(DEFAULT_FPS)),
            engine_view,
            pixels,
            full_mode,
        }
    }

    /// Whether the stream sends whole frames instead of tile deltas.
    pub fn full_mode(&self) -> bool {
        self.full_mode
    }

    /// Switches between tile deltas and whole-frame messages.
    pub fn set_full_mode(&mut self, on: bool) {
        self.full_mode = on;
        self.differ.set_full_only(on);
    }

    /// The current frame rate.
    pub fn fps(&self) -> i32 {
        self.fps
    }

    /// Whether the frames are the engine view (`?engine=1`).
    pub fn engine_view(&self) -> bool {
        self.engine_view
    }

    /// Whether the engine view includes the pixels the probers read
    /// (`?pixels=1`).
    pub fn pixels(&self) -> bool {
        self.pixels
    }

    /// The ticker interval for the current frame rate (Go:
    /// `time.Second / time.Duration(fps)`).
    pub fn frame_interval(&self) -> Duration {
        Duration::from_nanos(1_000_000_000 / self.fps.max(1) as u64)
    }

    /// How old the latest observation may be before a new full observation is
    /// started in the background, for the current frame rate.
    pub fn engine_frame_max_age(&self) -> Duration {
        engine_frame_max_age(self.fps)
    }

    /// Applies a decoded control message. Returns `true` when the ticker
    /// interval changed (Go resets the ticker on every `fps` message).
    pub fn apply_control(&mut self, msg: &ControlMessage) -> bool {
        match msg.kind.as_str() {
            "fps" => {
                if msg.fps > 0 {
                    self.fps = clamp_fps(msg.fps);
                    true
                } else {
                    false
                }
            }
            "keyframe" => {
                self.differ.reset();
                false
            }
            _ => false,
        }
    }

    /// Parses and applies a text control message; invalid JSON is ignored.
    pub fn apply_control_text(&mut self, text: &str) -> bool {
        match parse_control_message(text.as_bytes()) {
            Some(msg) => self.apply_control(&msg),
            None => false,
        }
    }

    /// Encodes the next frame for the stream; `None` when the frame is
    /// unchanged since the last one sent.
    pub fn encode_frame(&mut self, frame: &Frame) -> Option<Vec<u8>> {
        self.differ.encode(frame)
    }

    /// Requests a keyframe (Go's `{"type":"keyframe"}` → `differ.Reset()`).
    pub fn request_keyframe(&mut self) {
        self.differ.reset();
    }

    /// The current sequence number (for tests and diagnostics).
    pub fn seq(&self) -> u32 {
        self.differ.seq()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_fps_bounds_the_rate() {
        assert_eq!(clamp_fps(15), 15);
        assert_eq!(clamp_fps(0), MIN_FPS);
        assert_eq!(clamp_fps(-10), MIN_FPS);
        assert_eq!(clamp_fps(1), MIN_FPS);
        assert_eq!(clamp_fps(30), MAX_FPS);
        assert_eq!(clamp_fps(31), MAX_FPS);
    }

    #[test]
    fn engine_frame_max_age_is_at_least_120ms() {
        assert_eq!(engine_frame_max_age(15), Duration::from_millis(120));
        assert_eq!(engine_frame_max_age(8), Duration::from_millis(125));
        assert_eq!(engine_frame_max_age(1), Duration::from_millis(1000));
        assert_eq!(engine_frame_max_age(30), Duration::from_millis(120));
    }

    #[test]
    fn control_messages_parse_like_go() {
        let m = parse_control_message(br#"{"type":"fps","fps":24}"#).unwrap();
        assert_eq!(m, ControlMessage { kind: "fps".into(), fps: 24 });
        let k = parse_control_message(br#"{"type":"keyframe"}"#).unwrap();
        assert_eq!(k, ControlMessage { kind: "keyframe".into(), fps: 0 });
        // Invalid JSON and non-integer fps are ignored.
        assert!(parse_control_message(b"not json").is_none());
        assert!(parse_control_message(br#"{"type":"fps","fps":1.5}"#).is_none());
        // Unknown fields are ignored (Go's json.Unmarshal default).
        assert_eq!(
            parse_control_message(br#"{"type":"fps","fps":10,"extra":true}"#).unwrap(),
            ControlMessage { kind: "fps".into(), fps: 10 }
        );
    }

    #[test]
    fn video_stream_handles_fps_and_keyframe_control() {
        let mut s = VideoStream::new(None, false, false);
        assert_eq!(s.fps(), DEFAULT_FPS);
        assert!(!s.engine_view());
        assert!(!s.pixels());
        assert_eq!(s.frame_interval(), Duration::from_nanos(1_000_000_000 / 15));

        // fps change message clamps and reports a ticker reset.
        assert!(s.apply_control_text(r#"{"type":"fps","fps":99}"#));
        assert_eq!(s.fps(), MAX_FPS);
        assert_eq!(s.frame_interval(), Duration::from_nanos(1_000_000_000 / 30));
        // fps <= 0 is ignored.
        assert!(!s.apply_control_text(r#"{"type":"fps","fps":0}"#));
        assert_eq!(s.fps(), MAX_FPS);

        // Query fps above the limit is clamped at construction.
        let s2 = VideoStream::new(Some(120), true, true);
        assert_eq!(s2.fps(), MAX_FPS);
        assert!(s2.engine_view());
        assert!(s2.pixels());
        let s3 = VideoStream::new(Some(-3), false, false);
        assert_eq!(s3.fps(), MIN_FPS);

        // keyframe forces a full frame on the next encode.
        let frame = Frame::filled(64, 64, [1, 2, 3, 255]);
        let first = s.encode_frame(&frame).expect("first frame");
        assert_eq!(first[0], crate::delta::MESSAGE_FULL);
        assert!(s.encode_frame(&frame).is_none(), "unchanged frame skipped");
        assert!(!s.apply_control_text(r#"{"type":"keyframe"}"#));
        let again = s.encode_frame(&frame).expect("frame after keyframe");
        assert_eq!(again[0], crate::delta::MESSAGE_FULL);

        // Unknown message types do nothing; invalid JSON is ignored.
        assert!(!s.apply_control_text(r#"{"type":"nope"}"#));
        assert!(!s.apply_control_text("garbage"));
        assert_eq!(s.seq(), 2);
    }

    #[test]
    fn full_mode_emits_a_whole_frame_on_every_encode() {
        let frame = Frame::filled(64, 64, [1, 2, 3, 255]);
        let mut s = VideoStream::new_mode(Some(15), false, false, true);
        assert!(s.full_mode());
        let first = s.encode_frame(&frame).expect("first frame");
        assert_eq!(first[0], crate::delta::MESSAGE_FULL);
        // Unlike delta mode, an unchanged frame is still sent whole.
        let second = s.encode_frame(&frame).expect("unchanged frame in full mode");
        assert_eq!(second[0], crate::delta::MESSAGE_FULL);
        assert_eq!(s.seq(), 2);
        // A keyframe resets the differ (harmless in full mode).
        assert!(!s.apply_control_text(r#"{"type":"keyframe"}"#));
        assert_eq!(s.encode_frame(&frame).unwrap()[0], crate::delta::MESSAGE_FULL);
        // Switching back to delta mode skips unchanged frames again.
        s.set_full_mode(false);
        assert!(!s.full_mode());
        assert!(s.encode_frame(&frame).is_none());
        // `/ws/video` still constructs a delta stream.
        assert!(!VideoStream::new(None, false, false).full_mode());
    }
}
