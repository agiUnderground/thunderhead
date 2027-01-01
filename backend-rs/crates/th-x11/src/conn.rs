//! The process-wide X11 connection per display and the shared property
//! helpers (port of `internal/xconn/conn.go` plus the EWMH reads used by the
//! window list and the snapshot).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as XprotoExt, MapState, QueryPointerReply, Screen, Window,
};
use x11rb::rust_connection::RustConnection;

use crate::error::X11Error;

x11rb::atom_manager! {
    /// Every atom read or written by this crate. Interned once per connection.
    pub Atoms: AtomsCookie {
        WM_NAME,
        WM_CLASS,
        WM_STATE,
        WM_TRANSIENT_FOR,
        WM_PROTOCOLS,
        WM_DELETE_WINDOW,
        WM_CHANGE_STATE,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_WM_STATE,
        _NET_WM_WINDOW_TYPE,
        _NET_WM_DESKTOP,
        _NET_FRAME_EXTENTS,
        _NET_WORKAREA,
        _NET_ACTIVE_WINDOW,
        _NET_CLIENT_LIST,
        _NET_CLIENT_LIST_STACKING,
        _NET_CURRENT_DESKTOP,
        _NET_NUMBER_OF_DESKTOPS,
        _NET_WM_WINDOW_OPACITY,
        _NET_CLOSE_WINDOW,
        _NET_MOVERESIZE_WINDOW,
        _NET_WM_STATE_HIDDEN,
        _NET_WM_STATE_MAXIMIZED_VERT,
        _NET_WM_STATE_MAXIMIZED_HORZ,
        _NET_WM_STATE_MODAL,
        _NET_WM_STATE_ABOVE,
        _NET_WM_STATE_BELOW,
        _NET_WM_STATE_FULLSCREEN,
        _NET_WM_STATE_SHADED,
        _NET_WM_STATE_STAYS_ON_TOP,
    }
}

/// One shared connection to a display together with the cached atoms.
pub struct XConnection {
    conn: RustConnection,
    screen_num: usize,
    atoms: Atoms,
}

static CONNECTIONS: LazyLock<Mutex<HashMap<String, Arc<XConnection>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Return the process-wide connection to a display.
///
/// Like `xconn.Shared` in Go, the connection is cached per display string and
/// reused for the lifetime of the process (the engine connects many times a
/// second while it watches the screen). An empty display uses `$DISPLAY`.
pub fn shared_connection(display: &str) -> Result<Arc<XConnection>, X11Error> {
    let mut cache = CONNECTIONS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(conn) = cache.get(display) {
        return Ok(Arc::clone(conn));
    }
    let dpy = if display.is_empty() { None } else { Some(display) };
    let (conn, screen_num) = RustConnection::connect(dpy)
        .map_err(|e| X11Error::Connect(format!("x11 connect: {e}")))?;
    let atoms = Atoms::new(&conn)
        .map_err(|e| X11Error::Connect(format!("x11 connect: {e}")))?
        .reply()
        .map_err(|e| X11Error::Connect(format!("x11 connect: {e}")))?;
    let cx = Arc::new(XConnection { conn, screen_num, atoms });
    cache.insert(display.to_string(), Arc::clone(&cx));
    Ok(cx)
}

/// Read a `u32` from the first four bytes of a property value (Go's
/// `xgb.Get32`).
fn get_u32(bytes: &[u8]) -> Option<u32> {
    let chunk: [u8; 4] = bytes.get(0..4)?.try_into().ok()?;
    Some(u32::from_ne_bytes(chunk))
}

impl XConnection {
    /// The underlying connection.
    pub fn conn(&self) -> &RustConnection {
        &self.conn
    }

    /// The atoms interned for this connection.
    pub fn atoms(&self) -> &Atoms {
        &self.atoms
    }

    /// The default screen.
    pub fn screen(&self) -> &Screen {
        &self.conn.setup().roots[self.screen_num]
    }

    /// The root window of the default screen.
    pub fn root(&self) -> Window {
        self.screen().root
    }

    /// The screen width in pixels.
    pub fn width(&self) -> u16 {
        self.screen().width_in_pixels
    }

    /// The screen height in pixels.
    pub fn height(&self) -> u16 {
        self.screen().height_in_pixels
    }

    /// The setup's minimum keycode.
    pub fn min_keycode(&self) -> u8 {
        self.conn.setup().min_keycode
    }

    /// The setup's maximum keycode.
    pub fn max_keycode(&self) -> u8 {
        self.conn.setup().max_keycode
    }

    /// Read a window property (empty when absent, like Go's `x11Property`).
    pub fn property(&self, window: Window, atom: Atom) -> Vec<u8> {
        match self.conn.get_property(false, window, atom, AtomEnum::ANY, 0, 1 << 16) {
            Ok(cookie) => match cookie.reply() {
                Ok(reply) => reply.value,
                Err(_) => Vec::new(),
            },
            Err(_) => Vec::new(),
        }
    }

