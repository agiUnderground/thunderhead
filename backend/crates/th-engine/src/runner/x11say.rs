//! Port of `backend/internal/execution-engine/concept-space/v1/x11say.go`.
//!
//! Message box on the desktop: an answer is shown on the desktop itself — a
//! solid box with large text, put up directly over X11 (override-redirect,
//! above the windows, no window decorations) and taken down by itself after a
//! while. Rendered with the engine's own font, in-process: no external tool,
//! no small core fonts. `ShowBox` draws a highlight box around a rectangle of
//! the screen the same way.

use crate::*;

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as XprotoExt, CreateGCAux, CreateWindowAux, EventMask, ImageFormat,
    PropMode, Window, WindowClass,
};
use x11rb::wrapper::ConnectionExt as WrapperConnectionExt;

/// Text size.
pub const SAY_FONT_PX: i32 = 24;
/// Characters per line before wrapping.
pub const SAY_MAX_COLS: usize = 64;
/// Padding around the text in the box.
pub const SAY_PAD: i32 = 28;
/// Never less than this on screen (seconds).
pub const SAY_MIN_SEC: i32 = 6;
/// Seconds on screen per word.
pub const SAY_SEC_PER_WORD: f64 = 0.8;
/// And never so long that it hides the next step's work (seconds).
pub const SAY_MAX_SEC: i32 = 12;

// The box's colours: dark surface, light text, amber border.
const SAY_BG: [u8; 4] = [0x1e, 0x22, 0x28, 0xff];
const SAY_FG: [u8; 4] = [0xf2, 0xf2, 0xf2, 0xff];
const SAY_BORDER: [u8; 4] = [0xe0, 0xa0, 0x00, 0xff];
// X11 pixel values (BGRX).
const SAY_BG_PIXEL: u32 = 0x0028_221e;
const SAY_BORDER_PIXEL: u32 = 0x0000_a0e0;
const BOX_COLOUR_PIXEL: u32 = 0x0020_20ff; // a bright red

// ---------------------------------------------------------------------------
// The answer box on the screen
// ---------------------------------------------------------------------------

struct SayBox {
    cx: Arc<th_x11::XConnection>,
    win: Window,
    gone: Arc<(Mutex<bool>, Condvar)>,
}

/// Guards the answer box on the screen: one box at a time, and a new request
/// or a new answer takes the previous one down — it is a solid box over the
/// windows, and left there it hides the very things the next step reads (a
/// file manager's list, the panel's clock, a terminal's prompt).
static SAY: Mutex<Option<SayBox>> = Mutex::new(None);

fn signal_gone(gone: &Arc<(Mutex<bool>, Condvar)>) {
    let (lock, cvar) = &**gone;
    *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
    cvar.notify_all();
}

fn dismiss_say_locked(slot: &mut Option<SayBox>) {
    if let Some(b) = slot.take() {
        signal_gone(&b.gone);
        let conn = b.cx.conn();
        let _ = conn.unmap_window(b.win).map(|c| c.check());
        let _ = conn.destroy_window(b.win).map(|c| c.check());
    }
}

/// Takes the answer box off the screen at once (Go's `DismissMessage`).
pub fn dismiss_message() {
    let mut slot = SAY.lock().unwrap_or_else(|e| e.into_inner());
    dismiss_say_locked(&mut slot);
}

// ---------------------------------------------------------------------------
// Text layout and rendering
// ---------------------------------------------------------------------------

/// A font at a pixel size: draws glyphs in a given colour over a frame.
#[derive(Clone)]
struct SayFace {
    font: FontArc,
    scale: PxScale,
    ascent: f32,
    descent: f32,
}

impl SayFace {
    /// The engine's own font at `px` pixels per em (Go's
    /// `opentype.NewFace(f, &opentype.FaceOptions{Size: px, DPI: 72, Hinting: HintingNone})`).
    fn new(px: i32) -> Option<SayFace> {
        let raw = th_config::fonts();
        let font = FontArc::try_from_vec(raw.to_vec()).ok()?;
        let units_per_em = font.units_per_em().unwrap_or(1000.0);
        let height_unscaled = match font.height_unscaled() {
            h if h > 0.0 => h,
            _ => 1.0,
        };
        // ab_glyph's PxScale is the text height (ascent - descent); one em at
        // DPI 72 is `px` pixels.
        let scale = PxScale::from(px as f32 * height_unscaled / units_per_em);
        let scaled = font.as_scaled(scale);
        let ascent = scaled.ascent();
        let descent = scaled.descent();
        Some(SayFace { font, scale, ascent, descent })
    }

