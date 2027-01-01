//! Delta (tile) encoding of screen frames (port of
//! `backend/internal/video/delta.go`).
//!
//! A static screen sends nothing and only the parts of the screen that
//! changed are encoded (as JPEG tiles) and transmitted.

use th_core::Frame;

/// The edge length (pixels) of a delta tile.
pub const TILE_SIZE: i32 = 64;
/// The quality used for tile and full-frame JPEGs.
pub const JPEG_QUALITY: u8 = 70;

/// The share of tiles that must have changed before the frame is sent whole
/// without even encoding the tiles (a moved window changes far fewer tiles
/// yet its tiles already outweigh one full JPEG).
pub const FULL_FRAME_FRACTION: f64 = 0.35;

/// When the changed tiles encode to more than this share of the last full
/// frame, one full JPEG is sent instead — every 64x64 tile carries its own
/// JPEG headers, so many tiles cost more bytes (and far more decodes) than
/// the whole screen.
pub const FULL_FRAME_BYTE_RATIO: f64 = 0.8;

/// Binary message kind (byte 0) for a tile delta frame.
pub const MESSAGE_TILES: u8 = 1;
/// Binary message kind (byte 0) for a whole-frame JPEG.
pub const MESSAGE_FULL: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tile {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

/// Keeps the frame last sent to a client and encodes only the tiles that
/// changed since then. It is not safe for concurrent use.
#[derive(Debug, Default)]
pub struct Differ {
    prev: Option<Frame>,
    seq: u32,
    width: i32,
    height: i32,
    tile_size: i32,
    /// Size of the last whole-frame message.
    full_bytes: usize,
    /// Full-frame mode: every [`encode`](Differ::encode) emits a kind-2
    /// whole-frame message (unchanged frames included) instead of tile deltas.
    full_only: bool,
    /// The JPEG payload of the last whole-frame encode. Reused as the
    /// encoder's output buffer and, while `prev`'s pixels are unchanged, as
    /// the payload of the next whole-frame message (full-frame mode sends an
    /// unchanged screen too; re-encoding a 1080p frame costs ~20 ms).
    full_jpeg: Vec<u8>,
    /// Whether `full_jpeg` encodes `prev`'s pixels.
    full_jpeg_valid: bool,
    /// Scratch: one tile's pixels, tightly packed (tile rows are strided in
    /// the frame), reused across tiles and frames.
    tile_pixels: Vec<u8>,
    /// Scratch: one bit per tile, set when the tile differs from `prev`.
    dirty: Vec<u64>,
}

impl Differ {
    /// Returns a `Differ` that sends a full frame on its first [`encode`].
    ///
    /// [`encode`]: Differ::encode
    pub fn new() -> Differ {
        Differ { tile_size: TILE_SIZE, ..Differ::default() }
    }

    /// Forgets the last frame, so the next [`encode`] sends a full frame again
    /// (used for keyframes and after a client side error).
    pub fn reset(&mut self) {
        self.prev = None;
        self.full_jpeg_valid = false;
    }

    /// Switches full-frame mode on or off. In full-frame mode every
    /// [`encode`](Differ::encode) returns a whole-frame (kind 2) message with
    /// the delta message layout, even when the frame did not change — the
    /// mode behind `mode=full` on the WebRTC transport.
    pub fn set_full_only(&mut self, on: bool) {
        self.full_only = on;
    }

    /// Whether the differ is in full-frame mode.
    pub fn full_only(&self) -> bool {
        self.full_only
    }

    /// The sequence number the next message will carry (Go's `d.seq`).
    pub fn seq(&self) -> u32 {
        self.seq
    }

    /// Returns the next binary message for `img`, or `None` when the frame is
    /// unchanged since the last one sent. The message starts with the kind
    /// byte:
    ///
    /// ```text
    /// kind 1 (tiles):  kind(1) seq(4) width(2) height(2) count(2),
    ///                  then per tile: x(2) y(2) w(2) h(2) jpegLen(4) jpeg...
    /// kind 2 (full):   kind(1) seq(4) width(2) height(2) jpegLen(4) jpeg...
    /// ```
    ///
    /// All integers are big-endian (Go's `binary.BigEndian`).
    pub fn encode(&mut self, img: &Frame) -> Option<Vec<u8>> {
        let w = img.w as i32;
        let h = img.h as i32;
        if w == 0 || h == 0 {
            return None;
        }
        if self.full_only {
            return self.encode_full(img);
        }
        if self.prev.is_none() || self.width != w || self.height != h {
            return self.encode_full(img);
        }
        let prev = self.prev.as_ref()?;

        // Fast path for an unchanged screen: one memcmp of the frame instead
        // of a per-tile scan.
        if prev.data == img.data {
            return None;
        }

        let ts = if self.tile_size <= 0 { TILE_SIZE } else { self.tile_size } as usize;
        let wu = w as usize;
        let hu = h as usize;
        let cols = (wu + ts - 1) / ts;
        let rows = (hu + ts - 1) / ts;
        // Tile diff scan, row by row: sequential memory access and a tile
        // that already differs is skipped for the rest of its rows (much
        // faster than walking the frame tile by tile).
        let mut dirty = std::mem::take(&mut self.dirty);
        dirty.clear();
        dirty.resize((cols * rows).div_ceil(64), 0);
        for y in 0..hu {
            let row_off = y * wu * 4;
            let base = (y / ts) * cols;
            for tx in 0..cols {
                let idx = base + tx;
                if dirty[idx >> 6] & (1 << (idx & 63)) != 0 {
                    continue;
                }
                let x0 = tx * ts;
                let rb = (wu - x0).min(ts) * 4;
                let off = row_off + x0 * 4;
                if img.data[off..off + rb] != prev.data[off..off + rb] {
                    dirty[idx >> 6] |= 1 << (idx & 63);
                }
            }
        }
        let mut changed: Vec<Tile> = Vec::new();
        let mut total = 0usize;
        for ty in 0..rows {
            let y0 = ty * ts;
            let th = (hu - y0).min(ts);
            for tx in 0..cols {
                let idx = ty * cols + tx;
                total += 1;
                if dirty[idx >> 6] & (1 << (idx & 63)) != 0 {
                    let x0 = tx * ts;
                    let tw = (wu - x0).min(ts);
                    changed.push(Tile { x: x0 as i32, y: y0 as i32, w: tw as i32, h: th as i32 });
                }
            }
        }
        self.dirty = dirty;
        if changed.is_empty() {
            return None;
        }
        if (changed.len() as f64) >= FULL_FRAME_FRACTION * (total as f64) {
            return self.encode_full(img);
        }
        let msg = self.encode_tiles(img, &changed)?;
        // Many tiles (a moved window, scrolling) outweigh one full JPEG: the
        // per-tile headers alone add up, and the client would have to decode
        // every tile separately. Fall back to one whole-frame JPEG.
        if self.full_bytes > 0
            && (msg.len() as f64) > (self.full_bytes as f64) * FULL_FRAME_BYTE_RATIO
        {
            // the tile frame is dropped, not sent: keep the numbering contiguous
            self.seq = self.seq.wrapping_sub(1);
            return self.encode_full(img);
        }
        Some(msg)
    }

    fn encode_full(&mut self, img: &Frame) -> Option<Vec<u8>> {
        let w = img.w as i32;
        let h = img.h as i32;
        // Full-frame mode sends every frame, unchanged ones included: when
        // the pixels did not change, reuse the JPEG instead of encoding it
        // again.
        let same_pixels = self.width == w
            && self.height == h
            && self
                .prev
                .as_ref()
                .is_some_and(|p| p.w == img.w && p.h == img.h && p.data == img.data);
        if !(same_pixels && self.full_jpeg_valid) {
            self.full_jpeg_valid = false;
            self.full_jpeg.clear();
            encode_jpeg_into(&mut self.full_jpeg, &img.data, img.w, img.h, JPEG_QUALITY)?;
            self.full_jpeg_valid = true;
        }
        let mut buf = Vec::with_capacity(13 + self.full_jpeg.len());
        buf.push(MESSAGE_FULL);
        buf.extend_from_slice(&self.seq.to_be_bytes());
        buf.extend_from_slice(&(w as u16).to_be_bytes());
        buf.extend_from_slice(&(h as u16).to_be_bytes());
        buf.extend_from_slice(&(self.full_jpeg.len() as u32).to_be_bytes());
        buf.extend_from_slice(&self.full_jpeg);

        self.seq = self.seq.wrapping_add(1);
        self.store_prev(img);
        self.width = w;
        self.height = h;
        self.full_bytes = buf.len();
        Some(buf)
    }

    fn encode_tiles(&mut self, img: &Frame, tiles: &[Tile]) -> Option<Vec<u8>> {
        let mut buf: Vec<u8> = Vec::with_capacity(11 + tiles.len() * 1024);
        let mut header = [0u8; 11];
        header[0] = MESSAGE_TILES;
        header[1..5].copy_from_slice(&self.seq.to_be_bytes());
        header[5..7].copy_from_slice(&(self.width as u16).to_be_bytes());
        header[7..9].copy_from_slice(&(self.height as u16).to_be_bytes());
        header[9..11].copy_from_slice(&(tiles.len() as u16).to_be_bytes());
        buf.extend_from_slice(&header);

        let w = img.w as usize;
        for t in tiles {
            let tw = t.w as usize;
            let th = t.h as usize;
            let row_bytes = tw * 4;
            // Pack the tile's rows into the scratch buffer (the encoder wants
            // a tightly packed RGBA buffer, the frame rows are strided).
            self.tile_pixels.clear();
            self.tile_pixels.reserve(row_bytes * th);
            for y in 0..th {
                let off = ((t.y as usize + y) * w + t.x as usize) * 4;
                self.tile_pixels.extend_from_slice(&img.data[off..off + row_bytes]);
            }
            // The JPEG is written straight into the message after its tile
            // header; the tile header's length field is patched afterwards.
            let tile_at = buf.len();
            buf.extend_from_slice(&[0u8; 12]);
            let jpeg_at = buf.len();
            encode_jpeg_into(&mut buf, &self.tile_pixels, t.w as u32, t.h as u32, JPEG_QUALITY)?;
            let jpeg_len = (buf.len() - jpeg_at) as u32;
            buf[tile_at..tile_at + 2].copy_from_slice(&(t.x as u16).to_be_bytes());
            buf[tile_at + 2..tile_at + 4].copy_from_slice(&(t.y as u16).to_be_bytes());
            buf[tile_at + 4..tile_at + 6].copy_from_slice(&(t.w as u16).to_be_bytes());
            buf[tile_at + 6..tile_at + 8].copy_from_slice(&(t.h as u16).to_be_bytes());
            buf[tile_at + 8..tile_at + 12].copy_from_slice(&jpeg_len.to_be_bytes());
        }

        self.seq = self.seq.wrapping_add(1);
        self.store_prev(img);
        self.full_jpeg_valid = false;
        Some(buf)
    }

    /// Keeps `img` as the frame the next one is diffed against, reusing the
    /// buffer when the size did not change (no per-frame 8 MB allocation).
    fn store_prev(&mut self, img: &Frame) {
        match &mut self.prev {
            Some(p) if p.w == img.w && p.h == img.h && p.data.len() == img.data.len() => {
                p.data.copy_from_slice(&img.data);
            }
            _ => self.prev = Some(img.clone()),
        }
    }
}

/// Encodes a whole RGBA frame as a baseline JPEG at `quality` (the fast
/// encoder behind the delta stream; other overlay/screenshot paths can use it
/// too instead of `image`'s encoder, which is ~2.5x slower on 1080p).
pub fn encode_jpeg_frame(frame: &Frame, quality: u8) -> Option<Vec<u8>> {
    encode_jpeg_rgba(&frame.data, frame.w, frame.h, quality)
}

/// Encodes a tightly packed RGBA buffer (`w * h * 4` bytes) as a baseline JPEG
/// at `quality` (alpha is dropped by the encoder).
pub(crate) fn encode_jpeg_rgba(data: &[u8], w: u32, h: u32, quality: u8) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    encode_jpeg_into(&mut out, data, w, h, quality)?;
    Some(out)
}