    /// Read a typed window property; `None` when the property is absent or
    /// shorter than four bytes (Go's `x11Uint32Property`).
    pub fn property_u32(&self, window: Window, atom: Atom) -> Option<u32> {
        let value = self.property(window, atom);
        get_u32(&value)
    }

    /// Read a list of window ids from a property (Go's
    /// `x11PropertyWindows`), dropping zero ids.
    pub fn property_windows(&self, window: Window, atom: Atom) -> Vec<Window> {
        let value = self.property(window, atom);
        let (chunks, _) = value.as_chunks::<4>();
        chunks
            .iter()
            .map(|chunk| u32::from_ne_bytes(*chunk))
            .filter(|id| *id != 0)
            .collect()
    }

    /// Read a list of atoms from a property and resolve their names.
    pub fn property_atom_names(&self, window: Window, atom: Atom) -> Vec<String> {
        let value = self.property(window, atom);
        let (chunks, _) = value.as_chunks::<4>();
        chunks
            .iter()
            .map(|chunk| u32::from_ne_bytes(*chunk))
            .filter_map(|a| self.atom_name(a))
            .collect()
    }

    /// The name of an atom (`GetAtomName`), `None` when it cannot be read.
    pub fn atom_name(&self, atom: Atom) -> Option<String> {
        let reply = self.conn.get_atom_name(atom).ok()?.reply().ok()?;
        Some(String::from_utf8_lossy(&reply.name).into_owned())
    }

    /// The currently focused window from `_NET_ACTIVE_WINDOW`.
    pub fn active_window(&self) -> Option<Window> {
        self.property_u32(self.root(), self.atoms._NET_ACTIVE_WINDOW).filter(|id| *id != 0)
    }

    /// The stack-ordered managed client list (`_NET_CLIENT_LIST_STACKING`).
    pub fn client_list_stacking(&self) -> Vec<Window> {
        self.property_windows(self.root(), self.atoms._NET_CLIENT_LIST_STACKING)
    }

    /// The managed client list (`_NET_CLIENT_LIST`).
    pub fn client_list(&self) -> Vec<Window> {
        self.property_windows(self.root(), self.atoms._NET_CLIENT_LIST)
    }

    /// The current virtual desktop (`_NET_CURRENT_DESKTOP`), -1 when absent.
    pub fn current_desktop(&self) -> i32 {
        self.property_u32(self.root(), self.atoms._NET_CURRENT_DESKTOP)
            .map(|v| v as i32)
            .unwrap_or(-1)
    }

    /// How many virtual desktops exist (`_NET_NUMBER_OF_DESKTOPS`), 0 when
    /// absent.
    pub fn number_of_desktops(&self) -> i32 {
        self.property_u32(self.root(), self.atoms._NET_NUMBER_OF_DESKTOPS)
            .map(|v| v as i32)
            .unwrap_or(0)
    }

    /// The window manager's work area (`_NET_WORKAREA`), `None` when the
    /// window manager does not publish one.
    pub fn work_area(&self) -> Option<crate::windows::WorkArea> {
        let value = self.property(self.root(), self.atoms._NET_WORKAREA);
        if value.len() < 16 {
            return None;
        }
        let x = get_u32(&value[0..])? as i32;
        let y = get_u32(&value[4..])? as i32;
        let width = get_u32(&value[8..])? as i32;
        let height = get_u32(&value[12..])? as i32;
        if width <= 0 || height <= 0 {
            return None;
        }
        Some(crate::windows::WorkArea { x, y, width, height })
    }

    /// The window attributes (`GetWindowAttributes`).
    pub fn window_attributes(
        &self,
        window: Window,
    ) -> Result<x11rb::protocol::xproto::GetWindowAttributesReply, X11Error> {
        self.conn
            .get_window_attributes(window)?
            .reply()
            .map_err(|e| X11Error::Attributes(e.to_string()))
    }

    /// The window geometry (`GetGeometry`).
    pub fn window_geometry(
        &self,
        window: Window,
    ) -> Result<x11rb::protocol::xproto::GetGeometryReply, X11Error> {
        self.conn
            .get_geometry(window)?
            .reply()
            .map_err(|e| X11Error::Geometry(e.to_string()))
    }

    /// Translate window coordinates to root coordinates.
    pub fn translate_to_root(&self, window: Window, x: i16, y: i16) -> Option<(i32, i32)> {
        let root = self.root();
        let reply = self.conn.translate_coordinates(window, root, x, y).ok()?.reply().ok()?;
        Some((reply.dst_x as i32, reply.dst_y as i32))
    }

    /// Query the pointer position on the root window.
    pub fn query_pointer(&self) -> Result<QueryPointerReply, X11Error> {
        self.conn
            .query_pointer(self.root())?
            .reply()
            .map_err(|e| X11Error::QueryPointer(e.to_string()))
    }

    /// True when the window is mapped (viewable).
    pub fn is_viewable(&self, window: Window) -> bool {
        match self.window_attributes(window) {
            Ok(attrs) => attrs.map_state == MapState::VIEWABLE,
            Err(_) => false,
        }
    }
}