    /// The ascent in whole pixels, rounded up (Go's `Metrics().Ascent.Ceil()`).
    fn ascent_ceil(&self) -> i32 {
        self.ascent.ceil() as i32
    }

    /// The line height in whole pixels, rounded up (Go's
    /// `Metrics().Height.Ceil()`).
    fn line_height(&self) -> i32 {
        (self.ascent - self.descent).ceil() as i32
    }

    /// The drawn width of a string in pixels (Go's `Drawer.BoundString`).
    fn measure(&self, text: &str) -> f32 {
        let scaled = self.font.as_scaled(self.scale);
        let mut x = 0.0f32;
        let mut prev: Option<ab_glyph::GlyphId> = None;
        for c in text.chars() {
            let id = self.font.glyph_id(c);
            if let Some(p) = prev {
                x += scaled.kern(p, id);
            }
            x += scaled.h_advance(id);
            prev = Some(id);
        }
        x
    }

    /// Draws a string in `fg` over the frame with its baseline origin at
    /// (`dot_x`, `baseline`), advancing and kerning like Go's
    /// `font.Drawer.DrawString`.
    fn draw(&self, frame: &mut Frame, text: &str, dot_x: f32, baseline: f32, fg: [u8; 4]) {
        let scaled = self.font.as_scaled(self.scale);
        let mut x = dot_x;
        let mut prev: Option<ab_glyph::GlyphId> = None;
        for c in text.chars() {
            let id = self.font.glyph_id(c);
            if let Some(p) = prev {
                x += scaled.kern(p, id);
            }
            if id.0 != 0 {
                let glyph = id.with_scale_and_position(self.scale, point(x, baseline));
                if let Some(outlined) = self.font.outline_glyph(glyph) {
                    let bounds = outlined.px_bounds();
                    outlined.draw(|gx, gy, coverage| {
                        let px = bounds.min.x as i32 + gx as i32;
                        let py = bounds.min.y as i32 + gy as i32;
                        if !frame.contains(px, py) {
                            return;
                        }
                        let cov = coverage.clamp(0.0, 1.0);
                        let p = frame.at(px, py);
                        let blend = |src: u8, dst: u8| -> u8 {
                            (src as f32 * cov + dst as f32 * (1.0 - cov))
                                .round()
                                .clamp(0.0, 255.0) as u8
                        };
                        frame.set(
                            px,
                            py,
                            [blend(fg[0], p[0]), blend(fg[1], p[1]), blend(fg[2], p[2]), 0xff],
                        );
                    });
                }
            }
            x += scaled.h_advance(id);
            prev = Some(id);
        }
    }
}

static SAY_FACES: OnceLock<Mutex<HashMap<i32, Option<SayFace>>>> = OnceLock::new();

fn say_face_for(px: i32) -> Option<SayFace> {
    let cache = SAY_FACES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    guard.entry(px).or_insert_with(|| SayFace::new(px)).clone()
}

/// Breaks text into lines of at most `cols` characters at word bounds (Go's
/// `wrapText`).
pub fn wrap_text(text: &str, cols: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for para in text.split('\n') {
        let words: Vec<&str> = para.split_whitespace().collect();
        let mut cur = String::new();
        for w in &words {
            if cur.is_empty() {
                cur.push_str(w);
                continue;
            }
            if cur.len() + 1 + w.len() > cols {
                lines.push(cur);
                cur = (*w).to_string();
                continue;
            }
            cur.push(' ');
            cur.push_str(w);
        }
        if !cur.is_empty() || words.is_empty() {
            lines.push(cur);
        }
    }
    lines
}

/// How long an answer stays on the screen: enough to read, and bounded so a
/// long report never covers the next step for half a minute.
pub fn say_duration(words: i32) -> i32 {
    let sec = SAY_MIN_SEC.max((words as f64 * SAY_SEC_PER_WORD + 0.5) as i32);
    sec.min(SAY_MAX_SEC)
}

