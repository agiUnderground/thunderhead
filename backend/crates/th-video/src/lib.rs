//! Screen video streaming: the desktop is streamed as a delta of changed
//! 64x64 JPEG tiles over a WebSocket.
//!
//! Port of `backend/internal/video` (`delta.go` and `handler.go`):
//!
//! - [`delta`] holds the [`Differ`], the wire format and the tile encoder
//!   (same binary layout and thresholds as Go).
//! - [`handler`] holds the stream protocol pieces a WebSocket route needs
//!   ([`VideoStream`], [`ControlMessage`], [`clamp_fps`],
//!   [`engine_frame_max_age`]). The HTTP route itself, the screen capture and
//!   the engine-view frame source live in `thunderhead`.

pub mod delta;
pub mod handler;

pub use delta::*;
pub use handler::*;