/// Appends the JPEG encoding of a tightly packed RGBA buffer to `out`.
pub(crate) fn encode_jpeg_into(
    out: &mut Vec<u8>,
    data: &[u8],
    w: u32,
    h: u32,
    quality: u8,
) -> Option<()> {
    if w == 0 || h == 0 || w > u16::MAX as u32 || h > u16::MAX as u32 {
        return None;
    }
    let enc = jpeg_encoder::Encoder::new(out, quality);
    enc.encode(data, w as u16, h as u16, jpeg_encoder::ColorType::Rgba).ok()?;
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use th_core::Rect;

    fn new_frame(w: u32, h: u32, fill: [u8; 4]) -> Frame {
        Frame::filled(w, h, fill)
    }

    fn parse_header(msg: &[u8]) -> (u8, u16, u16, u16) {
        assert!(msg.len() >= 9, "message too short: {} bytes", msg.len());
        let kind = msg[0];
        let width = u16::from_be_bytes([msg[5], msg[6]]);
        let height = u16::from_be_bytes([msg[7], msg[8]]);
        let mut count = 0;
        if kind == MESSAGE_TILES {
            assert!(msg.len() >= 11, "tile message too short: {} bytes", msg.len());
            count = u16::from_be_bytes([msg[9], msg[10]]);
        }
        (kind, width, height, count)
    }

    #[test]
    fn differ_first_frame_is_full() {
        let mut d = Differ::new();
        let img = new_frame(200, 150, [10, 20, 30, 255]);
        let msg = d.encode(&img).expect("first frame must be sent");
        let (kind, w, h, _) = parse_header(&msg);
        assert_eq!(kind, MESSAGE_FULL, "kind = {kind}, want full ({MESSAGE_FULL})");
        assert_eq!((w, h), (200, 150), "size = {w}x{h}, want 200x150");
        assert!(msg.len() > 13, "expected JPEG payload after header, got {} bytes", msg.len());
        // seq 0 on the first message; the JPEG length field matches.
        let seq = u32::from_be_bytes([msg[1], msg[2], msg[3], msg[4]]);
        assert_eq!(seq, 0);
        let jlen = u32::from_be_bytes([msg[9], msg[10], msg[11], msg[12]]) as usize;
        assert_eq!(13 + jlen, msg.len());
        assert_eq!(&msg[13..15], &[0xFF, 0xD8], "payload must start with JPEG SOI");
        assert_eq!(d.seq(), 1);
    }

    #[test]
    fn differ_unchanged_frame_is_skipped() {
        let mut d = Differ::new();
        let frame = new_frame(128, 128, [1, 2, 3, 255]);
        assert!(d.encode(&frame).is_some(), "first frame must be sent");
        // A fresh image with identical pixels is not a change.
        let same = new_frame(128, 128, [1, 2, 3, 255]);
        let msg = d.encode(&same);
        assert!(msg.is_none(), "identical frame must be skipped, got {:?} bytes", msg.map(|m| m.len()));
        assert_eq!(d.seq(), 1, "skipped frame must not advance the sequence");
    }

    #[test]
    fn differ_sends_only_changed_tiles() {
        let mut d = Differ::new();
        let frame = new_frame(256, 256, [5, 5, 5, 255]);
        assert!(d.encode(&frame).is_some(), "first frame must be sent");

        // Change one pixel inside one 64px tile (tile column 1, row 2).
        let mut next = new_frame(256, 256, [5, 5, 5, 255]);
        next.set(70, 140, [200, 0, 0, 255]);
        let msg = d.encode(&next).expect("changed frame must be sent");
        let (kind, w, h, count) = parse_header(&msg);
        assert_eq!(kind, MESSAGE_TILES, "kind = {kind}, want tiles ({MESSAGE_TILES})");
        assert_eq!((w, h), (256, 256));
        assert_eq!(count, 1, "tile count = {count}, want 1");
        let x = u16::from_be_bytes([msg[11], msg[12]]);
        let y = u16::from_be_bytes([msg[13], msg[14]]);
        let tw = u16::from_be_bytes([msg[15], msg[16]]);
        let th = u16::from_be_bytes([msg[17], msg[18]]);
        let jlen = u32::from_be_bytes([msg[19], msg[20], msg[21], msg[22]]) as usize;
        assert_eq!((x, y, tw, th), (64, 128, 64, 64), "tile = ({x},{y} {tw}x{th}), want (64,128 64x64)");
        assert!(jlen != 0 && 23 + jlen == msg.len(), "jpeg length {jlen} does not match message size {}", msg.len());
        assert_eq!(&msg[23..25], &[0xFF, 0xD8], "tile payload is not a JPEG: {:x?}", &msg[23..25]);
    }

    #[test]
    fn differ_falls_back_to_full_frame_when_mostly_changed() {
        let mut d = Differ::new();
        let frame = new_frame(256, 256, [0, 0, 0, 255]);
        assert!(d.encode(&frame).is_some(), "first frame must be sent");
        // Invert the whole frame: every tile changed.
        let next = new_frame(256, 256, [255, 255, 255, 255]);
        let msg = d.encode(&next).expect("changed frame must be sent");
        let (kind, _, _, _) = parse_header(&msg);
        assert_eq!(kind, MESSAGE_FULL, "kind = {kind}, want full ({MESSAGE_FULL})");
    }

    #[test]
    fn differ_reset_forces_full_frame() {
        let mut d = Differ::new();
        let frame = new_frame(64, 64, [9, 9, 9, 255]);
        assert!(d.encode(&frame).is_some(), "first frame must be sent");
        d.reset();
        let msg = d.encode(&new_frame(64, 64, [9, 9, 9, 255])).expect("frame after Reset must be sent");
        assert_eq!(parse_header(&msg).0, MESSAGE_FULL);
    }

    #[test]
    fn differ_size_change_sends_full_frame() {
        let mut d = Differ::new();
        assert!(d.encode(&new_frame(100, 100, [0, 0, 0, 255])).is_some(), "first frame must be sent");
        let msg = d.encode(&new_frame(120, 100, [0, 0, 0, 255])).expect("resized frame must be sent");
        let (kind, w, h, _) = parse_header(&msg);
        assert!(kind == MESSAGE_FULL && w == 120 && h == 100, "got kind={kind} size={w}x{h}, want full 120x100");
    }

    #[test]
    fn differ_falls_back_to_full_frame_when_tiles_outweigh_it() {
        let mut d = Differ::new();
        // A mostly flat screen: its whole-frame JPEG is tiny.
        let flat = new_frame(512, 512, [40, 60, 90, 255]);
        let msg = d.encode(&flat).expect("first frame must be sent");
        assert_eq!(msg[0], MESSAGE_FULL, "first frame must be full");
        // Change four tiles (far fewer than the 35% threshold) with noisy
        // pixels: their tile JPEGs outweigh the tiny full frame.
        let mut next = new_frame(512, 512, [40, 60, 90, 255]);
        for (ox, oy) in [(0, 0), (64, 0), (0, 64), (64, 64)] {
            for y in oy..oy + 64 {
                for x in ox..ox + 64 {
                    next.set(x, y, [(x * 7) as u8, (y * 11) as u8, (x ^ y) as u8, 255]);
                }
            }
        }
        let msg = d.encode(&next).expect("changed frame must be sent");
        let (kind, _, _, _) = parse_header(&msg);
        assert_eq!(kind, MESSAGE_FULL, "kind = {kind}, want full ({MESSAGE_FULL}) when tile bytes outweigh the full frame");
    }

    #[test]
    fn differ_keeps_tiles_for_small_change_on_busy_screen() {
        let mut d = Differ::new();
        // Busy screen: a full frame is large, so a single-tile change stays tiles.
        let mut busy = new_frame(512, 512, [30, 30, 30, 255]);
        for y in 0..512 {
            for x in 0..512 {
                busy.set(x, y, [(x * 13) as u8, (y * 7) as u8, ((x * y) % 251) as u8, 255]);
            }
        }
        assert!(d.encode(&busy).is_some(), "first frame must be sent");
        let mut next = busy.clone();
        for y in 64..128 {
            for x in 64..128 {
                next.set(x, y, [255, 255, 255, 255]);
            }
        }
        let msg = d.encode(&next).expect("changed frame must be sent");
        let (kind, _, _, count) = parse_header(&msg);
        assert!(kind == MESSAGE_TILES && count == 1, "got kind={kind} count={count}, want tiles with 1 tile");
    }

    #[test]
    fn sequence_numbers_stay_contiguous_across_fallbacks() {
        let mut d = Differ::new();
        let flat = new_frame(512, 512, [40, 60, 90, 255]);
        let m1 = d.encode(&flat).unwrap();
        assert_eq!(u32::from_be_bytes([m1[1], m1[2], m1[3], m1[4]]), 0);
        // Four noisy tiles on the flat screen fall back to a full frame whose
        // seq must stay contiguous (the dropped tile frame does not consume one).
        let mut next = new_frame(512, 512, [40, 60, 90, 255]);
        for (ox, oy) in [(0, 0), (64, 0), (0, 64), (64, 64)] {
            for y in oy..oy + 64 {
                for x in ox..ox + 64 {
                    next.set(x, y, [(x * 7) as u8, (y * 11) as u8, (x ^ y) as u8, 255]);
                }
            }
        }
        let m2 = d.encode(&next).unwrap();
        assert_eq!(m2[0], MESSAGE_FULL);
        assert_eq!(u32::from_be_bytes([m2[1], m2[2], m2[3], m2[4]]), 1);
    }

    // Port of tile_test.go: guards the tile encoder — encoding a sub-region
    // of a frame (tiles are sub-frames at non-zero origins) must encode that
    // exact region, not something shifted to the frame's top-left.
    #[test]
    fn sub_image_jpeg_content() {
        const W: u32 = 1920;
        const H: u32 = 1080;
        let mut src = Frame::new(W, H);
        for y in 0..H {
            for x in 0..W {
                // distinct block colors: red = x, green = y
                src.set(
                    x as i32,
                    y as i32,
                    [(x / 8) as u8, (y / 8) as u8, ((x + y) / 8) as u8, 255],
                );
            }
        }
        let rects = [
            Rect::new(0, 0, 64, 64),
            Rect::new(960, 0, 1024, 64),
            Rect::new(64, 512, 128, 576),
            Rect::new(1856, 1016, 1920, 1080),
        ];
        for rect in rects {
            let sub = src.sub(rect);
            let jpg = encode_jpeg_frame(&sub, 95).expect("jpeg encode");
            let dec = image::load_from_memory_with_format(&jpg, image::ImageFormat::Jpeg)
                .expect("jpeg decode")
                .to_rgba8();
            let (dw, dh) = (rect.w() as u32, rect.h() as u32);
            assert_eq!(
                (dec.width(), dec.height()),
                (dw, dh),
                "rect {rect:?}: decoded size"
            );
            for (px, py) in [(0u32, 0u32), (dw / 2, dh / 2), (dw - 1, dh - 1)] {
                let want = src.at(rect.x0 + px as i32, rect.y0 + py as i32);
                let got = dec.get_pixel(px, py).0;
                let d = |a: u8, b: u8| (a as i32 - b as i32).abs();
                assert!(
                    d(got[0], want[0]) <= 12 && d(got[1], want[1]) <= 12 && d(got[2], want[2]) <= 12,
                    "rect {rect:?} pixel ({px},{py}): got ({},{},{}) want {want:?}",
                    got[0],
                    got[1],
                    got[2]
                );
            }
        }
    }

    #[test]
    fn empty_frame_is_not_sent() {
        let mut d = Differ::new();
        assert!(d.encode(&Frame::default()).is_none());
        assert!(d.encode(&Frame::new(0, 10)).is_none());
        assert!(d.encode(&Frame::new(10, 0)).is_none());
    }

    // Full-frame mode (WebRTC `mode=full`): every encode emits a kind-2
    // whole-frame message with the delta full-frame layout, even when the
    // frame is unchanged.
    #[test]
    fn full_only_mode_sends_a_full_frame_every_time() {
        let mut d = Differ::new();
        d.set_full_only(true);
        assert!(d.full_only());
        let img = new_frame(200, 150, [10, 20, 30, 255]);
        let m1 = d.encode(&img).expect("first frame");
        let m2 = d.encode(&img).expect("unchanged frame still sent in full mode");
        for (i, m) in [&m1, &m2].iter().enumerate() {
            let (kind, w, h, _) = parse_header(m);
            assert_eq!(kind, MESSAGE_FULL, "message {i} must be a full frame");
            assert_eq!((w, h), (200, 150));
            let seq = u32::from_be_bytes([m[1], m[2], m[3], m[4]]);
            assert_eq!(seq, i as u32, "sequence numbers stay contiguous");
            let jlen = u32::from_be_bytes([m[9], m[10], m[11], m[12]]) as usize;
            assert_eq!(13 + jlen, m.len());
            assert_eq!(&m[13..15], &[0xFF, 0xD8], "payload must be a JPEG");
        }
        // Empty frames are still not sent.
        assert!(d.encode(&Frame::default()).is_none());
        // Turning the mode off restores delta behaviour (unchanged -> None).
        d.set_full_only(false);
        assert!(d.encode(&img).is_none());
    }
}