/// The size of the box a text needs (Go's `MeasureMessage`).
pub fn measure_message(text: &str, px: i32) -> (i32, i32) {
    let lines = wrap_text(text, SAY_MAX_COLS);
    let Some(face) = say_face_for(px) else {
        let w = lines.first().map(|l| l.len()).unwrap_or(0) as i32 * 12 + 2 * SAY_PAD;
        let h = lines.len() as i32 * 20 + 2 * SAY_PAD;
        return (w, h);
    };
    let mut w = 0i32;
    for l in &lines {
        let tw = face.measure(l).ceil() as i32;
        if tw > w {
            w = tw;
        }
    }
    let lh = face.line_height();
    (w + 2 * SAY_PAD, lh * lines.len() as i32 + 2 * SAY_PAD)
}

/// Draws the box: a dark surface, an amber border, the text (Go's
/// `renderMessage`).
pub fn render_message(text: &str, px: i32) -> Frame {
    let (w, h) = measure_message(text, px);
    let mut img = Frame::new(w.max(1) as u32, h.max(1) as u32);
    for y in 0..h {
        for x in 0..w {
            let c = if x < 3 || y < 3 || x >= w - 3 || y >= h - 3 { SAY_BORDER } else { SAY_BG };
            img.set(x, y, c);
        }
    }
    let Some(face) = say_face_for(px) else {
        return img;
    };
    let lh = face.line_height();
    for (i, l) in wrap_text(text, SAY_MAX_COLS).iter().enumerate() {
        face.draw(
            &mut img,
            l,
            SAY_PAD as f32,
            (SAY_PAD + i as i32 * lh + face.ascent_ceil()) as f32,
            SAY_FG,
        );
    }
    img
}

// ---------------------------------------------------------------------------
// Putting the box on the X11 screen
// ---------------------------------------------------------------------------

/// The ZPixmap pixel data of the box (B,G,R per pixel, padded scanlines) and
/// the row stride in bytes.
fn say_pixels(img: &Frame, bpp: i32, pad: i32) -> (Vec<u8>, i32) {
    let w = img.w as i32;
    let h = img.h as i32;
    let bypp = (bpp / 8).max(1);
    let pad = pad.max(1);
    let row_bytes = (w * bypp * 8 + pad - 1) / pad * pad / 8;
    let total = ((row_bytes * h + 3) / 4 * 4).max(0);
    let mut data = vec![0u8; total as usize];
    for yy in 0..h {
        for xx in 0..w {
            let c = img.at(xx, yy);
            let p = (yy * row_bytes + xx * bypp) as usize;
            if p + 2 < data.len() {
                data[p] = c[2]; // B
                data[p + 1] = c[1]; // G
                data[p + 2] = c[0]; // R
                if bypp == 4 && p + 3 < data.len() {
                    data[p + 3] = 0;
                }
            }
        }
    }
    (data, row_bytes)
}

/// Uploads the box in horizontal strips: one X request carries at most 2^18
/// bytes (the request length is 16 bits), so the image goes up in strips of
/// rows.
fn paint_say_window(
    cx: &th_x11::XConnection,
    win: Window,
    gc: u32,
    data: &[u8],
    w: i32,
    h: i32,
    row_bytes: i32,
    depth: u8,
) -> anyhow::Result<()> {
    const MAX_REQUEST: i32 = 240 * 1024;
    let rows_per_strip = (MAX_REQUEST / row_bytes.max(1)).max(1);
    let conn = cx.conn();
    let mut y0 = 0;
    while y0 < h {
        let n = rows_per_strip.min(h - y0);
        let start = (y0 * row_bytes) as usize;
        let end = ((y0 + n) * row_bytes) as usize;
        let mut strip: Vec<u8> = data.get(start..end).unwrap_or(&[]).to_vec();
        if strip.len() % 4 != 0 {
            strip.resize(strip.len() + (4 - strip.len() % 4), 0);
        }
        conn.put_image(
            ImageFormat::Z_PIXMAP,
            win,
            gc,
            w as u16,
            n as u16,
            0,
            y0 as i16,
            0,
            depth,
            &strip,
        )
        .map_err(|e| anyhow::anyhow!("put image: {e}"))?
        .check()
        .map_err(|e| anyhow::anyhow!("put image: {e}"))?;
        y0 += rows_per_strip;
    }
    Ok(())
}

