//! Errors returned by the X11 layer.

/// A failure talking to the X server, capturing the screen or injecting input.
#[derive(Debug, thiserror::Error)]
pub enum X11Error {
    /// The connection to the display could not be established.
    #[error("failed to connect to X11 server: {0}")]
    Connect(String),
    /// An X protocol / connection error.
    #[error("x11 protocol error: {0}")]
    Protocol(String),
    /// `QueryTree` of the root window failed (window list).
    #[error("failed to query window tree: {0}")]
    WindowTree(String),
    /// `QueryTree` of the root window failed (snapshot).
    #[error("x11 query tree: {0}")]
    QueryTree(String),
    /// A window's geometry request failed.
    #[error("failed to get window geometry: {0}")]
    Geometry(String),
    /// A window's attributes request failed.
    #[error("failed to get window attributes: {0}")]
    Attributes(String),
    /// A property request failed.
    #[error("failed to get window property: {0}")]
    Property(String),
    /// `QueryPointer` failed.
    #[error("query pointer: {0}")]
    QueryPointer(String),
    /// A JSON encoding/decoding failure.
    #[error("failed to marshal window data to JSON: {0}")]
    Json(String),
    /// The `XTEST` extension is unavailable or rejected an event.
    #[error("x11 input failed: {0}")]
    Input(String),
    /// An X request or reply failed.
    #[error("x11 request failed: {0}")]
    Request(String),
    /// An image could not be encoded.
    #[error("failed to encode image: {0}")]
    Image(String),
}

impl From<x11rb::errors::ConnectionError> for X11Error {
    fn from(e: x11rb::errors::ConnectionError) -> Self {
        X11Error::Protocol(e.to_string())
    }
}

impl From<x11rb::errors::ReplyError> for X11Error {
    fn from(e: x11rb::errors::ReplyError) -> Self {
        X11Error::Protocol(e.to_string())
    }
}

impl From<x11rb::errors::ReplyOrIdError> for X11Error {
    fn from(e: x11rb::errors::ReplyOrIdError) -> Self {
        X11Error::Protocol(e.to_string())
    }
}