/// Puts the rendered box on the screen at (x, y) for `seconds`, then takes it
/// down. It returns as soon as the box is mapped (Go's `ShowMessage`).
///
/// The box lives its full time whatever the task's context does (a task's
/// context is canceled the moment the task ends — the box must not vanish
/// with it), unless a new request or answer takes it down first.
pub fn show_message(_ctx: &Ctx, text: &str, seconds: i32, x: i32, y: i32) -> anyhow::Result<()> {
    let seconds = seconds.clamp(SAY_MIN_SEC, SAY_MAX_SEC);
    let img = render_message(text, SAY_FONT_PX);
    let display = th_config::display();
    let cx = th_x11::shared_connection(&display).map_err(|e| anyhow::anyhow!("{e}"))?;
    let conn = cx.conn();
    let root = cx.root();
    let sw = i32::from(cx.width());
    let sh = i32::from(cx.height());
    let (root_depth, root_visual) = {
        let s = cx.screen();
        (s.root_depth, s.root_visual)
    };
    let fw = img.w as i32;
    let fh = img.h as i32;
    if fw <= 0 || fh <= 0 {
        return Ok(());
    }
    let x = 0.max(x.min(sw - fw));
    let y = 0.max(y.min(sh - fh));
    let win = conn.generate_id().map_err(|e| anyhow::anyhow!("x11 id: {e}"))?;
    let aux = CreateWindowAux::new()
        .background_pixel(SAY_BG_PIXEL)
        .border_pixel(SAY_BORDER_PIXEL)
        .override_redirect(1u32)
        .event_mask(EventMask::EXPOSURE);
    conn.create_window(
        root_depth,
        win,
        root,
        x as i16,
        y as i16,
        fw as u16,
        fh as u16,
        0,
        WindowClass::COPY_FROM_PARENT,
        root_visual,
        &aux,
    )
    .map_err(|e| anyhow::anyhow!("create window: {e}"))?
    .check()
    .map_err(|e| anyhow::anyhow!("create window: {e}"))?;
    let _ = conn.change_property8(
        PropMode::REPLACE,
        win,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        b"thunderhead",
    );
    let gc = conn.generate_id().map_err(|e| anyhow::anyhow!("x11 id: {e}"))?;
    conn.create_gc(gc, win, &CreateGCAux::new())
        .map_err(|e| anyhow::anyhow!("create gc: {e}"))?
        .check()
        .map_err(|e| anyhow::anyhow!("create gc: {e}"))?;
    // ZPixmap: bits per pixel and scanline padding as the server's pixmap
    // format for this depth says (24 bpp = B,G,R per pixel; the length must be
    // exactly what the server expects or the connection desyncs).
    let pad = i32::from(conn.setup().bitmap_format_scanline_pad);
    let mut bpp = i32::from(root_depth);
    for f in &conn.setup().pixmap_formats {
        if f.depth == root_depth {
            bpp = i32::from(f.bits_per_pixel);
            break;
        }
    }
    let (data, row_bytes) = say_pixels(&img, bpp, pad);
    // Mapped first, then painted: the contents of a window that is not yet
    // mapped (or obscured) are undefined on the server — painted before
    // mapping, they are lost. Painted twice (the second time shortly after
    // mapping) to survive the map itself.
    conn.map_window(win)
        .map_err(|e| anyhow::anyhow!("map window: {e}"))?
        .check()
        .map_err(|e| anyhow::anyhow!("map window: {e}"))?;
    paint_say_window(&cx, win, gc, &data, fw, fh, row_bytes, root_depth)?;
    // The box is override-redirect: the window manager never focuses it, so
    // the focused window keeps the keyboard. One box at a time: the previous
    // answer is taken down before this one goes up.
    let gone = Arc::new((Mutex::new(false), Condvar::new()));
    {
        let mut slot = SAY.lock().unwrap_or_else(|e| e.into_inner());
        dismiss_say_locked(&mut slot);
        *slot = Some(SayBox { cx: cx.clone(), win, gone: gone.clone() });
    }
    let cx2 = cx.clone();
    let data = Arc::new(data);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        if *gone.0.lock().unwrap_or_else(|e| e.into_inner()) {
            return;
        }
        let _ = paint_say_window(&cx2, win, gc, &data, fw, fh, row_bytes, root_depth);
        let (lock, cvar) = &*gone;
        let deadline = Instant::now() + Duration::from_secs(seconds.max(0) as u64);
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        while !*g {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (guard, _) = cvar.wait_timeout(g, deadline - now).unwrap_or_else(|e| e.into_inner());
            g = guard;
        }
        if *g {
            return; // a new message or DismissMessage took it down
        }
        drop(g);
        let mut slot = SAY.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|b| b.win == win) {
            dismiss_say_locked(&mut slot);
        }
    });
    Ok(())
}

/// Draws a highlight box around a rectangle of the screen for the given
/// seconds: four thin override-redirect windows (its top, bottom, left and
/// right edges) over everything, never taking the focus, taken down by
/// themselves. It is how the engine shows where it sees a thing (Go's
/// `ShowBox`).
pub fn show_box(_ctx: &Ctx, r: Rect, seconds: i32) -> anyhow::Result<()> {
    let seconds = seconds.max(3);
    let display = th_config::display();
    let cx = th_x11::shared_connection(&display).map_err(|e| anyhow::anyhow!("{e}"))?;
    let conn = cx.conn();
    let root = cx.root();
    let sw = i32::from(cx.width());
    let sh = i32::from(cx.height());
    let (root_depth, root_visual) = {
        let s = cx.screen();
        (s.root_depth, s.root_visual)
    };
    let r = r.clamp(sw, sh);
    if r.is_empty() {
        return Ok(());
    }
    const THICK: i32 = 4;
    let edges = [
        Rect::new(r.x0, r.y0, r.x1, r.y0 + THICK),
        Rect::new(r.x0, r.y1 - THICK, r.x1, r.y1),
        Rect::new(r.x0, r.y0, r.x0 + THICK, r.y1),
        Rect::new(r.x1 - THICK, r.y0, r.x1, r.y1),
    ];
    let mut wins: Vec<Window> = Vec::new();
    for e in edges {
        if e.w() <= 0 || e.h() <= 0 {
            continue;
        }
        let Ok(win) = conn.generate_id() else {
            continue;
        };
        let aux = CreateWindowAux::new()
            .background_pixel(BOX_COLOUR_PIXEL)
            .override_redirect(1u32);
        let created = conn
            .create_window(
                root_depth,
                win,
                root,
                e.x0 as i16,
                e.y0 as i16,
                e.w() as u16,
                e.h() as u16,
                0,
                WindowClass::COPY_FROM_PARENT,
                root_visual,
                &aux,
            )
            .map(|c| c.check().is_ok())
            .unwrap_or(false);
        if !created {
            continue;
        }
        let _ = conn.change_property8(
            PropMode::REPLACE,
            win,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"thunderhead-box",
        );
        if !conn.map_window(win).map(|c| c.check().is_ok()).unwrap_or(false) {
            continue;
        }
        wins.push(win);
    }
    if wins.is_empty() {
        return Ok(());
    }
    // Override-redirect: the box never takes the focus.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(seconds.max(0) as u64));
        let conn = cx.conn();
        for w in wins {
            let _ = conn.unmap_window(w).map(|c| c.check());
            let _ = conn.destroy_window(w).map(|c| c.check());
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_text_breaks_at_word_bounds() {
        assert_eq!(wrap_text("hello world", 64), vec!["hello world".to_string()]);
        assert_eq!(wrap_text("aaa bbb ccc", 7), vec!["aaa bbb".to_string(), "ccc".to_string()]);
        // A word longer than the line stands alone.
        assert_eq!(wrap_text("abcdefghij x", 4), vec!["abcdefghij".to_string(), "x".to_string()]);
        // Paragraphs are kept apart; an empty text is one empty line.
        assert_eq!(wrap_text("a\n\nb", 64), vec!["a".to_string(), "".to_string(), "b".to_string()]);
        assert_eq!(wrap_text("", 64), vec!["".to_string()]);
        // Runs of spaces collapse, like Go's strings.Fields.
        assert_eq!(wrap_text("  a   b  ", 64), vec!["a b".to_string()]);
    }

    #[test]
    fn say_duration_is_bounded() {
        assert_eq!(say_duration(0), SAY_MIN_SEC);
        assert_eq!(say_duration(3), SAY_MIN_SEC);
        // 10 words * 0.8 + 0.5 = 8.5 → 8 s.
        assert_eq!(say_duration(10), 8);
        assert_eq!(say_duration(1000), SAY_MAX_SEC);
    }

    #[test]
    fn measure_and_render_the_box() {
        let (w, h) = measure_message("hello", SAY_FONT_PX);
        assert!(w >= 2 * SAY_PAD, "w = {w}");
        assert!(h >= 2 * SAY_PAD + 10, "h = {h}");
        let (w2, h2) = measure_message("hello\nworld", SAY_FONT_PX);
        assert_eq!(w2, w);
        assert!(h2 > h, "two lines are taller: {h2} vs {h}");

        let img = render_message("hello", SAY_FONT_PX);
        assert_eq!(img.w as i32, w);
        assert_eq!(img.h as i32, h);
        // Dark surface inside, amber border on the edge.
        assert_eq!(img.at(0, 0), SAY_BORDER);
        assert_eq!(img.at(w - 1, h - 1), SAY_BORDER);
        assert_eq!(img.at(3, 3), SAY_BG);
        assert_eq!(img.at(w / 2, h - 4), SAY_BG);
        // The text drew light pixels inside the box.
        let mut light = 0;
        for y in 0..h {
            for x in 0..w {
                let p = img.at(x, y);
                if p[0] > 0x80 && p[1] > 0x80 && p[2] > 0x80 {
                    light += 1;
                }
            }
        }
        assert!(light > 20, "the text was drawn ({light} light pixels)");
    }

    #[test]
    fn say_pixels_are_bgrx_rows() {
        let mut img = Frame::new(2, 2);
        img.set(0, 0, [10, 20, 30, 255]);
        img.set(1, 1, [40, 50, 60, 255]);
        let (data, row_bytes) = say_pixels(&img, 32, 32);
        assert_eq!(row_bytes, 8);
        assert_eq!(data.len(), 16, "two rows of 8 bytes, padded to a multiple of 4");
        assert_eq!(&data[0..4], &[30, 20, 10, 0], "B,G,R,0 little-endian");
        assert_eq!(&data[12..16], &[60, 50, 40, 0]);
        // A 24 bpp server packs three bytes per pixel.
        let (data, row_bytes) = say_pixels(&img, 24, 32);
        assert_eq!(row_bytes, 8);
        assert_eq!(&data[0..3], &[30, 20, 10]);
        assert_eq!(&data[11..14], &[60, 50, 40], "pixel (1,1) at row 1, column 1");
    }

    #[test]
    fn dismiss_without_a_box_is_a_no_op() {
        dismiss_message();
        assert!(SAY.lock().unwrap_or_else(|e| e.into_inner()).is_none());
    }
}

#[cfg(test)]
mod workday_say_tests {
    use super::*;

    /// The answer box on the desktop does not outstay its welcome.
    ///
    /// Go: `TestAnswerBoxDurationIsBounded` (workday_fixes_test.go).
    #[test]
    fn test_answer_box_duration_is_bounded() {
        let got = say_duration(1);
        assert_eq!(got, SAY_MIN_SEC, "sayDuration(1) = {got}, want the minimum {SAY_MIN_SEC}");
        let got = say_duration(200);
        assert_eq!(
            got, SAY_MAX_SEC,
            "sayDuration(200) = {got}, want the cap {SAY_MAX_SEC} (a long report must not cover the next step for half a minute)"
        );
        for n in [3, 10, 40] {
            let got = say_duration(n);
            assert!(
                (SAY_MIN_SEC..=SAY_MAX_SEC).contains(&got),
                "sayDuration({n}) = {got}, outside [{SAY_MIN_SEC},{SAY_MAX_SEC}]"
            );
        }
        // Taking down a box that is not up is harmless.
        dismiss_message();
        dismiss_message();
    }
}
