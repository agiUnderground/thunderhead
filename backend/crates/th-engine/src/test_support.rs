//! Shared test harness for the ported Go test suite.
//!
//! The Go tests of `concept-space/v1` share one set of helpers: an in-memory
//! concept space, a synthetic XFCE-like screen drawn in pixels, a fake
//! reporter and actuator, an advanceable frame source, and text rendering
//! with a real font. This module ports them (Go's `conceptspace_test.go`
//! harness, `synth_test.go`, `recognition_test.go`'s `renderReadText` /
//! `fontFile` and `r4c_fixes_test.go`'s `drawTextAt`) and the core Go test
//! suite of `conceptspace_test.go`, with the same names (snake_case) and
//! the same assertions.
//!
//! Run them with `cargo test -p th-engine --lib test_` (each test calls
//! `init_test_scale()`, which applies the Go suite's `waitScale` of 0.25
//! unless `TH_LIVE_URL` is set; `TH_TEST_TIME_SCALE` overrides the factor).
//! `test_runner_menu_never_appears` lowers the global wait scale for its own
//! duration (as Go's `setWaitScale` does), so prefer `--test-threads=1` when
//! timing-sensitive tests run alongside it.

#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use serde_json::{Map, Value, json};

use crate::*;

// ---------------------------------------------------------------------------
// The embedded test font
// ---------------------------------------------------------------------------

/// The engine's own font (JetBrains Mono), embedded: the Go tests' synthetic
/// screens draw text with a real font so the readers are tested against
/// glyphs they did not draw with the reference bank.
const TEST_FONT: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

// ---------------------------------------------------------------------------
// The tests' wait scale (Go: `testscale_test.go`)
// ---------------------------------------------------------------------------

/// Applies the tests' wait scale the first time it is called (Go does this
/// in the package `init`: `waitScale = 0.25` unless `TH_LIVE_URL` is set,
/// and `TH_TEST_TIME_SCALE` overrides the factor). Rust has no package init,
/// so every test calls this (or one of the helpers that do).
pub fn init_test_scale() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        crash_handler::install();
        if std::env::var("TH_LIVE_URL")
            .map(|v| !v.is_empty())
            .unwrap_or(false)
        {
            return;
        }
        let mut scale = 0.25f64;
        if let Ok(v) = std::env::var("TH_TEST_TIME_SCALE") {
            if let Ok(f) = v.parse::<f64>() {
                if f > 0.0 {
                    scale = f;
                }
            }
        }
        set_wait_scale(scale);
    });
}

/// Lowers the wait scale for one test and restores the suite's factor when
/// the guard is dropped (Go's `setWaitScale(t, s)`).
pub struct WaitScaleGuard {
    old: f64,
}

impl WaitScaleGuard {
    /// Sets the wait scale to `s`, returning a guard that restores the old one.
    pub fn new(s: f64) -> WaitScaleGuard {
        init_test_scale();
        let old = wait_scale();
        set_wait_scale(s);
        WaitScaleGuard { old }
    }
}

impl Drop for WaitScaleGuard {
    fn drop(&mut self) {
        set_wait_scale(self.old);
    }
}

// ---------------------------------------------------------------------------
// Colours used by the synthetic screens (Go: synth_test.go vars)
// ---------------------------------------------------------------------------

/// The panel's light face.
pub const PANEL_COLOR: [u8; 4] = [0xf6, 0xf5, 0xf4, 255];
/// The panel's bottom border row.
pub const BORDER_COLOR: [u8; 4] = [0xb2, 0xac, 0xa6, 255];
/// The applications button's blue icon.
pub const ICON_BLUE: [u8; 4] = [0x00, 0xaa, 0xde, 255];
/// The dark mark inside the applications icon.
pub const ICON_DARK: [u8; 4] = [0x07, 0x0c, 0x0f, 255];
/// Text-like dark bars and menu words.
pub const TEXT_DARK: [u8; 4] = [0x22, 0x22, 0x22, 255];
/// Systray blocks.
pub const GREY_BLOCK: [u8; 4] = [0xad, 0xac, 0xab, 255];
/// A popup menu's face.
pub const MENU_COLOR: [u8; 4] = [0xf7, 0xf7, 0xf7, 255];
/// A window's body.
pub const WINDOW_BODY: [u8; 4] = [0xf0, 0xf0, 0xf0, 255];
/// A window's header bar.
pub const WINDOW_HEADER: [u8; 4] = [0xc4, 0xc4, 0xc4, 255];
/// A window button's face.
pub const BUTTON_FACE: [u8; 4] = [0xe4, 0xe4, 0xe4, 255];
/// Light text on the dark desktop.
pub const LIGHT_TEXT: [u8; 4] = [0xdc, 0xdc, 0xdc, 255];
/// A desktop icon's outer colour.
pub const GREEN: [u8; 4] = [0x30, 0xb0, 0x50, 255];
/// A desktop icon's inner colour.
pub const ORANGE: [u8; 4] = [0xf0, 0x90, 0x20, 255];
/// A dock launcher's colour.
pub const RED: [u8; 4] = [0xe0, 0x20, 0x20, 255];

// ---------------------------------------------------------------------------
// The synthetic screen (Go: synth_test.go)
// ---------------------------------------------------------------------------

/// A simplified XFCE-like screen: black desktop, a light top panel with an
/// applications button (blue icon, dark text blocks, arrow) at the left and
/// grey systray blocks at the right.
pub struct SynthScreen {
    pub img: Frame,
}

/// A new synthetic screen of `w`×`h` (black desktop).
pub fn new_synth_screen(w: u32, h: u32) -> SynthScreen {
    SynthScreen {
        img: Frame::filled(w, h, [0, 0, 0, 255]),
    }
}

/// Fills `r` on `img` with `c`, clipped to the frame (Go's `fill`).
pub fn fill(img: &mut Frame, r: Rect, c: [u8; 4]) {
    let x0 = r.x0.max(0);
    let y0 = r.y0.max(0);
    let x1 = r.x1.min(img.w as i32);
    let y1 = r.y1.min(img.h as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    for y in y0..y1 {
        for x in x0..x1 {
            img.set(x, y, c);
        }
    }
}

impl SynthScreen {
    /// Draws a 27px top panel with a border row.
    pub fn with_panel(mut self) -> Self {
        fill(&mut self.img, Rect::new(0, 0, 1920, 26), PANEL_COLOR);
        fill(&mut self.img, Rect::new(0, 26, 1920, 27), BORDER_COLOR);
        self
    }

    /// Draws the icon, a text-like run of dark blocks and an arrow.
    pub fn with_applications_button(mut self) -> Self {
        fill(&mut self.img, Rect::new(2, 5, 16, 21), ICON_BLUE);
        fill(&mut self.img, Rect::new(6, 12, 13, 15), ICON_DARK);
        for i in 0..12 {
            let x = 17 + i * 7;
            fill(&mut self.img, Rect::new(x, 8, x + 4, 20), TEXT_DARK);
        }
        fill(&mut self.img, Rect::new(99, 8, 103, 12), TEXT_DARK);
        fill(&mut self.img, Rect::new(104, 8, 108, 17), GREY_BLOCK);
        self
    }

    /// Draws grey blocks at the right end of the panel.
    pub fn with_systray(mut self) -> Self {
        fill(&mut self.img, Rect::new(1615, 0, 1646, 27), GREY_BLOCK);
        fill(&mut self.img, Rect::new(1666, 0, 1696, 27), GREY_BLOCK);
        self
    }

    /// Draws a popup menu below the button.
    pub fn with_menu(mut self) -> Self {
        fill(&mut self.img, Rect::new(0, 27, 500, 527), MENU_COLOR);
        fill(
            &mut self.img,
            Rect::new(20, 60, 200, 90),
            [0x34, 0x65, 0xa4, 255],
        );
        for i in 0..8 {
            let y = 120 + i * 40;
            fill(&mut self.img, Rect::new(20, y, 34, y + 14), ICON_BLUE);
            // text-like bars, 10px tall
            fill(&mut self.img, Rect::new(44, y + 2, 220, y + 12), TEXT_DARK);
        }
        self
    }

    /// Draws the applications menu below the applications button.
    pub fn with_open_menu(mut self) -> Self {
        draw_menu(&mut self.img, Rect::new(0, 27, 170, 300));
        self
    }

    /// Draws a window with a header, a title and window buttons at the right
    /// end of the header; the close button is the rightmost.
    pub fn with_window(mut self, r: Rect) -> Self {
        fill(&mut self.img, r, WINDOW_BODY);
        fill(
            &mut self.img,
            Rect::new(r.x0, r.y0, r.x1, r.y0 + 28),
            WINDOW_HEADER,
        );
        for i in 0..6 {
            // title text
            let x = r.x0 + 12 + i * 7;
            fill(
                &mut self.img,
                Rect::new(x, r.y0 + 9, x + 4, r.y0 + 20),
                TEXT_DARK,
            );
        }
        // three buttons: minimize, maximize, close (rightmost), each with a glyph
        for (i, bx) in [r.x1 - 96, r.x1 - 64, r.x1 - 32].into_iter().enumerate() {
            fill(
                &mut self.img,
                Rect::new(bx, r.y0 + 2, bx + 28, r.y0 + 26),
                BUTTON_FACE,
            );
            let (gx, gy) = (bx + 9, r.y0 + 9);
            match i {
                0 => {
                    fill(
                        &mut self.img,
                        Rect::new(gx, gy + 8, gx + 10, gy + 10),
                        TEXT_DARK,
                    );
                }
                1 => {
                    fill(&mut self.img, Rect::new(gx, gy, gx + 10, gy + 2), TEXT_DARK);
                    fill(
                        &mut self.img,
                        Rect::new(gx, gy + 8, gx + 10, gy + 10),
                        TEXT_DARK,
                    );
                    fill(&mut self.img, Rect::new(gx, gy, gx + 2, gy + 10), TEXT_DARK);
                    fill(
                        &mut self.img,
                        Rect::new(gx + 8, gy, gx + 10, gy + 10),
                        TEXT_DARK,
                    );
                }
                _ => {
                    for d in 0..10 {
                        // an "x"
                        fill(
                            &mut self.img,
                            Rect::new(gx + d, gy + d, gx + d + 1, gy + d + 1),
                            TEXT_DARK,
                        );
                        fill(
                            &mut self.img,
                            Rect::new(gx + 9 - d, gy + d, gx + 10 - d, gy + d + 1),
                            TEXT_DARK,
                        );
                    }
                }
            }
        }
        self
    }

    /// Draws a colourful icon with its name below it.
    pub fn with_desktop_icon(mut self, r: Rect) -> Self {
        fill(&mut self.img, r, GREEN);
        fill(
            &mut self.img,
            Rect::new(r.x0 + 8, r.y0 + 8, r.x1 - 8, r.y1 - 8),
            ORANGE,
        );
        for i in 0..4 {
            // the icon's name, light text on the dark desktop
            let x = r.x0 + i * 12;
            fill(
                &mut self.img,
                Rect::new(x, r.y1 + 4, x + 8, r.y1 + 15),
                LIGHT_TEXT,
            );
        }
        self
    }
}

/// Paints a popup: a light panel with a left column of small icons and rows
/// of text-like bars, like an application menu (Go's `drawMenu`).
pub fn draw_menu(img: &mut Frame, r: Rect) {
    fill(img, r, MENU_COLOR);
    let mut i = 0;
    while r.y0 + 60 + i * 26 < r.y1 - 20 {
        let y = r.y0 + 60 + i * 26;
        fill(img, Rect::new(r.x0 + 8, y, r.x0 + 22, y + 14), ICON_BLUE);
        fill(
            img,
            Rect::new(r.x0 + 28, y + 2, r.x0 + 28 + 60 + (i % 3) * 12, y + 12),
            TEXT_DARK,
        );
        i += 1;
    }
}

// ---------------------------------------------------------------------------
// Drawing text (Go: r4c_fixes_test.go's `drawTextAt` and recognition_test.go's
// `renderReadText`)
// ---------------------------------------------------------------------------

/// Draws `text` into `img` with the embedded font at an em size of `size`
/// pixels, its baseline starting at (`x`, `baseline`), blended from `color`
/// by glyph coverage (Go's `drawTextAt(t, img, text, size, x, baseline,
/// src)`; the Go tests use DejaVu, this crate embeds JetBrains Mono).
/// A negative `x` is taken as an offset from the right edge (`-x - width`).
pub fn draw_text_at(img: &mut Frame, text: &str, size: f32, x: i32, baseline: i32, color: [u8; 4]) {
    let Ok(font) = FontArc::try_from_vec(wd_font()) else {
        return;
    };
    // The em is `size` pixels (Go: opentype FaceOptions{Size: size, DPI: 72}):
    // ab_glyph's PxScale is the text height, so scale by height/em.
    let em = font.units_per_em().unwrap_or(1000.0).max(1.0);
    let height = {
        let h = font.height_unscaled();
        if h > 0.0 { h } else { 1.0 }
    };
    let scale = PxScale::from(size * height / em);
    let scaled = font.as_scaled(scale);
    let mut pen_x = x as f32;
    if x < 0 {
        let width: f32 = text
            .chars()
            .map(|c| scaled.h_advance(font.glyph_id(c)))
            .sum();
        pen_x = -x as f32 - width;
    }
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if let Some(p) = prev {
            pen_x += scaled.kern(font.glyph_id(p), font.glyph_id(c));
        }
        let id = font.glyph_id(c);
        if id.0 != 0 {
            let glyph = id.with_scale_and_position(scale, point(pen_x, baseline as f32));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                let (bx, by) = (bounds.min.x as i32, bounds.min.y as i32);
                outlined.draw(|gx, gy, coverage| {
                    let px = bx + gx as i32;
                    let py = by + gy as i32;
                    if !img.contains(px, py) {
                        return;
                    }
                    let a = coverage.clamp(0.0, 1.0);
                    let dst = img.at(px, py);
                    let mix = |s: u8, d: u8| -> u8 {
                        (s as f32 * a + d as f32 * (1.0 - a))
                            .round()
                            .clamp(0.0, 255.0) as u8
                    };
                    img.set(
                        px,
                        py,
                        [
                            mix(color[0], dst[0]),
                            mix(color[1], dst[1]),
                            mix(color[2], dst[2]),
                            255,
                        ],
                    );
                });
            }
            pen_x += scaled.h_advance(id);
        }
        prev = Some(c);
    }
}

/// Draws `text` at (`x`, `y`) with the embedded monospace font, the way Go's
/// `drawPageText` does: `y` is the top of the line, the baseline sits one
/// ascent below it, the ink is `color`, and the box around the line is
/// returned. (The other agents' `draw_page_text(img, raw, px, col, text, x, y)`
/// draws with a given font's bytes.)
pub fn draw_page_text_embedded(
    img: &mut Frame,
    text: &str,
    size: f32,
    color: [u8; 4],
    x: i32,
    y: i32,
) -> Rect {
    let Ok(font) = FontArc::try_from_vec(TEST_FONT.to_vec()) else {
        return Rect::default();
    };
    let em = font.units_per_em().unwrap_or(1000.0).max(1.0);
    let height = {
        let h = font.height_unscaled();
        if h > 0.0 { h } else { 1.0 }
    };
    let scale = PxScale::from(size * height / em);
    let scaled = font.as_scaled(scale);
    let ascent = scaled.ascent().ceil() as i32;
    let width: f32 = text
        .chars()
        .map(|c| scaled.h_advance(font.glyph_id(c)))
        .sum();
    draw_text_at(img, text, size, x, y + ascent, color);
    Rect::new(x, y, x + width.ceil() as i32, y + ascent + 4)
}

/// The regular sans font the page-rendering tests draw with (Go's
/// `widePageFont`: DejaVuSans, else LiberationSans-Regular, else the bold
/// sans font the crash-page tests use). `None` when none is installed.
pub fn wide_page_font() -> Option<Vec<u8>> {
    for p in [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
    ] {
        if let Some(raw) = font_file(p)
            && !raw.is_empty()
        {
            return Some(raw);
        }
    }
    crash_page_test_font()
}

/// Draws `text` at (`x`, `y`) with the given font bytes the way Go's
/// `drawPageText` does: `y` is the top of the line, the baseline sits one
/// ascent below it, the ink is `color`, and the box around the line is
/// returned.
pub fn draw_page_text_font(
    img: &mut Frame,
    raw: &[u8],
    text: &str,
    size: f32,
    color: [u8; 4],
    x: i32,
    y: i32,
) -> Rect {
    let Ok(font) = FontArc::try_from_vec(raw.to_vec()) else {
        return Rect::default();
    };
    let em = font.units_per_em().unwrap_or(1000.0).max(1.0);
    let height = {
        let h = font.height_unscaled();
        if h > 0.0 { h } else { 1.0 }
    };
    let scale = PxScale::from(size * height / em);
    let scaled = font.as_scaled(scale);
    let ascent = scaled.ascent().ceil() as i32;
    let width: f32 = text
        .chars()
        .map(|c| scaled.h_advance(font.glyph_id(c)))
        .sum();
    draw_text_at_with(img, &font, scale, text, x, y + ascent, color);
    Rect::new(x, y, x + width.ceil() as i32, y + ascent + 4)
}

/// Draws `text` at (`x`, `y`) with the given font bytes (Go's
/// `drawPageText(t, raw, img, px, col, text, x, y)` from wide_page_test.go):
/// `y` is the top of the line, the baseline sits one ascent below it, the ink
/// is `color`, and the box around the line is returned.
pub fn draw_page_text(img: &mut Frame, raw: &[u8], px: i32, col: [u8; 4], text: &str, x: i32, y: i32) -> Rect {
    let Ok(font) = FontArc::try_from_vec(raw.to_vec()) else {
        return Rect::default();
    };
    let em = font.units_per_em().unwrap_or(1000.0).max(1.0);
    let height = {
        let h = font.height_unscaled();
        if h > 0.0 { h } else { 1.0 }
    };
    let scale = PxScale::from(px as f32 * height / em);
    let scaled = font.as_scaled(scale);
    let ascent = scaled.ascent().ceil() as i32;
    let width: f32 = text.chars().map(|c| scaled.h_advance(font.glyph_id(c))).sum();
    draw_text_at_with(img, &font, scale, text, x, y + ascent, col);
    Rect::new(x, y, x + width.ceil() as i32, y + ascent + 4)
}

/// Draws `text` with an already parsed font (the shared body of
/// [`draw_text_at`] and [`draw_page_text_font`]).
fn draw_text_at_with(
    img: &mut Frame,
    font: &FontArc,
    scale: PxScale,
    text: &str,
    x: i32,
    baseline: i32,
    color: [u8; 4],
) {
    let scaled = font.as_scaled(scale);
    // Go's `font.Drawer` sums the glyph advances only — it does not kern
    // (`font.Face` has no kerning). ab_glyph's `kern` would shift kerned pairs
    // by up to ~1.5 px (e.g. "w." at 16 px) against Go's layout: the same
    // line drawn here must place its glyphs where Go's drawPageText does.
    let mut pen_x = x as f32;
    for c in text.chars() {
        let id = font.glyph_id(c);
        if id.0 != 0 {
            let glyph = id.with_scale_and_position(scale, point(pen_x, baseline as f32));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                let (bx, by) = (bounds.min.x as i32, bounds.min.y as i32);
                outlined.draw(|gx, gy, coverage| {
                    let px = bx + gx as i32;
                    let py = by + gy as i32;
                    if !img.contains(px, py) {
                        return;
                    }
                    let a = coverage.clamp(0.0, 1.0);
                    let dst = img.at(px, py);
                    let mix = |s: u8, d: u8| -> u8 {
                        (s as f32 * a + d as f32 * (1.0 - a))
                            .round()
                            .clamp(0.0, 255.0) as u8
                    };
                    img.set(
                        px,
                        py,
                        [
                            mix(color[0], dst[0]),
                            mix(color[1], dst[1]),
                            mix(color[2], dst[2]),
                            255,
                        ],
                    );
                });
            }
            pen_x += scaled.h_advance(id);
        }
    }
}

/// The font's bytes, or `None` when the machine has no such font (Go's
/// `fontFile(t, path)` skips the test then; the ported tests return early).
pub fn font_file(path: &str) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

/// Draws text black on white at a pixel size into a 1400×90 frame and
/// returns the frame and a box around the drawn line (the drawing part of
/// Go's `renderReadText`).
pub fn render_text_frame(raw: &[u8], px: i32, text: &str) -> Option<(Frame, Rect)> {
    let font = FontArc::try_from_vec(raw.to_vec()).ok()?;
    let em = font.units_per_em().unwrap_or(1000.0).max(1.0);
    let height = {
        let h = font.height_unscaled();
        if h > 0.0 { h } else { 1.0 }
    };
    let scale = PxScale::from(px as f32 * height / em);
    let scaled = font.as_scaled(scale);
    let ascent = scaled.ascent().ceil() as i32;
    let (w, h) = (1400u32, 90u32);
    let mut img = Frame::filled(w, h, [0xff, 0xff, 0xff, 0xff]);
    // Draw the line at (20, 25 + ascent) with the same coverage compositing
    // as Go's font.Drawer (black over white).
    let mut pen_x = 20.0f32;
    let baseline = (25 + ascent) as f32;
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if let Some(p) = prev {
            pen_x += scaled.kern(font.glyph_id(p), font.glyph_id(c));
        }
        let id = font.glyph_id(c);
        if id.0 != 0 {
            let glyph = id.with_scale_and_position(scale, point(pen_x, baseline));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                let (bx, by) = (bounds.min.x as i32, bounds.min.y as i32);
                outlined.draw(|gx, gy, coverage| {
                    let x = bx + gx as i32;
                    let y = by + gy as i32;
                    if !img.contains(x, y) {
                        return;
                    }
                    let v = (255.0 * (1.0 - coverage.clamp(0.0, 1.0)))
                        .round()
                        .clamp(0.0, 255.0) as u8;
                    img.set(x, y, [v, v, v, 255]);
                });
            }
            pen_x += scaled.h_advance(id);
        }
        prev = Some(c);
    }
    let width = (pen_x - 20.0).ceil() as i32;
    let box_ = Rect::new(12, 15, (20 + width + 12).min(1400), 75);
    Some((img, box_))
}

/// Draws text black on white at a pixel size into a 1400×90 frame and
/// returns the observation and a box around the drawn line (Go's
/// `renderReadText(t, raw, px, text)`).
pub fn render_read_text(raw: &[u8], px: i32, text: &str) -> Option<(Arc<Observation>, Rect)> {
    let (img, box_) = render_text_frame(raw, px, text)?;
    Some((Observation::new_shared(1, Some(Arc::new(img)), None), box_))
}

// ---------------------------------------------------------------------------
// Test spaces and probers (Go: conceptspace_test.go harness)
// ---------------------------------------------------------------------------

/// Opens an in-memory space without writing the seeded catalog to the
/// throwaway database (tests never read it back: the graph is in memory).
/// Go: `openTestSpace(env)`.
pub fn open_test_space(env: &str) -> anyhow::Result<Arc<Space>> {
    let store = open_sqlite_store_shared(":memory:")?;
    match Space::new_space_with(Some(store.clone()), env, default_config(), false) {
        Ok(s) => Ok(s),
        Err(err) => {
            let _ = store.close();
            Err(err)
        }
    }
}

/// Builds an in-memory space (Go's `newTestSpace(t)`; the in-memory store is
/// dropped with the space).
pub fn new_test_space() -> Arc<Space> {
    init_test_scale();
    match open_test_space("1920x1080") {
        Ok(s) => s,
        Err(err) => panic!("open space: {err}"),
    }
}

/// Runs a prober with an instrumented pixel reader (Go's `probe`).
pub fn probe(p: &dyn Prober, obs: &Arc<Observation>, scope: Scope) -> Vec<Evidence> {
    let px = Pixels::new(obs.clone(), p.id());
    match p.probe(&Ctx::background(), obs, &px, &scope) {
        Ok(evs) => evs,
        Err(err) => panic!("{}: {err}", p.id()),
    }
}

/// The edge `from -rel-> to` of the graph (Go's `mustEdge`).
pub fn must_edge(s: &Space, from: &str, rel: &str, to: &str) -> Arc<Edge> {
    for e in s.graph().out(from, rel) {
        if e.to == to {
            return e;
        }
    }
    panic!("edge {from}-{rel}->{to} not found");
}

/// Whether `list` holds `want` (Go's `containsString`).
pub fn contains_string(list: &[String], want: &str) -> bool {
    list.iter().any(|s| s == want)
}

/// Sets the `maxMs` of every expectation edge of `from` (the Go tests shorten
/// the expectation window so a missed menu is waited out quickly).
pub fn set_expect_max_ms(s: &Space, from: &str, max_ms: f64) {
    for e in s.graph().out(from, REL_EXPECT) {
        s.graph().update_edge(&e.id, |e| {
            e.meta.insert("maxMs".to_string(), json!(max_ms));
        });
    }
}

/// A capture function over a [`FrameSource`] (Go: `Capture: src.capture`).
pub type CaptureFn = Arc<dyn Fn(&Ctx) -> anyhow::Result<Arc<Frame>> + Send + Sync>;

/// The capture function of `src`.
pub fn frame_capture(src: &Arc<FrameSource>) -> CaptureFn {
    let s = src.clone();
    Arc::new(move |ctx| s.capture(ctx))
}

/// A capture function that always serves `img`.
pub fn still_capture(img: Arc<Frame>) -> CaptureFn {
    Arc::new(move |_ctx| Ok(img.clone()))
}

// ---------------------------------------------------------------------------
// The fake reporter (Go: `fakeReporter`)
// ---------------------------------------------------------------------------

/// Captures the host reporting contract (Go's `fakeReporter`).
#[derive(Default)]
pub struct FakeReporter {
    status: Mutex<String>,
    message: Mutex<String>,
    detail: Mutex<String>,
    subtasks: Mutex<HashMap<i32, String>>,
    snaps: Mutex<Vec<Snapshot>>,
}

impl FakeReporter {
    /// A new, empty reporter.
    pub fn new() -> Arc<FakeReporter> {
        Arc::new(FakeReporter::default())
    }
    /// The last task status reported.
    pub fn status(&self) -> String {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// The last task message reported.
    pub fn message(&self) -> String {
        self.message
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// The terminal detail (the message of the terminal status).
    pub fn detail(&self) -> String {
        self.detail
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// The subtasks by id.
    pub fn subtasks(&self) -> HashMap<i32, String> {
        self.subtasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// The concept-space snapshots emitted.
    pub fn snaps(&self) -> Vec<Snapshot> {
        self.snaps.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Reporter for FakeReporter {
    /// Mirrors the host: a terminal message is the reason/detail.
    fn update_task_status(&self, _task_id: &str, status: &str, message: &str) {
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = status.to_string();
        *self.message.lock().unwrap_or_else(|e| e.into_inner()) = message.to_string();
        if status == STATUS_COMPLETED || status == STATUS_BROKEN || status == STATUS_CANCELED {
            *self.detail.lock().unwrap_or_else(|e| e.into_inner()) = message.to_string();
        }
    }
    fn update_subtask(
        &self,
        _task_id: &str,
        subtask_id: i32,
        description: &str,
        _is_active: bool,
        _actions: Option<Vec<Map<String, Value>>>,
    ) {
        self.subtasks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(subtask_id, description.to_string());
    }
    fn update_action(
        &self,
        _task_id: &str,
        _subtask_id: i32,
        _action_index: i32,
        _action: Map<String, Value>,
    ) {
    }
    fn emit(&self, update_type: &str, data: Value) {
        if update_type == "conceptSpace" {
            if let Ok(snap) = serde_json::from_value::<Snapshot>(data) {
                self.snaps
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(snap);
            }
        }
    }
    fn add_tokens(&self, _tokens: i64) {}
    fn get_user_assist(&self, _task_id: &str) -> Option<String> {
        None
    }
    fn cleanup_user_assist(&self, _task_id: &str) {}
}

// ---------------------------------------------------------------------------
// The fake actuator (Go: `fakeActuator`)
// ---------------------------------------------------------------------------

/// Records the actions sent to the desktop (Go's `fakeActuator`).
#[derive(Default)]
pub struct FakeActuator {
    advance: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    clicks: Mutex<Vec<(i32, i32)>>,
    right_clicks: Mutex<Vec<(i32, i32)>>,
    double_clicks: Mutex<Vec<(i32, i32)>>,
    keys: Mutex<Vec<String>>,
    moves: Mutex<Vec<(i32, i32)>>,
    typed: Mutex<Vec<String>>,
    drags: Mutex<Vec<[i32; 4]>>,
    commands: Mutex<Vec<String>>,
    err: Mutex<Option<String>>,
}

impl FakeActuator {
    /// A new actuator recording everything.
    pub fn new() -> Arc<FakeActuator> {
        Arc::new(FakeActuator::default())
    }
    /// Sets the function called on every action (advances the fake screen).
    pub fn set_advance(&self, f: impl Fn() + Send + Sync + 'static) {
        *self.advance.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(f));
    }
    /// Makes every action fail with `msg` (Go's `err` field).
    pub fn set_err(&self, msg: &str) {
        *self.err.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg.to_string());
    }
    fn adv(&self) {
        let f = self
            .advance
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(f) = f {
            f();
        }
    }
    fn fail(&self) -> anyhow::Result<()> {
        match self.err.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            Some(msg) => Err(anyhow::anyhow!("{msg}")),
            None => Ok(()),
        }
    }
    /// The left clicks recorded.
    pub fn clicks(&self) -> Vec<(i32, i32)> {
        self.clicks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// The right clicks recorded.
    pub fn right_clicks(&self) -> Vec<(i32, i32)> {
        self.right_clicks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// The double clicks recorded.
    pub fn double_clicks(&self) -> Vec<(i32, i32)> {
        self.double_clicks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// The keys recorded ("mod+mod+key").
    pub fn keys(&self) -> Vec<String> {
        self.keys.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// The cursor moves recorded.
    pub fn moves(&self) -> Vec<(i32, i32)> {
        self.moves.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// The typed texts recorded.
    pub fn typed(&self) -> Vec<String> {
        self.typed.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// The drags recorded.
    pub fn drags(&self) -> Vec<[i32; 4]> {
        self.drags.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// The commands recorded.
    pub fn commands(&self) -> Vec<String> {
        self.commands
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Actuator for FakeActuator {
    fn click(&self, _ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.clicks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((x, y));
        self.adv();
        self.fail()
    }
    fn double_click(&self, _ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.double_clicks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((x, y));
        self.adv();
        self.fail()
    }
    fn right_click(&self, _ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.right_clicks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((x, y));
        self.adv();
        self.fail()
    }
    fn move_to(&self, _ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.moves
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((x, y));
        self.adv();
        self.fail()
    }
    fn type_text(&self, _ctx: &Ctx, text: &str) -> anyhow::Result<()> {
        self.typed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(text.to_string());
        self.fail()
    }
    fn tap_key(&self, _ctx: &Ctx, key: &str, mods: Option<&[String]>) -> anyhow::Result<()> {
        let mut parts: Vec<&str> = Vec::new();
        if let Some(m) = mods {
            for x in m {
                parts.push(x.as_str());
            }
        }
        parts.push(key);
        self.keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(parts.join("+"));
        self.adv();
        self.fail()
    }
    fn scroll(&self, _ctx: &Ctx, _x: i32, _y: i32, _amount: i32) -> anyhow::Result<()> {
        self.fail()
    }
    fn drag_to(&self, _ctx: &Ctx, x: i32, y: i32, to_x: i32, to_y: i32) -> anyhow::Result<()> {
        self.drags
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push([x, y, to_x, to_y]);
        self.adv();
        self.fail()
    }
    fn run(&self, _ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        self.commands
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(command.to_string());
        self.adv();
        self.fail()
    }
    fn run_sync(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        self.run(ctx, command)
    }
}

// ---------------------------------------------------------------------------
// The advanceable frame source (Go: `frameSource`)
// ---------------------------------------------------------------------------

/// Serves the current frame until the engine acts; acting advances to the
/// next frame (the screen changes only when something is done to it).
pub struct FrameSource {
    pub frames: Vec<Arc<Frame>>,
    acted: AtomicUsize,
}

impl FrameSource {
    /// A frame source over the given frames, starting at the first.
    pub fn new(frames: Vec<Arc<Frame>>) -> Arc<FrameSource> {
        Arc::new(FrameSource {
            frames,
            acted: AtomicUsize::new(0),
        })
    }
    /// The current frame (Go: `capture`).
    pub fn capture(&self, _ctx: &Ctx) -> anyhow::Result<Arc<Frame>> {
        if self.frames.is_empty() {
            anyhow::bail!("no frames");
        }
        let i = self.acted.load(Ordering::SeqCst).min(self.frames.len() - 1);
        Ok(self.frames[i].clone())
    }
    /// How many frames have been advanced past (Go: `src.acted`).
    pub fn acted_count(&self) -> usize {
        self.acted.load(Ordering::SeqCst)
    }
    /// Moves to the next frame (called by the fake actuator; Go: `advance`).
    pub fn advance(&self) {
        let a = self.acted.load(Ordering::SeqCst);
        if a + 1 < self.frames.len() {
            self.acted.store(a + 1, Ordering::SeqCst);
        }
    }
}

// ---------------------------------------------------------------------------
// Small helpers for the tests
// ---------------------------------------------------------------------------

/// A scope over `rect` with no anchor.
pub fn scope_rect(rect: Rect) -> Scope {
    Scope {
        rect,
        ..Scope::default()
    }
}

/// A scope over `rect` anchored on `anchor` (Go: `Scope{Rect: r, Anchor: e}`).
pub fn scope_anchor(rect: Rect, anchor: &Evidence) -> Scope {
    Scope {
        rect,
        anchor: Some(Arc::new(anchor.clone())),
        ..Scope::default()
    }
}

/// The string value of a param ("" when absent or not a string).
pub fn param_str(res: &Resolution, key: &str) -> String {
    res.params
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// The `mods` param of a resolution, as strings.
pub fn param_mods(res: &Resolution) -> Vec<String> {
    res.params
        .get("mods")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// The number of prototypes learned for `concept_id` (Go's
/// `s.prototypes[id]` length).
pub fn prototype_count(s: &Space, concept_id: &str) -> usize {
    s.lock_state()
        .prototypes
        .get(concept_id)
        .map(|v| v.len())
        .unwrap_or(0)
}

/// The runtime score recorded for `prober`/`concept` as (tp, fp).
pub fn runtime_score(s: &Space, prober: &str, concept: &str) -> (i32, i32) {
    let st = s.lock_state();
    match st.runtime.get(&score_key(prober, concept, "runtime")) {
        Some(sc) => (sc.tp, sc.fp),
        None => (0, 0),
    }
}

// ---------------------------------------------------------------------------
// conceptspace_test.go
// ---------------------------------------------------------------------------

#[test]
fn test_rect_geometry() {
    let a = Rect::new(0, 0, 10, 10);
    let b = Rect::new(5, 5, 15, 15);
    let got = a.iou(&b);
    assert!(got >= 0.14 && got <= 0.15, "IoU = {got}, want ~0.143");
    assert!(
        a.contains_rect(&Rect::new(1, 1, 9, 9)) && !a.contains_rect(&b),
        "ContainsRect wrong"
    );
    let (cx, _) = a.center();
    assert_eq!(cx, 5, "center x = {cx}");
}

#[test]
fn test_seed_graph() {
    let g = seed_graph();
    for id in [
        C_EXIST,
        "not-exist",
        "physical",
        "not-physical",
        "object",
        "something",
        "anything",
        "geo.dot",
        "geo.line",
        "geo.square",
        "geo.ring",
        "geo.triangle",
        "geo.rectangle",
        "action",
        "change",
        "time",
        "state",
        "information",
        "color",
        "probability",
        "number",
        "digit",
        C_PANEL,
        C_PANEL_BUTTON,
        C_APPLICATIONS_BUTTON,
        C_WINDOW,
        "desktop.window-header",
        "desktop.window-button.close",
        C_MENU,
        C_LABEL,
        C_ICON,
    ] {
        assert!(g.get(id).is_some(), "concept {id:?} missing");
    }
    // The window is defined the way the user described it.
    for (from, rel, to) in [
        (C_WINDOW, REL_REQUIRES, "desktop-environment"),
        (C_WINDOW, REL_REQUIRES, "linux"),
        (C_WINDOW, REL_REQUIRES, "computer"),
        (C_WINDOW, REL_HAS_SHAPE, "geo.rectangle"),
        (C_WINDOW, REL_HAS_SHAPE, "geo.square"),
        (C_WINDOW, REL_HAS_PART, "desktop.window-header"),
        ("desktop.window-header", REL_LOCATED, "rel.top"),
        (
            "desktop.window-header",
            REL_HAS_PART,
            "desktop.window-button",
        ),
        ("desktop.window-button.close", REL_LOCATED, "rel.right-end"),
    ] {
        let found = g.out(from, rel).iter().any(|e| e.to == to);
        assert!(found, "missing edge {from} -{rel}-> {to}");
    }
    assert!(
        g.is_a(C_APPLICATIONS_BUTTON, "desktop.button")
            && g.is_a(C_APPLICATIONS_BUTTON, "not-physical"),
        "applications button must be a button and not physical"
    );
    let reqs = g.requirements(C_APPLICATIONS_BUTTON);
    assert!(
        reqs.len() >= 6,
        "requirement chain too short: {}",
        reqs.len()
    );
    for i in 1..reqs.len() {
        assert!(
            reqs[i].p <= reqs[i - 1].p,
            "requirements must be ordered by probability: {} before {}",
            reqs[i - 1].p,
            reqs[i].p
        );
    }
    let anchors = g.anchor_concepts(C_APPLICATIONS_BUTTON);
    assert!(
        anchors.len() == 2 && anchors[0] == C_APPLICATIONS_BUTTON && anchors[1] == C_PANEL_BUTTON,
        "anchors = {anchors:?}"
    );
    let anchors = g.anchor_concepts("desktop.button");
    assert!(
        contains_string(&anchors, C_PANEL_BUTTON)
            && contains_string(&anchors, "desktop.window-button"),
        "general concept must borrow subclass probers: {anchors:?}"
    );
    for id in [
        "program",
        "process",
        "desktop.file-manager",
        "desktop.terminal",
        "desktop.web-browser",
        "desktop.launcher",
        "desktop.context-menu",
        "desktop.dropdown",
        "desktop.window-content",
        "desktop.window-title",
        "desktop.window-border",
        "desktop.dialog",
        "mouse",
        "mouse.button.left",
        "mouse.wheel",
        "coordinate",
        "background",
        "desktop.wallpaper",
        "state.running",
        "state.open",
        "state.closed",
        "act.open",
        "act.close",
        "act.minimize",
        "act.maximize",
        "act.right-click",
        "act.double-click",
        "act.drag",
        "act.scroll",
        "color.black",
        "color.white",
        "color.grey",
        "color.red",
        "color.blue",
    ] {
        assert!(g.get(id).is_some(), "concept {id:?} missing");
    }
    // A file manager is a program, a program needs an operating system and is
    // started by opening it; a running program is a process.
    assert!(
        g.is_a("desktop.file-manager", "program")
            && g.is_a("desktop.file-manager", "not-physical")
            && g.is_a("process", "not-physical"),
        "programs and processes must be linked into the concept space"
    );
    for (from, rel, to) in [
        ("program", REL_REQUIRES, "operating-system"),
        ("program", REL_AFFORDS, "act.open"),
        ("process", REL_REQUIRES, "program"),
        ("act.open", REL_MEANS, "act.click"),
        ("act.close", REL_MEANS, "act.key"),
        ("act.close", REL_MEANS, "act.click"),
        ("act.open", REL_CAUSES, "state.open"),
        ("act.close", REL_CAUSES, "state.closed"),
        ("act.click", REL_USES, "mouse.button.left"),
        ("act.right-click", REL_USES, "mouse.button.right"),
        ("act.scroll", REL_USES, "mouse.wheel"),
        ("mouse", REL_CAUSES, "desktop.cursor"),
        ("desktop.cursor", REL_HAS_COORDINATE, "coordinate"),
        ("desktop.context-menu", REL_IS_A, "desktop.menu"),
        ("desktop.window", REL_HAS_PART, "desktop.window-content"),
        (
            "desktop.window-header",
            REL_HAS_PART,
            "desktop.window-title",
        ),
        ("desktop", REL_IS_A, "background"),
        ("desktop.panel", REL_HAS_COLOR, "color.grey"),
        ("color.white", REL_IS_A, "color"),
    ] {
        let found = g.out(from, rel).iter().any(|e| e.to == to);
        assert!(found, "missing edge {from} -{rel}-> {to}");
    }
    if let Some(c) = g.get("color.red") {
        let rgb = c
            .attributes
            .get("rgb")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        assert_eq!(rgb, "#e02020", "color.red attributes = {:?}", c.attributes);
    } else {
        panic!("color.red missing");
    }
}

#[test]
fn test_panel_and_items_probers() {
    let img = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .with_systray()
        .img;
    let obs = Observation::new_shared(1, Some(Arc::new(img)), None);

    let panels = probe(&PanelProber, &obs, Scope::default());
    assert_eq!(panels.len(), 1, "panels = {panels:?}");
    assert!(
        panels[0].rect == Rect::new(0, 0, 1920, 27) && panels[0].conf >= 0.9,
        "panel = {:?}",
        panels[0]
    );

    let items = probe(
        &PanelItemsProber,
        &obs,
        scope_anchor(panels[0].rect, &panels[0]),
    );
    assert!(items.len() >= 3, "items = {items:?}");
    assert_eq!(
        items[0].rect,
        Rect::new(0, 0, 111, 27),
        "first item = {:?}",
        items[0].rect
    );

    let icons = probe(&IconProber, &obs, scope_anchor(items[0].rect, &items[0]));
    assert!(
        icons.len() == 1 && icons[0].conf >= 0.8,
        "icons = {icons:?}"
    );
    // A grey block is not a confident icon.
    for it in &items[1..] {
        if it.rect.x0 > 1500 {
            for e in probe(&IconProber, &obs, scope_anchor(it.rect, it)) {
                assert!(
                    e.conf <= 0.6,
                    "grey block should not be a confident icon: {e:?}"
                );
            }
        }
    }
    // Text is a run of glyph-like clusters, read from pixels only.
    let texts = probe(&TextProber, &obs, scope_anchor(items[0].rect, &items[0]));
    assert!(
        texts.len() == 1 && texts[0].detail_float("glyphs") >= 5.0 && texts[0].conf >= 0.7,
        "texts = {texts:?}"
    );
    match rect_from_details(&texts[0].details) {
        Some(cr) if cr.x0 >= 15 && cr.x1 <= 105 => {}
        got => panic!("text rect = {got:?} ({:?})", texts[0].details),
    }
}

#[test]
fn test_regions_prober_finds_window_and_probes_few_pixels() {
    let mut img = new_synth_screen(1920, 1080).img;
    // a window: uniform grey rectangle in the middle of the black desktop
    fill(
        &mut img,
        Rect::new(400, 200, 1200, 800),
        [0xe8, 0xe8, 0xe8, 255],
    );
    let obs = Observation::new_shared(1, Some(Arc::new(img)), None);
    let evs = probe(&RegionsProber, &obs, Scope::default());
    let want = Rect::new(400, 200, 1200, 800);
    let found = evs
        .iter()
        .any(|e| e.concept_id == "desktop.window" && e.rect.iou(&want) > 0.85);
    assert!(found, "window not found: {evs:?}");
    // Sparse probing: far fewer pixels than the frame holds.
    let reads = obs.pixels_probed();
    assert!(
        reads <= 1920 * 1080 / 50,
        "regions prober read {reads} pixels, want < 2% of the frame"
    );
}

#[test]
fn test_menu_prober_sequential_confirmation() {
    let before = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .img;
    let after = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .with_menu()
        .img;
    let prev = Observation::new_shared(1, Some(Arc::new(before.clone())), None);
    let obs = Observation::new_shared(2, Some(Arc::new(after)), Some(prev.clone()));
    obs.set_hint(Rect::new(0, 23, 720, 730));
    let evs = probe(&MenuProber, &obs, Scope::default());
    let menu = evs.iter().find(|e| e.concept_id == "desktop.menu");
    let Some(menu) = menu else {
        panic!("menu not found: {evs:?}")
    };
    assert!(menu.conf >= 0.8, "menu = {menu:?}");
    let tv: Option<TestView> = menu
        .details
        .get("test")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok());
    match tv {
        Some(tv) if tv.status == "confirmed" && tv.n != 0 => {}
        other => panic!("sequential test = {other:?} ({:?})", menu.details),
    }
    let r = menu.rect;
    assert!(
        r.x0 <= 10 && r.y0 <= 40 && r.x1 >= 480 && r.y1 >= 500,
        "menu rect = {r:?}"
    );
    // The lines of the menu are recognized as text from pixels.
    let labels = evs
        .iter()
        .filter(|e| e.concept_id == "desktop.label")
        .count();
    assert!(labels >= 6, "menu lines = {labels}");
    let reads = obs.pixels_probed();
    assert!(reads <= 6000, "menu prober read {reads} pixels");
    // Nothing appeared: the test must refute, not guess.
    let same = Observation::new_shared(3, Some(Arc::new(before)), Some(prev));
    same.set_hint(Rect::new(0, 23, 720, 730));
    let evs = probe(&MenuProber, &same, Scope::default());
    assert!(evs.is_empty(), "menu reported without change: {evs:?}");
}

/// The debug bookkeeping (per-prober run records, per-prober read maps, run
/// counters in `obs.info()`) is kept only while something looks at the
/// engine's internals (`Space::debug_active`: a debug/state request in the
/// last 15 s or the probed-pixels overlay on); the `ran` dedupe set is always
/// kept.
#[test]
fn test_debug_bookkeeping_only_while_the_debug_view_is_open() {
    let s = new_test_space();
    // A test space keeps the recording on (like a UI watching); turn it off
    // to be a production space with no UI open.
    s.stop_debug();
    let img = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .img;
    let obs = s.new_observation(Some(Arc::new(img)), "", Point::new(960, 540), true, Duration::ZERO);
    assert!(!s.debug_active(), "debug recording must be off after stop_debug");

    // Nothing looks: the run is deduped, but no ProberRun / read map is kept.
    obs.mark_ran("pixel.panel|screen", "pixel.panel", "desktop.panel", "screen");
    assert!(obs.ran("pixel.panel|screen"), "the ran dedupe key is always kept");
    assert!(obs.runs().is_empty(), "a prober run was recorded with debug off: {:?}", obs.runs());
    obs.complete_run(Duration::from_millis(2), 1, 100);
    assert_eq!(obs.pixels_probed(), 100, "the read total is always counted");
    let info = obs.info();
    assert_eq!(info.prober_runs, 0, "runs counted in the frame summary with debug off: {info:?}");
    assert!(info.reads_by_prober.is_empty(), "read map built with debug off: {info:?}");

    // The debug view (or the state snapshot) touches the flag: runs are kept.
    s.touch_debug();
    assert!(s.debug_active());
    obs.mark_ran("pixel.panel|screen|2", "pixel.panel", "desktop.panel", "screen");
    assert_eq!(obs.runs().len(), 1, "a run after touch_debug must be recorded");
    obs.complete_run(Duration::from_millis(3), 1, 50);
    let r = &obs.runs()[0];
    assert_eq!((r.prober_id.as_str(), r.pixels), ("pixel.panel", 50));
    let info = obs.info();
    assert_eq!(info.prober_runs, 1);
    assert_eq!(info.reads_by_prober.get("pixel.panel").copied(), Some(50));
}

#[test]
fn test_evaluator_applications_button() {
    let s = new_test_space();
    let img = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .with_systray()
        .img;
    let obs = s.new_observation(
        Some(Arc::new(img)),
        "",
        Point::new(960, 540),
        true,
        Duration::ZERO,
    );
    let ctx = Ctx::background();
    let insts = s
        .new_evaluator(&obs)
        .evaluate(&ctx, C_APPLICATIONS_BUTTON, 8);
    assert!(!insts.is_empty(), "no instances");
    let best = &insts[0];
    assert!(
        best.identified && best.rect == Rect::new(0, 0, 111, 27) && best.posterior >= 0.9,
        "best = {best:?}"
    );
    for it in &insts[1..] {
        assert!(
            !it.identified,
            "systray item must not be identified as applications button: {:?}",
            it.rect
        );
    }
    // The chain shows the probability-ordered requirements and their statuses.
    let mut label_item: Option<&Arc<ChainItem>> = None;
    let mut icon_item: Option<&Arc<ChainItem>> = None;
    for it in &best.chain {
        if it.concept_id == C_LABEL {
            label_item = Some(it);
        }
        if it.concept_id == C_ICON {
            icon_item = Some(it);
        }
    }
    let Some(li) = label_item else {
        panic!("label item missing: {:?}", best.chain)
    };
    assert!(
        li.status == STATUS_SATISFIED
            && li
                .evidence
                .first()
                .map(|e| e.detail_float("glyphs"))
                .unwrap_or(0.0)
                >= 5.0,
        "label item = {li:?}"
    );
    // The button is a named concept: looking for it reads the labels on
    // screen as letters, which costs more than shapes but stays a fraction.
    let reads = obs.pixels_probed();
    assert!(
        reads <= 1920 * 1080 / 5,
        "recognition probed {reads} pixels, want < 20% of the frame"
    );
    let Some(ii) = icon_item else {
        panic!("icon item missing: {:?}", best.chain)
    };
    assert!(ii.status == STATUS_SATISFIED, "icon item = {ii:?}");
}

#[test]
fn test_runner_clicks_applications_button() {
    init_test_scale();
    let s = new_test_space();
    let before = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .with_systray()
        .img;
    let after = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .with_systray()
        .with_menu()
        .img;
    let act = FakeActuator::new();
    let rep = FakeReporter::new();
    let src = FrameSource::new(vec![Arc::new(before), Arc::new(after)]);
    act.set_advance({
        let src = src.clone();
        move || src.advance()
    });
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "task-1".to_string(),
        request: "open applications menu".to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(frame_capture(&src)),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        retry_delay: Duration::from_millis(1),
        ..Default::default()
    });
    r.run(&Ctx::background()).expect("run");
    assert_eq!(
        rep.status(),
        STATUS_COMPLETED,
        "status = {} ({})",
        rep.status(),
        rep.message()
    );
    let clicks = act.clicks();
    assert!(
        clicks.len() == 1 && clicks[0] == (55, 13),
        "clicks = {clicks:?}"
    );
    let ep = r.episode();
    let Some(target) = ep.target.as_ref() else {
        panic!("target missing")
    };
    assert!(
        target.concept_id == "desktop.applications-menu"
            && target.act_on == C_APPLICATIONS_BUTTON
            && target.action_id == "act.open"
            && target.by == "local",
        "target = {target:?}"
    );
    // The goal "open" was reached through the graph's way for it: a click.
    assert!(
        ep.plans.len() == 1
            && ep.plans[0].primitive == C_ABSTRACT_ACT_CLICK
            && ep.attempts.first().map(|a| a.action_id.as_str()) == Some(C_ABSTRACT_ACT_CLICK),
        "plans = {:?} attempts = {:?}",
        ep.plans,
        ep.attempts
    );
    // The menu is expected near the button — one expectation per place it can
    // open (below a top panel, above a bottom one); any of them met is enough.
    assert!(
        !ep.expectations.is_empty(),
        "expectations = {:?}",
        ep.expectations
    );
    for e in &ep.expectations {
        // The applications button may open the menu or the Application Finder
        // (whichever the desktop has): both are what "open applications menu"
        // means, and any one of them met confirms the action.
        assert!(
            e.status == "met"
                && (e.concept_id == "desktop.applications-menu" || e.concept_id == "de.appfinder"),
            "expectations = {:?}",
            ep.expectations
        );
    }
    let e0 = &ep.expectations[0];
    match &e0.test {
        Some(tv) if tv.status == "confirmed" && e0.actual_ms > 0 => {}
        other => panic!("expectation test = {other:?} actualMs = {}", e0.actual_ms),
    }
    // The confirmed pixel pattern becomes a prototype of the concept.
    let protos = prototype_count(&s, C_APPLICATIONS_BUTTON);
    assert!(protos >= 1, "prototypes = {protos}");
    assert!(!ep.timeline.is_empty(), "timeline empty");
    // Success reinforces the way that worked (not the recognition, which is
    // the probers' business).
    let p = s.edge_prob(&must_edge(&s, "act.open", REL_MEANS, C_ABSTRACT_ACT_CLICK));
    assert!(
        p > 0.85,
        "the successful way should become more probable: {p}"
    );
    // The success is charged to the prober that proposed the button: its
    // items (panel-items) or, when it was found by its place, panel-end.
    let (sc_tp, _) = runtime_score(&s, "pixel.panel-items", C_PANEL_BUTTON);
    let (se_tp, _) = runtime_score(&s, "pixel.panel-end", C_APPLICATIONS_BUTTON);
    assert!(
        sc_tp > 0 || se_tp > 0,
        "runtime score not recorded: {sc_tp} / {se_tp}"
    );
    let eps = s.episodes();
    assert!(
        eps.len() == 1 && eps[0].status == STATUS_COMPLETED,
        "episodes = {eps:?}"
    );
    let snaps = rep.snaps();
    let final_ok = snaps
        .last()
        .and_then(|sn| sn.task.as_ref())
        .map(|t| t.outcome == STATUS_COMPLETED)
        .unwrap_or(false);
    assert!(final_ok, "final snapshot missing ({})", snaps.len());
    assert_eq!(s.env(), "1920x1080", "env = {}", s.env());
    let panel_top = s
        .lock_state()
        .env_stats
        .get("panel.top")
        .copied()
        .unwrap_or(0.0);
    assert!(panel_top >= 0.9, "panel.top stat = {panel_top}");
}

#[test]
fn test_runner_menu_never_appears() {
    let _scale = WaitScaleGuard::new(0.1); // the menu never appears: only the missed windows are waited out
    let s = new_test_space();
    let before = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .img;
    let act = FakeActuator::new();
    let rep = FakeReporter::new();
    let src = FrameSource::new(vec![Arc::new(before)]);
    act.set_advance({
        let src = src.clone();
        move || src.advance()
    });
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "task-2".to_string(),
        request: "open the applications menu".to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(frame_capture(&src)),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        max_attempts: 1,
        ..Default::default()
    });
    // Shorten the expectation window so the test is quick.
    set_expect_max_ms(&s, C_APPLICATIONS_BUTTON, 30.0);
    r.run(&Ctx::background()).expect("run");
    assert_eq!(
        rep.status(),
        STATUS_BROKEN,
        "status = {} ({})",
        rep.status(),
        rep.message()
    );
    let ep = r.episode();
    // Rounds of trying each leave their attempt; every one of them missed.
    assert!(!ep.attempts.is_empty(), "attempts = {:?}", ep.attempts);
    for a in &ep.attempts {
        assert!(
            a.outcome == "missed" && !a.note.is_empty(),
            "attempts = {:?}",
            ep.attempts
        );
    }
    // Failures weaken the evidence.
    // Recognition is not trained by a failed task (the button was there);
    // the way that failed is what learns.
    let p = s.edge_prob(&must_edge(&s, C_APPLICATIONS_BUTTON, REL_REQUIRES, C_LABEL));
    assert_eq!(
        p, 0.7,
        "recognition must not be trained by outcomes: label p = {p}"
    );
    let p = s.edge_prob(&must_edge(&s, "act.open", REL_MEANS, C_ABSTRACT_ACT_CLICK));
    assert!(p < 0.85, "the failed way should become less probable: {p}");
    // The failure is charged to the prober that proposed the button: its
    // items (panel-items) or, when it was found by its place, panel-end.
    let (_, sc_fp) = runtime_score(&s, "pixel.panel-items", C_PANEL_BUTTON);
    let (_, se_fp) = runtime_score(&s, "pixel.panel-end", C_APPLICATIONS_BUTTON);
    assert!(
        sc_fp > 0 || se_fp > 0,
        "runtime score not recorded: {sc_fp} / {se_fp}"
    );
}

#[test]
fn test_runner_canceled() {
    init_test_scale();
    let s = new_test_space();
    let before = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .img;
    let act = FakeActuator::new();
    let rep = FakeReporter::new();
    let ctx = Ctx::background().with_cancel();
    let src = FrameSource::new(vec![Arc::new(before)]);
    act.set_advance({
        let src = src.clone();
        move || src.advance()
    });
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "task-3".to_string(),
        request: "open applications menu".to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(frame_capture(&src)),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        ..Default::default()
    });
    set_expect_max_ms(&s, C_APPLICATIONS_BUTTON, 5000.0);
    {
        let c = ctx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            c.cancel();
        });
    }
    let _ = r.run(&ctx);
    assert_eq!(rep.status(), STATUS_CANCELED, "status = {}", rep.status());
}

#[test]
fn test_runner_unresolvable() {
    init_test_scale();
    let s = new_test_space();
    let rep = FakeReporter::new();
    let act = FakeActuator::new();
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "task-4".to_string(),
        request: "write a poem about the sea".to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(Arc::new(|_ctx: &Ctx| -> anyhow::Result<Arc<Frame>> {
            anyhow::bail!("no capture")
        })),
        ..Default::default()
    });
    r.run(&Ctx::background()).expect("run");
    assert!(
        rep.status() == STATUS_BROKEN && r.episode().target.is_none(),
        "status = {} target = {:?}",
        rep.status(),
        r.episode().target
    );
}

#[test]
fn test_resolve_local() {
    let g = seed_graph();
    let cases: &[(&str, &str, &str, &str, &str)] = &[
        (
            "open applications menu",
            "desktop.applications-menu",
            "act.open",
            "",
            "",
        ),
        (
            "close app menu",
            "desktop.applications-menu",
            "act.close",
            "",
            "",
        ),
        ("open settings", "desktop.settings", "act.open", "", ""),
        (
            "click the applications button",
            C_APPLICATIONS_BUTTON,
            C_ABSTRACT_ACT_CLICK,
            "",
            "",
        ),
        (
            "press the start menu please",
            C_APPLICATIONS_BUTTON,
            C_ABSTRACT_ACT_CLICK,
            "",
            "",
        ),
        ("Click on Linux", "linux", C_ABSTRACT_ACT_CLICK, "", ""),
        ("close a menu", C_MENU, "act.close", "", ""),
        ("close the window", C_WINDOW, "act.close", "", ""),
        ("minimize the window", C_WINDOW, "act.minimize", "", ""),
        ("maximize the window", C_WINDOW, "act.maximize", "", ""),
        ("right click the icon", C_ICON, "act.right-click", "", ""),
        (
            "double click the home icon",
            C_ICON,
            "act.double-click",
            "",
            "",
        ),
        (
            "show the file manager",
            "desktop.file-manager",
            "act.open",
            "",
            "",
        ),
        (
            "launch the terminal",
            "desktop.terminal",
            "act.open",
            "",
            "",
        ),
        (
            "type hello in the terminal",
            "desktop.terminal",
            "act.type",
            "",
            "hello",
        ),
        (
            "type 'hello world' in the search box",
            "desktop.text-field",
            "act.type",
            "",
            "hello world",
        ),
        ("press escape", "display", "act.key", "esc", ""),
        ("press ctrl+c", "display", "act.key", "c", ""),
        ("hit alt+f4", "display", "act.key", "f4", ""),
        ("press enter", "display", "act.key", "enter", ""),
        ("scroll down", "display", "act.scroll", "", ""),
        ("move the mouse to the menu", C_MENU, "act.move", "", ""),
        (
            "dismiss the context menu",
            "desktop.context-menu",
            "act.close",
            "",
            "",
        ),
    ];
    for (text, concept, action, key, text_param) in cases {
        let Some(res) = resolve_local(&g, text) else {
            panic!("{text:?} did not resolve, want {concept}/{action}");
        };
        assert!(
            res.concept_id == *concept && res.action_id == *action,
            "{text:?} → {res:?}, want {concept}/{action}"
        );
        let k = param_str(&res, "key");
        assert_eq!(k, *key, "{text:?} key = {k:?}, want {key:?}");
        let tp = param_str(&res, "text");
        assert_eq!(
            tp, *text_param,
            "{text:?} text = {tp:?}, want {text_param:?}"
        );
    }
    if let Some(res) = resolve_local(&g, "press ctrl+c") {
        let mods = param_mods(&res);
        assert!(mods.len() == 1 && mods[0] == "ctrl", "mods = {mods:?}");
    }
    assert!(
        resolve_local(&g, "write a poem about the sea").is_none(),
        "unrelated request resolved"
    );
    // Typing into nothing in particular is only accepted with a quoted text.
    assert!(
        resolve_local(&g, "type hello").is_none(),
        "unfocused typing without quotes resolved"
    );
    match resolve_local(&g, "type \"hello\"") {
        Some(res) if res.action_id == "act.type" && param_str(&res, "text") == "hello" => {}
        other => panic!("quoted typing must resolve: {other:?}"),
    }
    assert!(resolve_local(&g, "").is_none(), "empty request resolved");
}

/// A plan's string param ("" when absent or not a string).
pub fn plan_param(p: &Plan, key: &str) -> String {
    p.params
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// The first candidate with the highest posterior (Go's
/// `for _, it := range insts { if best == nil || it.Posterior > best.Posterior { best = it } }`).
pub fn best_instance(insts: &[Arc<Instance>]) -> Option<Arc<Instance>> {
    let mut best: Option<Arc<Instance>> = None;
    for it in insts {
        if best.as_ref().is_none_or(|b| it.posterior > b.posterior) {
            best = Some(it.clone());
        }
    }
    best
}

#[test]
fn test_plans() {
    let s = new_test_space();
    let menu = s.plans("act.close", C_MENU);
    assert!(
        menu.len() == 2
            && menu[0].primitive == "act.key"
            && plan_param(&menu[0], "key") == "esc"
            && plan_param(&menu[1], "where") == "outside",
        "closing a menu: {menu:?}"
    );
    let win = s.plans("act.close", C_WINDOW);
    assert!(
        win.len() == 2
            && win[0].primitive == "act.click"
            && plan_param(&win[0], "target") == "desktop.window-button.close"
            && plan_param(&win[1], "key") == "alt+f4",
        "closing a window: {win:?}"
    );
    // Opening the applications button: only the generic way (click); the
    // double-click way is written for icons only.
    let p = s.plans("act.open", C_APPLICATIONS_BUTTON);
    assert!(
        p.len() == 1 && p[0].primitive == "act.click",
        "opening the applications button: {p:?}"
    );
    // Opening an icon: the way written for icons comes before the generic one.
    let p = s.plans("act.open", C_ICON);
    assert!(
        p.len() == 2 && p[0].primitive == "act.double-click" && p[1].primitive == "act.click",
        "opening an icon: {p:?}"
    );
    let p = s.plans(C_ABSTRACT_ACT_CLICK, C_WINDOW);
    assert!(
        p.len() == 1 && p[0].primitive == C_ABSTRACT_ACT_CLICK && p[0].p == 1.0,
        "a primitive is its own plan: {p:?}"
    );
    let p = s.plans("act.minimize", C_WINDOW);
    assert!(
        p.len() == 1 && plan_param(&p[0], "target") == "desktop.window-button.minimize",
        "minimizing a window: {p:?}"
    );
    // Ways that need a concept that is not on screen are skipped at run time.
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "t".to_string(),
        request: "open the file manager".to_string(),
        no_sentinel: true,
        ..Default::default()
    });
    let res = Resolution {
        concept_id: "desktop.file-manager".to_string(),
        action_id: "act.open".to_string(),
        ..Default::default()
    };
    let usable = r.usable_plans(
        &s.plans("act.open", "desktop.file-manager"),
        &res,
        "desktop.file-manager",
    );
    for p in &usable {
        assert!(
            p.requires.is_empty(),
            "way needing {} must be skipped while it is absent: {usable:?}",
            p.requires
        );
    }
    assert!(
        !usable.is_empty(),
        "the generic way must remain: {:?}",
        s.plans("act.open", "desktop.file-manager")
    );
}

#[test]
fn test_benchmark_probers() {
    let s = new_test_space();
    let img = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .img;
    let mut labels: HashMap<String, Vec<Rect>> = HashMap::new();
    labels.insert("desktop.panel".to_string(), vec![Rect::new(0, 0, 1920, 27)]);
    labels.insert(
        "desktop.panel-button".to_string(),
        vec![Rect::new(0, 0, 111, 27)],
    );
    let set = SampleSet {
        samples: vec![LabeledSample {
            name: "synth".to_string(),
            image: img,
            labels,
        }],
    };
    let scores = s
        .benchmark_probers(&Ctx::background(), &set)
        .expect("benchmark probers");
    let by_key: HashMap<String, &ProberScore> = scores
        .iter()
        .map(|sc| (format!("{}|{}", sc.prober_id, sc.concept_id), sc))
        .collect();
    let sc = by_key
        .get("pixel.panel|desktop.panel")
        .unwrap_or_else(|| panic!("panel score missing: {scores:?}"));
    assert!(sc.f1() >= 0.9, "panel score = {sc:?}");
    let sc = by_key
        .get("pixel.panel-items|desktop.panel-button")
        .unwrap_or_else(|| panic!("panel-items score missing: {scores:?}"));
    assert!(sc.f1() >= 0.9 && sc.runs > 0, "panel-items score = {sc:?}");
    assert!(!format_score_table(&scores).is_empty(), "empty table");
}

#[test]
fn test_store_round_trip() {
    let s = new_test_space();
    // ways and commands are what learns
    let e = must_edge(&s, "act.open", REL_MEANS, C_ABSTRACT_ACT_CLICK);
    s.learn(&e, "ocr.text", true);
    {
        let mut st = s.lock_state();
        st.env_stats.insert("panel.top".to_string(), 0.77);
        st.stat_dirty.insert("panel.top".to_string());
    }
    s.record_outcome("pixel.panel", C_PANEL, true);
    s.flush().expect("flush");
    let store = s.store().expect("store");
    let learned = store.load_learned("1920x1080").expect("load learned");
    let l = learned.get(&e.id);
    assert!(
        l.map(|l| l.successes == 1.0).unwrap_or(false),
        "learned = {l:?}"
    );
    let stats = store.load_env_stats("1920x1080").expect("load env stats");
    let top = stats.get("panel.top").copied().unwrap_or(0.0);
    assert!((top - 0.77).abs() < 1e-9, "stats = {stats:?}");
    let scores = store.load_scores().expect("load scores");
    assert!(
        scores.len() == 1 && scores[0].tp == 1,
        "scores = {scores:?}"
    );
}

#[test]
fn test_prototype_recognizes_learned_pattern() {
    let s = new_test_space();
    let ctx = Ctx::background();
    // A screen with two icon+text items: one at the left (applications) and
    // an identical-looking decoy at the right end. Structure alone cannot
    // tell them apart (both are icon + text); the learned pixel pattern can.
    let mut img = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .img;
    // icon+text at x=2..108 on the panel color
    let decoy = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .img;
    for y in 0..26 {
        for x in 2..110 {
            img.set(x + 1700, y, decoy.at(x, y));
        }
    }
    let obs = s.new_observation(
        Some(Arc::new(img)),
        "",
        Point::new(960, 540),
        true,
        Duration::ZERO,
    );
    let insts = s
        .new_evaluator(&obs)
        .evaluate(&ctx, C_APPLICATIONS_BUTTON, 8);
    assert!(
        insts
            .first()
            .map(|i| i.identified && i.rect.x0 <= 20)
            .unwrap_or(false),
        "structural recognition should prefer the left-end item: {insts:?}"
    );
    // Learn the prototype from the confirmed instance's content (the same
    // content rect the panel-item prober reports and later matches against).
    let px = Pixels::new(obs.clone(), "pixel.prototype");
    let Some(anchor) = insts[0].anchor.clone() else {
        panic!("anchor missing: {:?}", insts[0])
    };
    let Some(content) = rect_from_details(&anchor.details) else {
        panic!("anchor has no content rect: {:?}", anchor.details)
    };
    s.capture_prototype(C_APPLICATIONS_BUTTON, &px, content)
        .expect("capture prototype");
    // Now the same pattern sits at the right end only: structure (left-end)
    // fails, but the prototype anchors the concept with high confidence.
    let mut img2 = new_synth_screen(1920, 1080).with_panel().img;
    for y in 0..26 {
        for x in 2..110 {
            img2.set(x + 1700, y, decoy.at(x, y));
        }
    }
    let obs2 = s.new_observation(
        Some(Arc::new(img2)),
        "",
        Point::new(960, 540),
        true,
        Duration::ZERO,
    );
    let insts2 = s
        .new_evaluator(&obs2)
        .evaluate(&ctx, C_APPLICATIONS_BUTTON, 8);
    let Some(best) = best_instance(&insts2) else {
        panic!("prototype should recognize the moved pattern: no candidates")
    };
    assert!(
        best.identified,
        "prototype should recognize the moved pattern: {best:?}"
    );
    let anchor = best.anchor.clone().expect("anchor");
    assert!(
        anchor.prober_id == "pixel.prototype" && best.rect.x0 >= 1600,
        "prototype should recognize the moved pattern: {best:?}"
    );
    let ncc = anchor.detail_float("ncc");
    assert!(ncc >= 0.9, "ncc = {ncc}");
    // Prototypes survive a reload of the environment.
    s.flush().expect("flush");
    let loaded = s
        .store()
        .expect("store")
        .load_prototypes("1920x1080")
        .expect("load prototypes");
    assert_eq!(loaded.len(), 1, "loaded prototypes = {loaded:?}");
}

#[test]
fn test_persistence_without_entropy_spike() {
    init_test_scale();
    let s = new_test_space();
    let img = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .with_systray()
        .img;
    let mut rn = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "t".to_string(),
        request: "open applications menu".to_string(),
        no_sentinel: true,
        capture: Some(still_capture(Arc::new(img))),
        ..Default::default()
    });
    let ctx = Ctx::background();
    let _ = rn.observe(&ctx, true);
    let first = rn.episode().on_screen.clone();
    assert!(
        !first.is_empty(),
        "nothing recognized on the first observation"
    );
    let frame1 = rn.s.latest_frame().expect("first frame");
    let _ = rn.observe(&ctx, true);
    let second = rn.episode().on_screen.clone();
    let frame2 = rn.s.latest_frame().expect("second frame");
    assert_eq!(
        second.len(),
        first.len(),
        "active concepts should persist: {} → {}",
        first.len(),
        second.len()
    );
    let f = &second[0];
    assert!(
        f.confirmations >= 2 && !is_zero_time(&f.first_seen) && f.last_seen >= f.first_seen,
        "persistence metadata = first {:?} last {:?} confirmations {}",
        f.first_seen,
        f.last_seen,
        f.confirmations
    );
    // The unchanged frame was not re-probed: far fewer pixel reads than the first.
    let (r1, r2) = (frame1.pixels_probed(), frame2.pixels_probed());
    assert!(r2 < r1 / 2, "stable frame re-probed: {r2} vs {r1} pixels");
    assert!(
        rn.episode().timeline.iter().any(|e| e.kind == "persist"),
        "no persistence event"
    );
}

#[test]
fn test_static_menu_recognition() {
    let s = new_test_space();
    let ctx = Ctx::background();
    let img = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .with_open_menu()
        .img;
    let obs = s.new_observation(
        Some(Arc::new(img)),
        "",
        Point::new(960, 540),
        true,
        Duration::ZERO,
    );
    let insts = s.new_evaluator(&obs).evaluate(&ctx, C_MENU, 8);
    let Some(best) = best_instance(&insts) else {
        panic!("an open menu must be recognized from pixels alone (no frame difference)")
    };
    assert!(
        best.identified,
        "an open menu must be recognized from pixels alone (no frame difference): {best:?}"
    );
    assert!(
        best.rect.x0 <= 10 && best.rect.x1 >= 150 && best.rect.y0 <= 40 && best.rect.y1 >= 280,
        "menu rect = {:?}",
        best.rect
    );
    let anchor = best.anchor.as_ref().expect("anchor");
    assert!(
        anchor.detail_string("static") == "true" || anchor.prober_id == "pixel.popup",
        "menu must come from the static prober: {anchor:?}"
    );
    // A full observation probes a small share of the screen only.
    // Reading every label as letters costs more than recognizing shapes,
    // but the whole menu is still a fraction of the screen.
    let share = obs.pixels_probed() as f64 / (obs.w as f64 * obs.h as f64);
    assert!(share <= 0.10, "probed {:.1}% of the screen", share * 100.0);
}

#[test]
fn test_runner_closes_menu() {
    init_test_scale();
    let s = new_test_space();
    let open = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .with_open_menu()
        .img;
    let closed = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .img;
    let act = FakeActuator::new();
    let rep = FakeReporter::new();
    let src = FrameSource::new(vec![Arc::new(open), Arc::new(closed)]);
    act.set_advance({
        let src = src.clone();
        move || src.advance()
    });
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "task-close".to_string(),
        request: "close a menu".to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(frame_capture(&src)),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        retry_delay: Duration::from_millis(1),
        ..Default::default()
    });
    r.run(&Ctx::background()).expect("run");
    assert_eq!(
        rep.status(),
        STATUS_COMPLETED,
        "status = {} ({})",
        rep.status(),
        rep.message()
    );
    // The way came from the graph: closing a menu is done with the Escape key.
    let keys = act.keys();
    let clicks = act.clicks();
    assert!(
        keys.len() == 1 && keys[0] == "esc" && clicks.is_empty(),
        "keys = {keys:?} clicks = {clicks:?}"
    );
    let ep = r.episode();
    let Some(t) = ep.target.as_ref() else {
        panic!("target missing")
    };
    assert!(
        t.concept_id == C_MENU && t.action_id == "act.close",
        "target = {t:?}"
    );
    assert!(
        ep.expectations.len() == 1 && ep.expectations[0].gone && ep.expectations[0].status == "met",
        "expectations = {:?}",
        ep.expectations
    );
    assert_eq!(ep.plans.len(), 2, "plans = {:?}", ep.plans);
}

/// Serialises the tests that replace process environment variables (`PATH`,
/// `HOME`): Go's `t.Setenv` is safe because the package's tests run one at a
/// time, while Rust's test threads share the process environment.
pub static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A fresh scratch directory under the system temp dir, removed on drop
/// (Go's `t.TempDir()`).
pub struct TempDir {
    pub path: std::path::PathBuf,
}

impl TempDir {
    /// Creates a new uniquely named directory for `tag`.
    pub fn new(tag: &str) -> TempDir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("th-test-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        TempDir { path }
    }
    /// The directory's path as a string.
    pub fn str(&self) -> String {
        self.path.to_string_lossy().to_string()
    }
    /// A path inside the directory.
    pub fn join(&self, name: &str) -> String {
        self.path.join(name).to_string_lossy().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Empties the desktop-environment variables for one test and restores them
/// on drop (Go's `t.Setenv("XDG_CURRENT_DESKTOP", "")` etc.: the desktop
/// environment is the test's own, so the request is set in the
/// environment-independent way).
pub struct DesktopEnvGuard {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl DesktopEnvGuard {
    /// Clears `XDG_CURRENT_DESKTOP`, `DESKTOP_SESSION` and
    /// `XDG_SESSION_DESKTOP`.
    pub fn empty() -> DesktopEnvGuard {
        let mut saved = Vec::new();
        for n in [
            "XDG_CURRENT_DESKTOP",
            "DESKTOP_SESSION",
            "XDG_SESSION_DESKTOP",
        ] {
            saved.push((n, std::env::var_os(n)));
            // SAFETY: only the ported tests run in this process, and the
            // environment is restored when the guard is dropped.
            unsafe { std::env::set_var(n, "") };
        }
        DesktopEnvGuard { saved }
    }
}

impl Drop for DesktopEnvGuard {
    fn drop(&mut self) {
        for (n, v) in &self.saved {
            match v {
                Some(v) => unsafe { std::env::set_var(n, v) },
                None => unsafe { std::env::remove_var(n) },
            }
        }
    }
}

/// Whether an executable named `bin` is on the PATH (Go's `exec.LookPath`).
pub fn look_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
        .unwrap_or(false)
}

#[test]
fn test_runner_closes_window_through_its_button() {
    init_test_scale();
    let s = new_test_space();
    let ctx = Ctx::background();
    let win = Rect::new(400, 200, 1200, 800);
    let before = new_synth_screen(1920, 1080).with_window(win).img;
    let after = new_synth_screen(1920, 1080).img;
    let obs = s.new_observation(
        Some(Arc::new(before.clone())),
        "",
        Point::new(960, 540),
        true,
        Duration::ZERO,
    );
    let window = s.new_evaluator(&obs).evaluate(&ctx, C_WINDOW, 8);
    let Some(w) = best_instance(&window) else {
        panic!("window not recognized: none")
    };
    assert!(
        w.identified && w.rect.iou(&win) >= 0.8,
        "window not recognized: {w:?}"
    );
    let headers = s
        .new_evaluator(&obs)
        .evaluate(&ctx, "desktop.window-header", 8);
    assert!(
        !headers.is_empty() && headers[0].identified && headers[0].rect.y1 == win.y0 + 28,
        "header = {headers:?}"
    );
    let closes = s
        .new_evaluator(&obs)
        .evaluate(&ctx, "desktop.window-button.close", 8);
    let Some(close) = best_instance(&closes) else {
        panic!("close button not recognized: none")
    };
    assert!(
        close.identified && close.rect.x1 >= win.x1 - 40 && close.rect.y0 == win.y0,
        "close button not recognized: {close:?}"
    );
    // "close the window": the graph says the way is clicking the close button.
    let act = FakeActuator::new();
    let rep = FakeReporter::new();
    let src = FrameSource::new(vec![Arc::new(before), Arc::new(after)]);
    act.set_advance({
        let src = src.clone();
        move || src.advance()
    });
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "task-win".to_string(),
        request: "close the window".to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(frame_capture(&src)),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        retry_delay: Duration::from_millis(1),
        ..Default::default()
    });
    r.run(&ctx).expect("run");
    assert_eq!(
        rep.status(),
        STATUS_COMPLETED,
        "status = {} ({})",
        rep.status(),
        rep.message()
    );
    let clicks = act.clicks();
    let keys = act.keys();
    let click_ok = clicks.len() == 1 && close.rect.contains_point(clicks[0].0, clicks[0].1);
    assert!(
        click_ok && keys.is_empty(),
        "clicks = {clicks:?} keys = {keys:?} (close button at {:?})",
        close.rect
    );
    // The summary goes into the task's detail; the card keeps the prompt.
    let detail = rep.detail();
    assert!(
        detail.contains("close by click on close button") && detail != "close the window",
        "task detail = {detail:?}"
    );
}

#[test]
fn test_runner_right_click_opens_context_menu() {
    init_test_scale();
    let s = new_test_space();
    let icon = Rect::new(100, 100, 148, 148);
    let before = new_synth_screen(1920, 1080).with_desktop_icon(icon).img;
    let mut after = new_synth_screen(1920, 1080).with_desktop_icon(icon).img;
    draw_menu(&mut after, Rect::new(150, 150, 330, 400));
    let act = FakeActuator::new();
    let rep = FakeReporter::new();
    let src = FrameSource::new(vec![Arc::new(before), Arc::new(after)]);
    act.set_advance({
        let src = src.clone();
        move || src.advance()
    });
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "task-ctx".to_string(),
        request: "right click the icon".to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(frame_capture(&src)),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        retry_delay: Duration::from_millis(1),
        ..Default::default()
    });
    r.run(&Ctx::background()).expect("run");
    assert_eq!(
        rep.status(),
        STATUS_COMPLETED,
        "status = {} ({})",
        rep.status(),
        rep.message()
    );
    let rc = act.right_clicks();
    assert!(
        rc.len() == 1 && icon.contains_point(rc[0].0, rc[0].1),
        "right clicks = {rc:?}"
    );
    let ep = r.episode();
    let Some(t) = ep.target.as_ref() else {
        panic!("target missing")
    };
    assert!(
        t.concept_id == C_ICON && t.action_id == "act.right-click",
        "target = {t:?}"
    );
    assert!(
        ep.expectations.len() == 1
            && ep.expectations[0].concept_id == "desktop.context-menu"
            && ep.expectations[0].status == "met",
        "expectations = {:?}",
        ep.expectations
    );
}

#[test]
fn test_persistence_across_restart() {
    init_test_scale();
    let dir = TempDir::new("restart");
    let db = dir.join("concept-space.db");
    let s1 = open(&db, "1920x1080").expect("open space");
    let before = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .img;
    let after = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .with_menu()
        .img;
    let src = FrameSource::new(vec![Arc::new(before), Arc::new(after)]);
    let act = FakeActuator::new();
    act.set_advance({
        let src = src.clone();
        move || src.advance()
    });
    let rep = FakeReporter::new();
    let mut r = Runner::new(RunnerDeps {
        space: Some(s1.clone()),
        task_id: "task-p".to_string(),
        request: "open applications menu".to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(frame_capture(&src)),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        retry_delay: Duration::from_millis(1),
        ..Default::default()
    });
    r.run(&Ctx::background()).expect("run");
    assert_eq!(
        rep.status(),
        STATUS_COMPLETED,
        "status = {} ({})",
        rep.status(),
        rep.message()
    );
    s1.close().expect("close s1");
    // A new process (after "docker compose down" and "up") opens the same file.
    let s2 = open(&db, "1920x1080").expect("open space again");
    let protos = prototype_count(&s2, C_APPLICATIONS_BUTTON);
    assert!(protos >= 1, "prototypes lost: {protos}");
    let p = s2.edge_prob(&must_edge(&s2, "act.open", REL_MEANS, C_ABSTRACT_ACT_CLICK));
    assert!(p > 0.85, "learned probability of the way lost: {p}");
    let eps = s2.episodes();
    assert!(
        eps.len() == 1 && eps[0].status == STATUS_COMPLETED,
        "episodes lost: {eps:?}"
    );
    let panel_top = s2
        .lock_state()
        .env_stats
        .get("panel.top")
        .copied()
        .unwrap_or(0.0);
    assert!(panel_top >= 0.9, "environment statistics lost: {panel_top}");
    let _ = s2.close();
}

#[test]
fn test_lemmatization_and_association() {
    let g = seed_graph();
    let cases: &[(&str, &str, &str)] = &[
        // files → file; the file manager shows files
        ("open the files", "desktop.file-manager", "act.open"),
        // folder is shown by the file manager
        ("open my home folder", "desktop.file-manager", "act.open"),
        // opening → open
        (
            "opening the file manager",
            "desktop.file-manager",
            "act.open",
        ),
        // a web page is shown by the browser
        ("show me a website", "desktop.web-browser", "act.open"),
        // minimizing → minimize, windows → window
        ("minimizing the windows", C_WINDOW, "act.minimize"),
        // menus → menu
        ("close all the menus", C_MENU, "act.close"),
        // directory is a folder
        (
            "double-clicking the directory",
            "desktop.file-manager",
            "act.double-click",
        ),
        ("scrolling", "display", "act.scroll"),
    ];
    let mut errors: Vec<String> = Vec::new();
    for (text, concept, action) in cases {
        match resolve_local(&g, text) {
            Some(res) if res.concept_id == *concept && res.action_id == *action => {}
            other => errors.push(format!("{text:?} → {other:?}, want {concept}/{action}")),
        }
    }
    // Unknown words are never mangled into known ones.
    match resolve_local(&g, "open the blah") {
        Some(res) if res.action_id == "act.open" && res.concept_id == "display" => {}
        other => errors.push(format!("unknown object: {other:?}")),
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn test_result_as_object_inversion() {
    let g = seed_graph();
    let Some(res) = resolve_local(&g, "right click context menu") else {
        panic!("right click context menu did not resolve")
    };
    assert!(
        res.concept_id == "desktop.context-menu" && res.action_id == "act.right-click",
        "resolution = {res:?}"
    );
    assert_eq!(
        res.act_on, "desktop",
        "the context menu is what a right click on the desktop produces; actOn = {:?} ({})",
        res.act_on, res.reason
    );
    // When the object is named too, that object is acted on.
    let Some(res) = resolve_local(&g, "right click the icon for a context menu") else {
        panic!("right click the icon for a context menu did not resolve")
    };
    assert_eq!(res.act_on, C_ICON, "named object must be acted on: {res:?}");
}

#[test]
fn test_unknown_representative_is_not_guessed() {
    init_test_scale();
    let s = new_test_space();
    let img = new_synth_screen(1920, 1080)
        .with_desktop_icon(Rect::new(100, 100, 148, 148))
        .with_desktop_icon(Rect::new(300, 100, 348, 148))
        .img;
    let act = FakeActuator::new();
    let rep = FakeReporter::new();
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "t-fm".to_string(),
        request: "open file manager".to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        max_time: Duration::from_secs(3),
        capture: Some(still_capture(Arc::new(img))),
        retry_delay: Duration::from_millis(1),
        ..Default::default()
    });
    r.run(&Ctx::background()).expect("run");
    assert_eq!(
        rep.status(),
        STATUS_BROKEN,
        "status = {} ({})",
        rep.status(),
        rep.detail()
    );
    // No icon may be clicked when none is known to be the file manager: a
    // guess would open the wrong thing. Reaching for it in generic ways (the
    // desktop's run key, a command) is allowed; none works on this screen.
    let acted = act.clicks().len() + act.double_clicks().len() + act.right_clicks().len();
    assert_eq!(
        acted, 0,
        "clicked an icon without knowing it to be the file manager"
    );
    assert!(
        !act.keys().is_empty() || !act.commands().is_empty(),
        "the generic ways to reach a program were not tried"
    );
    assert!(
        rep.detail().contains("file manager"),
        "reason must say what could not be reached: {:?}",
        rep.detail()
    );
}

#[test]
fn test_taught_representative_opens_program() {
    init_test_scale();
    // A file manager command installed on this machine leads over the taught
    // icon by design (the command works the same on any desktop); this test
    // is about the taught representative being used, so it needs a machine
    // with no file manager command to start.
    for bin in ["thunar", "nautilus", "dolphin", "caja", "pcmanfm", "nemo"] {
        if look_path(bin) {
            eprintln!(
                "skipping: {bin} is installed on this machine: the command way leads over the taught icon"
            );
            return;
        }
    }
    let s = new_test_space();
    let before = new_synth_screen(1920, 1080)
        .with_desktop_icon(Rect::new(100, 100, 148, 148))
        .with_desktop_icon(Rect::new(300, 100, 348, 148))
        .img;
    // Teaching: "this icon is the file manager" (a labeled example).
    s.teach(
        "desktop.file-manager",
        Some(Arc::new(before.clone())),
        Rect::new(96, 96, 144, 160),
    )
    .expect("teach");
    let after = new_synth_screen(1920, 1080)
        .with_desktop_icon(Rect::new(100, 100, 148, 148))
        .with_desktop_icon(Rect::new(300, 100, 348, 148))
        .with_window(Rect::new(400, 200, 1200, 800))
        .img;
    let act = FakeActuator::new();
    let rep = FakeReporter::new();
    let src = FrameSource::new(vec![Arc::new(before), Arc::new(after)]);
    act.set_advance({
        let src = src.clone();
        move || src.advance()
    });
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "t-fm2".to_string(),
        request: "open file manager".to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(frame_capture(&src)),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        retry_delay: Duration::from_millis(1),
        ..Default::default()
    });
    r.run(&Ctx::background()).expect("run");
    assert_eq!(
        rep.status(),
        STATUS_COMPLETED,
        "status = {} ({})",
        rep.status(),
        rep.detail()
    );
    // Icons are opened with a double click, on the taught icon only.
    let taught = Rect::new(96, 96, 144, 160);
    let dc = act.double_clicks();
    assert!(
        dc.len() == 1 && taught.pad(4).contains_point(dc[0].0, dc[0].1),
        "double clicks = {dc:?} clicks = {:?}",
        act.clicks()
    );
    let ep = r.episode();
    let Some(t) = ep.target.as_ref() else {
        panic!("target missing")
    };
    assert!(
        t.concept_id == "desktop.file-manager"
            && !ep.expectations.is_empty()
            && ep.expectations[0].concept_id == C_WINDOW
            && ep.expectations[0].status == "met",
        "target = {t:?} expectations = {:?}",
        ep.expectations
    );
    // Success also taught what the resulting window looks like, so the open
    // program can be found again later (to close it).
    let n = s.count_prototypes("desktop.file-manager");
    assert!(n >= 2, "prototypes after success = {n}");
}

#[test]
fn test_import_samples_teaches() {
    init_test_scale();
    let s = new_test_space();
    let dir = TempDir::new("samples");
    let img = new_synth_screen(1920, 1080)
        .with_desktop_icon(Rect::new(100, 100, 148, 148))
        .img;
    save_sample_png(&dir.join("a.png"), &img).expect("save sample png");
    let labels = r#"{"samples":[{"image":"a.png","labels":{"desktop.file-manager":[{"x0":96,"y0":96,"x1":144,"y1":160}],"no-such-concept":[{"x0":0,"y0":0,"x1":10,"y1":10}]}}]}"#;
    std::fs::write(dir.join("labels.json"), labels).expect("write labels");
    let n = s.import_samples(&dir.str()).expect("import samples");
    assert_eq!(n, 1, "imported {n}, want 1");
    assert_eq!(
        s.count_prototypes("desktop.file-manager"),
        1,
        "pattern not learned"
    );
    // Importing again does not duplicate a near-identical pattern.
    let n = s.import_samples(&dir.str()).expect("import samples again");
    assert_eq!(n, 0, "second import learned {n} duplicates");
}

#[test]
fn test_dock_is_a_panel_with_launchers() {
    let mut img = new_synth_screen(1920, 1080).img;
    fill(&mut img, Rect::new(807, 1031, 1113, 1080), PANEL_COLOR);
    for (i, x) in [812, 869, 922, 966, 1014, 1070].into_iter().enumerate() {
        let col = [ICON_BLUE, ICON_DARK, ICON_BLUE, GREEN, ORANGE, RED][i];
        fill(&mut img, Rect::new(x, 1038, x + 36, 1074), col);
    }
    let obs = Observation::new_shared(1, Some(Arc::new(img)), None);
    let mut dock: Option<Evidence> = None;
    for e in probe(&PanelProber, &obs, Scope::default()) {
        if e.rect.y0 > 1000 {
            dock = Some(e);
        }
    }
    let Some(dock) = dock else {
        panic!("dock not found as a panel")
    };
    assert!(
        dock.rect.x0 <= 812 && dock.rect.x1 >= 1108 && dock.rect.y0 <= 1034,
        "dock not found as a panel: {:?}",
        dock.rect
    );
    let items = probe(&PanelItemsProber, &obs, scope_anchor(dock.rect, &dock));
    assert_eq!(
        items.len(),
        6,
        "dock launchers = {}: {items:?}",
        items.len()
    );
}

#[test]
fn test_close_program_through_its_window_not_its_icon() {
    init_test_scale();
    let s = new_test_space();
    let icon = Rect::new(100, 100, 148, 148);
    let win = Rect::new(400, 200, 1200, 800);
    let with_window = new_synth_screen(1920, 1080)
        .with_desktop_icon(icon)
        .with_window(win)
        .img;
    let without_window = new_synth_screen(1920, 1080).with_desktop_icon(icon).img;
    // Taught: this icon is the file manager, and this window is the file manager's.
    let _ = s.teach(
        "desktop.file-manager",
        Some(Arc::new(without_window.clone())),
        Rect::new(96, 96, 144, 160),
    );
    let _ = s.teach(
        "desktop.file-manager",
        Some(Arc::new(with_window.clone())),
        win,
    );

    // The program is running: it is closed through its window's close button.
    let act = FakeActuator::new();
    let rep = FakeReporter::new();
    let src = FrameSource::new(vec![
        Arc::new(with_window),
        Arc::new(without_window.clone()),
    ]);
    act.set_advance({
        let src = src.clone();
        move || src.advance()
    });
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "t-close-fm".to_string(),
        request: "close the file manager".to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(frame_capture(&src)),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        retry_delay: Duration::from_millis(1),
        ..Default::default()
    });
    r.run(&Ctx::background()).expect("run");
    assert_eq!(
        rep.status(),
        STATUS_COMPLETED,
        "status = {} ({})",
        rep.status(),
        rep.detail()
    );
    let clicks = act.clicks();
    let keys = act.keys();
    assert!(
        clicks.len() == 1 && win.contains_point(clicks[0].0, clicks[0].1) && keys.is_empty(),
        "clicks = {clicks:?} keys = {keys:?} (the window's close button must be clicked, nothing else)"
    );
    assert!(
        rep.detail().contains("close by click on close button"),
        "detail = {:?}",
        rep.detail()
    );

    // The program is not running: nothing may be sent to the desktop (Alt+F4
    // with no window focused would log the session out), and there is nothing
    // to close — said plainly, not reported as a failure.
    let act2 = FakeActuator::new();
    let rep2 = FakeReporter::new();
    let src2 = FrameSource::new(vec![Arc::new(without_window)]);
    act2.set_advance({
        let src = src2.clone();
        move || src.advance()
    });
    let mut r2 = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "t-close-fm2".to_string(),
        request: "close the file manager".to_string(),
        reporter: Some(rep2.clone()),
        actuator: Some(act2.clone()),
        no_sentinel: true,
        capture: Some(frame_capture(&src2)),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        retry_delay: Duration::from_millis(1),
        ..Default::default()
    });
    r2.run(&Ctx::background()).expect("run");
    assert_eq!(
        rep2.status(),
        STATUS_COMPLETED,
        "status = {} ({})",
        rep2.status(),
        rep2.detail()
    );
    let acted = act2.clicks().len()
        + act2.keys().len()
        + act2.double_clicks().len()
        + act2.right_clicks().len();
    assert_eq!(acted, 0, "acted without a window");
    let d = rep2.detail();
    assert!(
        d.contains("nothing to close") && d.contains("no file manager is on screen"),
        "detail = {d:?}, want it to say plainly there is nothing to close"
    );
}

#[test]
fn test_property_requests() {
    init_test_scale();
    // The desktop environment is the test's own: which commands are tried
    // depends on it, and the request is set in the environment-independent way.
    let _env = DesktopEnvGuard::empty();
    let g = seed_graph();
    let cases: &[(&str, &str, &str, &str, &str)] = &[
        (
            "change background to orange",
            "background",
            "act.set",
            "color",
            "color.orange",
        ),
        (
            "set the wallpaper to blue",
            "desktop.wallpaper",
            "act.set",
            "color",
            "color.blue",
        ),
        (
            "make the background black",
            "background",
            "act.set",
            "color",
            "color.black",
        ),
        (
            "change the desktop background to red",
            "desktop.wallpaper",
            "act.set",
            "color",
            "color.red",
        ),
    ];
    let mut errors: Vec<String> = Vec::new();
    for (text, concept, action, property, value) in cases {
        match resolve_local(&g, text) {
            Some(res)
                if res.concept_id == *concept
                    && res.action_id == *action
                    && param_str(&res, "property") == *property
                    && param_str(&res, "value") == *value => {}
            other => errors.push(format!(
                "{text:?} → {other:?}, want {concept}/{action} {property}={value}"
            )),
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    // A property request is done by the commands the graph knows for it,
    // in order of likelihood, skipping those for other desktops, and is
    // verified by observing the value on the thing that was set.
    let s = new_test_space();
    let rep = FakeReporter::new();
    let act = FakeActuator::new();
    let img = new_synth_screen(1920, 1080).img;
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "t-bg".to_string(),
        request: "change background to orange".to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        max_time: Duration::from_secs(3),
        capture: Some(still_capture(Arc::new(img))),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        ..Default::default()
    });
    let _ = r.run(&Ctx::background());
    assert!(
        rep.status() == STATUS_BROKEN && rep.detail().contains("orange"),
        "status = {} ({})",
        rep.status(),
        rep.detail()
    );
    let cmds = act.commands();
    assert!(
        !cmds.is_empty() && cmds[0].contains("#f08020"),
        "commands = {cmds:?}, want the environment-independent one with the color filled in"
    );
    for c in &cmds {
        assert!(
            !c.contains("xfconf") && !c.contains("gsettings"),
            "a command for another desktop was run: {c}"
        );
    }
    let ep = r.episode();
    assert!(
        !ep.expectations.is_empty()
            && ep.expectations[0].concept_id == "color.orange"
            && ep.expectations[0].status == "missed",
        "expectations = {:?}, want orange observed on the background",
        ep.expectations
    );
}

/// Port of Go's `TestSentinelEntropyReportAndTuning`.
///
/// Rust has no `t.Cleanup`, so the sentinel is stopped right after the two
/// reports are collected (before the assertions could panic with it running).
#[test]
fn test_sentinel_entropy_report_and_tuning() {
    use std::sync::mpsc;
    let s = new_test_space();
    let frames = vec![
        Arc::new(
            new_synth_screen(1920, 1080)
                .with_panel()
                .with_applications_button()
                .img,
        ),
        Arc::new(
            new_synth_screen(1920, 1080)
                .with_panel()
                .with_applications_button()
                .img,
        ),
        Arc::new(
            new_synth_screen(1920, 1080)
                .with_panel()
                .with_applications_button()
                .with_menu()
                .img,
        ),
    ];
    let idx = Arc::new(AtomicUsize::new(0));
    let capture: CaptureFn = {
        let frames = frames.clone();
        let idx = idx.clone();
        Arc::new(move |_ctx: &Ctx| {
            let i = idx.fetch_add(1, Ordering::SeqCst).min(frames.len() - 1);
            Ok(frames[i].clone())
        })
    };
    s.start_sentinel(
        capture.clone(),
        SentinelConfig {
            interval: Duration::from_millis(5),
            min_interval: Duration::from_millis(2),
            max_interval: Duration::from_millis(40),
            cols: 12,
            rows: 8,
            spike: 0.08,
        },
    );
    let (tx, rx) = mpsc::channel::<EntropyReport>();
    let tx = Arc::new(Mutex::new(tx));
    let sub: EntropySub = {
        let tx = tx.clone();
        Arc::new(move |r: EntropyReport| {
            let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(r);
        })
    };
    let unsub = s.subscribe_entropy(sub);
    let mut spiked: Option<EntropyReport> = None;
    let mut stable: Option<EntropyReport> = None;
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while spiked.is_none() || stable.is_none() {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            s.stop_sentinel();
            unsub();
            panic!(
                "sentinel reports missing: spiked={} stable={}",
                spiked.is_some(),
                stable.is_some()
            );
        }
        match rx.recv_timeout(left) {
            Ok(r) => {
                if !r.focus.is_empty() {
                    continue;
                }
                if r.spikes > 0 && r.mean > 0.05 {
                    spiked = Some(r);
                } else if r.spikes == 0 && r.max == 0.0 {
                    stable = Some(r);
                }
            }
            Err(_) => continue,
        }
    }
    let (spiked, stable) = (
        spiked.expect("spiked report"),
        stable.expect("stable report"),
    );
    unsub();
    assert_eq!(
        spiked.cells.len(),
        96,
        "cells = {}, want 96",
        spiked.cells.len()
    );
    // The menu appeared at the top-left: the spike must be localized there.
    let hot = spiked
        .cells
        .iter()
        .filter(|c| c.spike && c.rect.x0 < 600 && c.rect.y0 < 600)
        .count();
    assert!(
        hot > 0,
        "spike not localized at the menu: {:?}",
        &spiked.cells[..spiked.cells.len().min(12)]
    );
    assert!(
        stable.next > stable.interval,
        "a stable screen should slow probing down: {:?} → {:?}",
        stable.interval,
        stable.next
    );
    assert!(
        spiked.next < spiked.interval,
        "a spike should speed probing up: {:?} → {:?}",
        spiked.interval,
        spiked.next
    );
    // Focus watcher on a region.
    let sent = s.sentinel().expect("sentinel");
    sent.add_focus(
        "menu-area",
        Rect::new(0, 27, 520, 540),
        Duration::from_millis(1),
    );
    let foci = sent.foci();
    assert_eq!(foci.len(), 1, "foci = {foci:?}");
    s.stop_sentinel();
}

// ---------------------------------------------------------------------------
// Fake desktops for the window-closing and window-geometry tests
// (Go's close_scoped_test.go `fakeDesktop` and windowgeom_test.go `wdDesktop`)
// ---------------------------------------------------------------------------

/// The rectangle the synthetic screen draws a window's close button in (the
/// rightmost of the three header buttons; Go's `closeButtonRect`).
pub fn close_button_rect(r: Rect) -> Rect {
    Rect::new(r.x1 - 32, r.y0 + 2, r.x1 - 4, r.y0 + 26)
}

/// One window of the window-closing fake desktop (Go's `closeWin`).
#[derive(Clone, Debug, Default)]
pub struct CloseWin {
    pub id: i32,
    pub title: String,
    pub class: String,
    pub instance: String,
    pub rect: Rect,
    pub minimized: bool,
    /// The window manager's type ("NORMAL" when empty: UTILITY, DIALOG…).
    pub wtype: String,
}

/// A small stateful desktop for window-closing tests (Go's `fakeDesktop`):
/// the engine's clicks on a window's close button, Alt+F4 on the focused
/// window and the window manager's close command really close the window, so
/// every action can be checked against what is left open.
pub struct FakeDesktop {
    wins: Mutex<Vec<CloseWin>>,
}

impl FakeDesktop {
    /// A desktop holding `wins`.
    pub fn new(wins: Vec<CloseWin>) -> Arc<FakeDesktop> {
        Arc::new(FakeDesktop {
            wins: Mutex::new(wins),
        })
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<CloseWin>> {
        self.wins.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// The windows left open.
    pub fn wins(&self) -> Vec<CloseWin> {
        self.lock().clone()
    }
    /// The synthetic screen of the desktop.
    pub fn screen(&self) -> Arc<Frame> {
        let mut sc = new_synth_screen(1920, 1080).with_panel();
        for w in self.lock().iter() {
            if !w.minimized {
                sc = sc.with_window(w.rect);
            }
        }
        Arc::new(sc.img)
    }
    /// The window manager's window list (the host's spelling).
    pub fn windows_json(&self) -> String {
        let wins = self.lock();
        let mut list: Vec<Value> = Vec::new();
        for w in wins.iter() {
            let state: Vec<&str> = if w.minimized {
                vec!["_NET_WM_STATE_HIDDEN"]
            } else {
                Vec::new()
            };
            let wtype = if w.wtype.is_empty() {
                "NORMAL"
            } else {
                w.wtype.as_str()
            };
            list.push(json!({
                "id": w.id,
                "title": w.title,
                "class": w.class,
                "instance": w.instance,
                "visible": !w.minimized,
                "state": state,
                "position": {"x": w.rect.x0, "y": w.rect.y0},
                "size": {"width": w.rect.w(), "height": w.rect.h()},
                "windowType": wtype,
            }));
        }
        json!({"windows": list}).to_string()
    }
    fn remove_locked(wins: &mut Vec<CloseWin>, id: i32) -> bool {
        if let Some(i) = wins.iter().position(|w| w.id == id) {
            wins.remove(i);
            return true;
        }
        false
    }
    /// Removes the window with `id` (true when it was open).
    pub fn remove(&self, id: i32) -> bool {
        FakeDesktop::remove_locked(&mut self.lock(), id)
    }
    /// Whether the window with `id` is still open.
    pub fn has(&self, id: i32) -> bool {
        self.lock().iter().any(|w| w.id == id)
    }
    /// Applies a click: on a visible window's close button that window
    /// closes, anywhere else nothing happens.
    pub fn on_click(&self, x: i32, y: i32) {
        let mut wins = self.lock();
        let id = wins
            .iter()
            .find(|w| !w.minimized && close_button_rect(w.rect).pad(2).contains_point(x, y))
            .map(|w| w.id);
        if let Some(id) = id {
            FakeDesktop::remove_locked(&mut wins, id);
        }
    }
    /// Applies a window-manager close command by window id.
    pub fn on_command(&self, cmd: &str) {
        let mut wins = self.lock();
        if let Some(m) = re_wmctrl_close().captures(cmd) {
            if let Ok(id) = i32::from_str_radix(&m[1], 16) {
                FakeDesktop::remove_locked(&mut wins, id);
            }
        }
        if let Some(m) = re_xdotool_close().captures(cmd) {
            if let Ok(id) = m[1].parse::<i32>() {
                FakeDesktop::remove_locked(&mut wins, id);
            }
        }
    }
}

pub fn re_wmctrl_close() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"wmctrl -i -c 0x([0-9a-fA-F]+)").expect("static regex"))
}

pub fn re_xdotool_close() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"xdotool windowclose ([0-9]+)").expect("static regex"))
}

/// Applies the engine's actions to a [`FakeDesktop`] (Go's `desktopActuator`).
pub struct DesktopActuator {
    inner: Arc<FakeActuator>,
    d: Arc<FakeDesktop>,
}

impl DesktopActuator {
    /// A new actuator acting on `d`.
    pub fn new(d: Arc<FakeDesktop>) -> Arc<DesktopActuator> {
        Arc::new(DesktopActuator {
            inner: FakeActuator::new(),
            d,
        })
    }
    /// The left clicks recorded.
    pub fn clicks(&self) -> Vec<(i32, i32)> {
        self.inner.clicks()
    }
    /// The keys recorded.
    pub fn keys(&self) -> Vec<String> {
        self.inner.keys()
    }
    /// The double clicks recorded.
    pub fn double_clicks(&self) -> Vec<(i32, i32)> {
        self.inner.double_clicks()
    }
    /// The right clicks recorded.
    pub fn right_clicks(&self) -> Vec<(i32, i32)> {
        self.inner.right_clicks()
    }
    /// The commands recorded.
    pub fn commands(&self) -> Vec<String> {
        self.inner.commands()
    }
}

impl Actuator for DesktopActuator {
    fn click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        let _ = self.inner.click(ctx, x, y);
        self.d.on_click(x, y);
        Ok(())
    }
    fn double_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.inner.double_click(ctx, x, y)
    }
    fn right_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.inner.right_click(ctx, x, y)
    }
    fn move_to(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.inner.move_to(ctx, x, y)
    }
    fn type_text(&self, ctx: &Ctx, text: &str) -> anyhow::Result<()> {
        self.inner.type_text(ctx, text)
    }
    fn tap_key(&self, ctx: &Ctx, key: &str, mods: Option<&[String]>) -> anyhow::Result<()> {
        self.inner.tap_key(ctx, key, mods)
    }
    fn scroll(&self, ctx: &Ctx, x: i32, y: i32, amount: i32) -> anyhow::Result<()> {
        self.inner.scroll(ctx, x, y, amount)
    }
    fn drag_to(&self, ctx: &Ctx, x: i32, y: i32, to_x: i32, to_y: i32) -> anyhow::Result<()> {
        self.inner.drag_to(ctx, x, y, to_x, to_y)
    }
    fn run(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        let _ = self.inner.run(ctx, command);
        self.d.on_command(command);
        Ok(())
    }
    fn run_sync(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        let _ = self.inner.run_sync(ctx, command);
        self.d.on_command(command);
        Ok(())
    }
}

/// Runs a closing request against the fake desktop (Go's `runCloseRequest`).
pub fn run_close_request(
    d: &Arc<FakeDesktop>,
    request: &str,
) -> (Arc<FakeReporter>, Arc<DesktopActuator>) {
    init_test_scale();
    let s = new_test_space();
    let act = DesktopActuator::new(d.clone());
    let rep = FakeReporter::new();
    let cap: CaptureFn = {
        let d = d.clone();
        Arc::new(move |_ctx: &Ctx| Ok(d.screen()))
    };
    let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> = {
        let d = d.clone();
        Arc::new(move |_ctx: &Ctx| Ok(d.windows_json()))
    };
    let mut r = Runner::new(RunnerDeps {
        space: Some(s),
        task_id: "close-test".to_string(),
        request: request.to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(cap),
        windows: Some(wins),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        retry_delay: Duration::from_millis(1),
        max_time: Duration::from_secs(120),
        ..Default::default()
    });
    let _ = r.run(&Ctx::background());
    (rep, act)
}

/// The visible application windows of a window list JSON (Go's
/// `visibleAppWindowsFromJSON`).
pub fn visible_app_windows_from_json(js: &str) -> Vec<X11Window> {
    let obs = Observation::new_shared(0, None, None);
    obs.set_windows(js);
    x11_windows_of(&obs)
        .into_iter()
        .filter(|w| w.app() && !w.minimized)
        .collect()
}

// ---- A fake desktop with real window-manager behaviour (Go: wdDesktop) ----

/// A line of text drawn on a fake window (read by the letter reader).
#[derive(Clone, Debug, Default)]
pub struct WdText {
    pub text: String,
    pub x: i32,
    pub y: i32,
}

/// A button drawn on a fake window with a readable caption.
#[derive(Clone, Debug, Default)]
pub struct WdButton {
    pub label: String,
    pub rect: Rect,
    pub positive: bool,
}

/// One window of the fake desktop: the window manager's record of it (frame
/// geometry, maximized state, minimum size) and what its pixels look like.
#[derive(Clone, Debug, Default)]
pub struct WdWin {
    pub id: u32,
    pub title: String,
    pub class: String,
    pub instance: String,
    pub rect: Rect,
    pub maximized: bool,
    pub fullscreen: bool,
    pub minimized: bool,
    /// The frame before maximizing.
    pub saved: Rect,
    /// The window manager's minimum frame size.
    pub min_w: i32,
    pub min_h: i32,
    pub active: bool,
    pub stack_rank: i32,
    /// The header is drawn without window buttons (unfocused theme).
    pub no_buttons: bool,
    /// Closing it raises the program's own confirmation dialog first.
    pub confirm_close: bool,
    /// Closing it raises the editor's "Save changes?" dialog (the document's
    /// name as shown: "Untitled 1", "notes.txt").
    pub save_dialog: String,
    /// A crash reporter: its Close button closes it, Restart/Send do not.
    pub crash_dialog: bool,
    /// The window manager's type ("normal" when empty; "dialog" for a dialog).
    pub kind: String,
    /// For a dialog window: the id of the window it asks about.
    pub dialog_of: u32,
    /// Virtual desktop the window is on (0-based).
    pub desktop: i32,
    /// Readable text lines drawn on the window (a dialog's words).
    pub texts: Vec<WdText>,
    /// Readable buttons drawn on the window (a dialog's answers).
    pub buttons: Vec<WdButton>,
}

struct WdState {
    wins: Vec<WdWin>,
    docks: Vec<Rect>,
    dialog_clicks: Vec<String>,
    cur_desktop: i32,
}

/// A fake desktop with real window-manager behaviour (Go's `wdDesktop`).
pub struct WdDesktop {
    st: Mutex<WdState>,
    w: i32,
    h: i32,
    top_panel_h: i32,
    ndesktops: i32,
}

impl WdDesktop {
    /// A 1920×1080 desktop with a 27px top panel.
    pub fn new() -> Arc<WdDesktop> {
        Arc::new(WdDesktop {
            st: Mutex::new(WdState {
                wins: Vec::new(),
                docks: Vec::new(),
                dialog_clicks: Vec::new(),
                cur_desktop: 0,
            }),
            w: 1920,
            h: 1080,
            top_panel_h: 27,
            ndesktops: 0,
        })
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, WdState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Adds a window, returning its id (Go: `d.add(&wdWin{…})`).
    pub fn add(&self, mut w: WdWin) -> u32 {
        let mut st = self.lock();
        if w.stack_rank == 0 {
            w.stack_rank = st.wins.len() as i32 + 1;
        }
        let id = w.id;
        st.wins.push(w);
        id
    }
    /// The window with `id`, when present.
    pub fn by_id(&self, id: u32) -> Option<WdWin> {
        self.lock().wins.iter().find(|w| w.id == id).cloned()
    }
    /// Applies `f` to the window with `id`.
    pub fn update(&self, id: u32, f: impl FnOnce(&mut WdWin)) {
        if let Some(w) = self.lock().wins.iter_mut().find(|w| w.id == id) {
            f(w);
        }
    }
    /// The ids of the windows currently listed.
    pub fn ids(&self) -> Vec<u32> {
        self.lock().wins.iter().map(|w| w.id).collect()
    }
    /// The window titles currently listed.
    pub fn titles(&self) -> Vec<String> {
        self.lock().wins.iter().map(|w| w.title.clone()).collect()
    }
    /// The captions of the dialog buttons clicked, in order.
    pub fn dialog_clicks(&self) -> Vec<String> {
        self.lock().dialog_clicks.clone()
    }
    /// The virtual desktop shown now (0-based).
    pub fn cur_desktop(&self) -> i32 {
        self.lock().cur_desktop
    }
    /// Switches the shown virtual desktop (0-based).
    pub fn set_cur_desktop(&self, d: i32) {
        self.lock().cur_desktop = d;
    }
    /// Puts up the program's close-confirmation dialog for the window `id`
    /// (Go: `(d *wdDesktop) openCloseDialog`).
    pub fn open_close_dialog(&self, id: u32) {
        let mut st = self.lock();
        if let Some(w) = st.wins.iter().find(|w| w.id == id).cloned() {
            wd_open_close_dialog(&mut st, &w);
        }
    }
    fn desktop_count(&self) -> i32 {
        if self.ndesktops > 0 {
            self.ndesktops
        } else {
            4
        }
    }
    fn remove_locked(st: &mut WdState, id: u32) {
        if let Some(i) = st.wins.iter().position(|w| w.id == id) {
            st.wins.remove(i);
        }
    }
    /// Removes the window with `id` (Go: `(d *wdDesktop) remove`).
    pub fn remove(&self, id: u32) {
        WdDesktop::remove_locked(&mut self.lock(), id);
    }
    /// The desktop's docks (panel/dock windows the window manager lists).
    pub fn set_docks(&self, docks: Vec<Rect>) {
        self.lock().docks = docks;
    }
    /// The synthetic screen: the top panel, the docks and every non-minimized
    /// window.
    pub fn screen(&self) -> Arc<Frame> {
        let st = self.lock();
        let mut sc = new_synth_screen(self.w as u32, self.h as u32);
        if self.top_panel_h > 0 {
            sc = sc.with_panel();
        }
        for r in &st.docks {
            fill(&mut sc.img, *r, PANEL_COLOR);
        }
        for w in &st.wins {
            if w.minimized {
                continue;
            }
            draw_wd_window(&mut sc.img, w, self.w, self.h);
        }
        Arc::new(sc.img)
    }
    /// The window manager's window list (its own spelling with `state`,
    /// `stackRank`, `desktop`, plus the docks).
    pub fn windows_json(&self) -> String {
        let st = self.lock();
        let mut list: Vec<Value> = Vec::new();
        for w in &st.wins {
            let mut state: Vec<&str> = Vec::new();
            if w.maximized {
                state.push("_NET_WM_STATE_MAXIMIZED_VERT");
                state.push("_NET_WM_STATE_MAXIMIZED_HORZ");
            }
            if w.fullscreen {
                state.push("_NET_WM_STATE_FULLSCREEN");
            }
            if w.minimized {
                state.push("_NET_WM_STATE_HIDDEN");
            }
            let kind = if w.kind.is_empty() {
                "normal"
            } else {
                w.kind.as_str()
            };
            list.push(json!({
                "id": w.id,
                "title": w.title,
                "class": w.class,
                "instance": w.instance,
                "type": kind,
                "x": w.rect.x0,
                "y": w.rect.y0,
                "width": w.rect.w(),
                "height": w.rect.h(),
                "visible": !w.minimized,
                "active": w.active,
                "state": state,
                "stackRank": w.stack_rank,
                "desktop": w.desktop,
            }));
        }
        for (i, r) in st.docks.iter().enumerate() {
            list.push(json!({
                "id": 90000 + i as u32,
                "title": "panel",
                "class": "panel",
                "instance": "panel",
                "type": "dock",
                "x": r.x0,
                "y": r.y0,
                "width": r.w(),
                "height": r.h(),
                "visible": true,
                "stackRank": 50 + i as i32,
            }));
        }
        json!({"windows": list, "desktop": st.cur_desktop, "desktops": self.desktop_count()})
            .to_string()
    }
}

/// Draws one window of the fake desktop: its body, header, text lines,
/// buttons and (unless `no_buttons`) the three header buttons (Go's
/// `drawWDWindow`).
pub fn draw_wd_window(img: &mut Frame, w: &WdWin, sw: i32, sh: i32) {
    let vis = w.rect.clamp(sw, sh);
    if vis.is_empty() {
        return;
    }
    fill(img, vis, WINDOW_BODY);
    let hdr = Rect::new(vis.x0, vis.y0, vis.x1, vis.y1.min(vis.y0 + 28)).clamp(sw, sh);
    if hdr.area() > 0 {
        fill(img, hdr, WINDOW_HEADER);
    }
    for t in &w.texts {
        draw_wd_text(img, 18, &t.text, t.x, t.y);
    }
    for b in &w.buttons {
        fill(img, b.rect, BUTTON_FACE);
        draw_wd_text(img, 15, &b.label, b.rect.x0 + 8, b.rect.y0 + 5);
    }
    if w.no_buttons {
        return;
    }
    // three buttons: minimize, maximize, close (rightmost), as the synth
    // screen draws them
    for (i, bx) in [w.rect.x1 - 96, w.rect.x1 - 64, w.rect.x1 - 32]
        .into_iter()
        .enumerate()
    {
        let br = Rect::new(bx, w.rect.y0 + 2, bx + 28, w.rect.y0 + 26).clamp(sw, sh);
        if br.is_empty() {
            continue;
        }
        fill(img, br, BUTTON_FACE);
        let (gx, gy) = (bx + 9, w.rect.y0 + 9);
        match i {
            0 => {
                fill(img, Rect::new(gx, gy + 8, gx + 10, gy + 10), TEXT_DARK);
            }
            1 => {
                fill(img, Rect::new(gx, gy, gx + 10, gy + 2), TEXT_DARK);
                fill(img, Rect::new(gx, gy + 8, gx + 10, gy + 10), TEXT_DARK);
                fill(img, Rect::new(gx, gy, gx + 2, gy + 10), TEXT_DARK);
                fill(img, Rect::new(gx + 8, gy, gx + 10, gy + 10), TEXT_DARK);
            }
            _ => {
                for k in 0..10 {
                    fill(
                        img,
                        Rect::new(gx + k, gy + k, gx + k + 1, gy + k + 1),
                        TEXT_DARK,
                    );
                    fill(
                        img,
                        Rect::new(gx + 9 - k, gy + k, gx + 10 - k, gy + k + 1),
                        TEXT_DARK,
                    );
                }
            }
        }
    }
}

/// The embedded face's metrics at `px` pixels: `(ascent_ceil, height_ceil)`
/// (Go's `face.Metrics().Ascent.Ceil()` / `Height.Ceil()`).
fn test_face_metrics(px: f32) -> (i32, i32) {
    let Ok(font) = FontArc::try_from_vec(wd_font()) else {
        return (0, 0);
    };
    let em = font.units_per_em().unwrap_or(1000.0).max(1.0);
    let height_unscaled = {
        let h = font.height_unscaled();
        if h > 0.0 { h } else { 1.0 }
    };
    let scale = PxScale::from(px * height_unscaled / em);
    let scaled = font.as_scaled(scale);
    (scaled.ascent().ceil() as i32, scaled.height().ceil() as i32)
}

/// The font the fake-desktop text is drawn in (Go's `wdFontBytes`: the regular
/// DejaVuSans, else the bold DejaVuSans, else LiberationSans; the embedded
/// mono font when the machine has none).
fn wd_font() -> Vec<u8> {
    static FONT: OnceLock<Vec<u8>> = OnceLock::new();
    FONT.get_or_init(|| {
        for p in [
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        ] {
            if let Ok(raw) = std::fs::read(p) {
                if !raw.is_empty() {
                    return raw;
                }
            }
        }
        TEST_FONT.to_vec()
    })
    .clone()
}

/// Paints a line of text on the fake desktop with a real font (Go's
/// `drawWDText`), returning the text's box.
pub fn draw_wd_text(img: &mut Frame, px: i32, text: &str, x: i32, y: i32) -> Rect {
    let Ok(font) = FontArc::try_from_vec(wd_font()) else {
        return Rect::default();
    };
    let em = font.units_per_em().unwrap_or(1000.0).max(1.0);
    let height_unscaled = {
        let h = font.height_unscaled();
        if h > 0.0 { h } else { 1.0 }
    };
    let scale = PxScale::from(px as f32 * height_unscaled / em);
    let scaled = font.as_scaled(scale);
    let asc = scaled.ascent().ceil() as i32;
    draw_text_at_with(img, &font, scale, text, x, y + asc, [20, 20, 20, 255]);
    // Measure the drawn width like Go's Drawer.MeasureString.
    let mut pen = 0.0f32;
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if let Some(p) = prev {
            pen += scaled.kern(font.glyph_id(p), font.glyph_id(c));
        }
        pen += scaled.h_advance(font.glyph_id(c));
        prev = Some(c);
    }
    Rect::new(
        x - 2,
        y,
        x + pen.ceil() as i32 + 2,
        y + scaled.height().ceil() as i32 + 6,
    )
}

fn re_wd(cell: &'static OnceLock<regex::Regex>, pat: &str) -> &'static regex::Regex {
    cell.get_or_init(|| regex::Regex::new(pat).expect("static regex"))
}

fn re_wd_to_desk() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    re_wd(&RE, r"wmctrl -i -r 0x([0-9a-fA-F]+) -t ([0-9]+)")
}
fn re_wd_xd_to_desk() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    re_wd(&RE, r"xdotool set_desktop_for_window ([0-9]+) ([0-9]+)")
}
fn re_wd_switch() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    re_wd(&RE, r"wmctrl -s ([0-9]+)")
}
fn re_wd_xd_switch() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    re_wd(&RE, r"xdotool set_desktop ([0-9]+)")
}
fn re_wd_unmax() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    re_wd(&RE, r"wmctrl -i -r 0x([0-9a-fA-F]+) -b remove,([a-z_,]+)")
}
fn re_wd_max() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    re_wd(
        &RE,
        r"wmctrl -i -r 0x([0-9a-fA-F]+) -b add,maximized_vert,maximized_horz",
    )
}
fn re_wd_edge() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    re_wd(
        &RE,
        r"wmctrl -i -r 0x([0-9a-fA-F]+) -e 0,(-?[0-9]+),(-?[0-9]+),(-?[0-9]+),(-?[0-9]+)",
    )
}
fn re_wd_act() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    re_wd(&RE, r"wmctrl -i -a 0x([0-9a-fA-F]+)")
}
fn re_wd_close() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    re_wd(&RE, r"wmctrl -i -c 0x([0-9a-fA-F]+)")
}
fn re_wd_xd_close() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    re_wd(&RE, r"xdotool windowclose ([0-9]+)")
}
fn re_wd_xd_size() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    re_wd(&RE, r"xdotool windowsize ([0-9]+) ([0-9]+) ([0-9]+)")
}
fn re_wd_xd_move() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    re_wd(&RE, r"xdotool windowmove ([0-9]+) (-?[0-9]+) (-?[0-9]+)")
}

fn parse_hex_id(s: &str) -> Option<u32> {
    u32::from_str_radix(s, 16).ok()
}

/// Applies one window-manager / xdotool command to the fake desktop (Go's
/// `(d *wdDesktop) onCommand`).
fn wd_on_command(st: &mut WdState, d_w: i32, d_h: i32, cmd: &str) {
    // Moving a window to another workspace and switching workspaces.
    for m in re_wd_to_desk().captures_iter(cmd) {
        if let Some(id) = parse_hex_id(&m[1]) {
            if let Some(w) = st.wins.iter_mut().find(|w| w.id == id) {
                w.desktop = m[2].parse().unwrap_or(0);
            }
        }
    }
    for m in re_wd_xd_to_desk().captures_iter(cmd) {
        if let Ok(id) = m[1].parse::<u32>() {
            if let Some(w) = st.wins.iter_mut().find(|w| w.id == id) {
                w.desktop = m[2].parse().unwrap_or(0);
            }
        }
    }
    if let Some(m) = re_wd_switch().captures(cmd) {
        st.cur_desktop = m[1].parse().unwrap_or(0);
    }
    for m in re_wd_xd_switch().captures_iter(cmd) {
        st.cur_desktop = m[1].parse().unwrap_or(0);
    }
    for m in re_wd_unmax().captures_iter(cmd) {
        let Some(id) = parse_hex_id(&m[1]) else {
            continue;
        };
        let Some(w) = st.wins.iter_mut().find(|w| w.id == id) else {
            continue;
        };
        let props = format!(",{},", &m[2]);
        let was = w.maximized || w.fullscreen;
        if props.contains(",maximized_vert,") || props.contains(",maximized_horz,") {
            w.maximized = false;
        }
        if props.contains(",fullscreen,") {
            w.fullscreen = false;
        }
        if was && !w.maximized && !w.fullscreen && !w.saved.is_empty() {
            w.rect = w.saved;
        }
    }
    if let Some(m) = re_wd_max().captures(cmd) {
        if let Some(id) = parse_hex_id(&m[1]) {
            if let Some(w) = st.wins.iter_mut().find(|w| w.id == id) {
                if !w.maximized {
                    w.saved = w.rect;
                    w.maximized = true;
                    w.rect = Rect::new(0, 27, d_w, d_h - 27);
                }
            }
        }
    }
    if let Some(m) = re_wd_edge().captures(cmd) {
        if let Some(id) = parse_hex_id(&m[1]) {
            if let Some(w) = st.wins.iter_mut().find(|w| w.id == id) {
                let x: i32 = m[2].parse().unwrap_or(0);
                let y: i32 = m[3].parse().unwrap_or(0);
                let mut wd: i32 = m[4].parse().unwrap_or(0);
                let mut ht: i32 = m[5].parse().unwrap_or(0);
                w.maximized = false;
                w.fullscreen = false;
                if w.min_w > 0 && wd < w.min_w {
                    wd = w.min_w;
                }
                if w.min_h > 0 && ht < w.min_h {
                    ht = w.min_h;
                }
                w.rect = Rect::new(x, y, x + wd, y + ht);
            }
        }
    } else if let Some(m) = re_wd_xd_size().captures(cmd) {
        if let Ok(id) = m[1].parse::<u32>() {
            if let Some(w) = st.wins.iter_mut().find(|w| w.id == id) {
                let mut wd: i32 = m[2].parse().unwrap_or(0);
                let mut ht: i32 = m[3].parse().unwrap_or(0);
                w.maximized = false;
                w.fullscreen = false;
                if w.min_w > 0 && wd < w.min_w {
                    wd = w.min_w;
                }
                if w.min_h > 0 && ht < w.min_h {
                    ht = w.min_h;
                }
                w.rect.x1 = w.rect.x0 + wd;
                w.rect.y1 = w.rect.y0 + ht;
            }
        }
    }
    if let Some(m) = re_wd_xd_move().captures(cmd) {
        if let Ok(id) = m[1].parse::<u32>() {
            if let Some(w) = st.wins.iter_mut().find(|w| w.id == id) {
                let x: i32 = m[2].parse().unwrap_or(0);
                let y: i32 = m[3].parse().unwrap_or(0);
                w.rect = Rect::new(x, y, x + w.rect.w(), y + w.rect.h());
            }
        }
    }
    for m in re_wd_act().captures_iter(cmd) {
        if let Some(id) = parse_hex_id(&m[1]) {
            for w in st.wins.iter_mut() {
                if w.id == id {
                    w.minimized = false; // wmctrl -a de-iconifies the window as it activates it
                }
                w.active = w.id == id;
            }
        }
    }
    if let Some(m) = re_wd_close().captures(cmd) {
        if let Some(id) = parse_hex_id(&m[1]) {
            wd_close_requested(st, id);
        }
    }
    if let Some(m) = re_wd_xd_close().captures(cmd) {
        if let Ok(id) = m[1].parse::<u32>() {
            wd_close_requested(st, id);
        }
    }
}

/// Closes a window the way the window manager or its own close button does:
/// a window with work still running puts up its confirmation dialog instead
/// of closing (Go's `(d *wdDesktop) closeRequested`).
fn wd_close_requested(st: &mut WdState, id: u32) {
    let Some(w) = st.wins.iter().find(|w| w.id == id).cloned() else {
        return;
    };
    if w.dialog_of != 0 {
        // the dialog's own close button cancels it
        WdDesktop::remove_locked(st, id);
        return;
    }
    if w.confirm_close {
        wd_open_close_dialog(st, &w);
        return;
    }
    if !w.save_dialog.is_empty() {
        wd_open_save_dialog(st, &w);
        return;
    }
    WdDesktop::remove_locked(st, id);
}

/// Puts up the editor's "Save changes?" dialog for `w`, as Mousepad does for
/// a modified document: Cancel / Discard Changes / Save (Go's `openSaveDialog`).
fn wd_open_save_dialog(st: &mut WdState, w: &WdWin) {
    if st.wins.iter().any(|o| o.dialog_of == w.id) {
        return;
    }
    let dlg = Rect::new(
        w.rect.x0 + 150,
        w.rect.y0 + 120,
        w.rect.x0 + 640,
        w.rect.y0 + 330,
    );
    let cancel = Rect::new(dlg.x0 + 60, dlg.y1 - 56, dlg.x0 + 160, dlg.y1 - 16);
    let discard = Rect::new(dlg.x0 + 180, dlg.y1 - 56, dlg.x0 + 340, dlg.y1 - 16);
    let save = Rect::new(dlg.x0 + 360, dlg.y1 - 56, dlg.x0 + 470, dlg.y1 - 16);
    let untitled = w.save_dialog.to_lowercase().starts_with("untitled");
    let dw = WdWin {
        id: 900 + w.id,
        title: "Save changes?".to_string(),
        class: w.class.clone(),
        instance: w.instance.clone(),
        kind: "dialog".to_string(),
        rect: dlg,
        dialog_of: w.id,
        active: true,
        stack_rank: 40,
        texts: vec![
            WdText {
                text: format!(
                    "Save changes to document \"{}\" before closing?",
                    w.save_dialog
                ),
                x: dlg.x0 + 24,
                y: dlg.y0 + 44,
            },
            WdText {
                text: "If you don't save, changes will be permanently lost.".to_string(),
                x: dlg.x0 + 24,
                y: dlg.y0 + 82,
            },
        ],
        buttons: vec![
            WdButton {
                label: "Cancel".to_string(),
                rect: cancel,
                positive: false,
            },
            WdButton {
                label: "Discard Changes".to_string(),
                rect: discard,
                positive: true,
            },
            WdButton {
                label: "_Save".to_string(),
                rect: save,
                positive: !untitled,
            },
        ],
        ..Default::default()
    };
    st.wins.push(dw);
    let id = 900 + w.id;
    for o in st.wins.iter_mut() {
        o.active = o.id == id;
    }
}

/// Puts up the program's close-confirmation dialog for `w`: the "Warning"
/// dialog with its "Close window? There is still a process running." text and
/// its Cancel / Close Window answers (Go's `openCloseDialog`).
fn wd_open_close_dialog(st: &mut WdState, w: &WdWin) {
    if st.wins.iter().any(|o| o.dialog_of == w.id) {
        return;
    }
    let dlg = Rect::new(
        w.rect.x0 + 150,
        w.rect.y0 + 120,
        w.rect.x0 + 590,
        w.rect.y0 + 320,
    );
    let cancel = Rect::new(dlg.x0 + 170, dlg.y1 - 56, dlg.x0 + 270, dlg.y1 - 16);
    let close_btn = Rect::new(dlg.x0 + 290, dlg.y1 - 56, dlg.x0 + 430, dlg.y1 - 16);
    let dw = WdWin {
        id: 900 + w.id,
        title: "Warning".to_string(),
        class: w.class.clone(),
        instance: w.instance.clone(),
        rect: dlg,
        dialog_of: w.id,
        active: true,
        stack_rank: 40,
        texts: vec![
            WdText {
                text: "Close window?".to_string(),
                x: dlg.x0 + 24,
                y: dlg.y0 + 44,
            },
            WdText {
                text: "There is still a process running.".to_string(),
                x: dlg.x0 + 24,
                y: dlg.y0 + 82,
            },
        ],
        buttons: vec![
            WdButton {
                label: "Cancel".to_string(),
                rect: cancel,
                positive: false,
            },
            WdButton {
                label: "Close Window".to_string(),
                rect: close_btn,
                positive: true,
            },
        ],
        ..Default::default()
    };
    st.wins.push(dw);
    let id = 900 + w.id;
    for o in st.wins.iter_mut() {
        o.active = o.id == id;
    }
}

/// Applies a click on the fake desktop (Go's `(a *wdActuator) Click`).
fn wd_click(d: &WdDesktop, x: i32, y: i32) {
    let mut st = d.lock();
    // a dialog's answer button: the positive one closes the window it asks
    // about; the negative one only closes the dialog (leaves the window open)
    let mut clicked: Option<(u32, String, bool, u32, bool)> = None;
    let mut dialog_close = false;
    for w in st.wins.iter() {
        if w.minimized || (w.dialog_of == 0 && !w.crash_dialog) {
            continue;
        }
        for b in w.buttons.iter() {
            if b.rect.contains_point(x, y) {
                clicked = Some((
                    w.id,
                    b.label.clone(),
                    b.positive,
                    w.dialog_of,
                    w.crash_dialog,
                ));
                break;
            }
        }
        if clicked.is_some() {
            break;
        }
        // the dialog's own close button cancels the close it asks about
        if close_button_rect(w.rect).pad(2).contains_point(x, y) {
            dialog_close = true;
            break;
        }
    }
    if let Some((id, label, positive, comp, crash)) = clicked {
        st.dialog_clicks.push(label);
        if crash {
            if positive {
                WdDesktop::remove_locked(&mut st, id); // "Close" closes the reporter; Restart/Send do not
            }
            return;
        }
        WdDesktop::remove_locked(&mut st, id);
        if positive {
            WdDesktop::remove_locked(&mut st, comp);
        }
        return;
    }
    if dialog_close {
        let id = st
            .wins
            .iter()
            .find(|w| {
                !w.minimized
                    && (w.dialog_of != 0 || w.crash_dialog)
                    && close_button_rect(w.rect).pad(2).contains_point(x, y)
            })
            .map(|w| w.id)
            .unwrap_or(0);
        st.dialog_clicks.push("(dialog close)".to_string());
        if id != 0 {
            WdDesktop::remove_locked(&mut st, id);
        }
        return;
    }
    // a click on a window's close button closes it (or raises its own
    // confirmation dialog first, as xfce4-terminal does with a running process)
    let close_id = st
        .wins
        .iter()
        .find(|w| {
            !w.minimized
                && !w.no_buttons
                && w.dialog_of == 0
                && close_button_rect(w.rect).pad(2).contains_point(x, y)
        })
        .map(|w| w.id);
    if let Some(id) = close_id {
        wd_close_requested(&mut st, id);
        return;
    }
    // a click inside a window focuses it
    let focus_id = st
        .wins
        .iter()
        .find(|w| !w.minimized && w.rect.contains_point(x, y))
        .map(|w| w.id);
    if let Some(id) = focus_id {
        for o in st.wins.iter_mut() {
            o.active = o.id == id;
        }
    }
}

/// Applies a key press on the fake desktop: Alt+F4 closes the focused window,
/// Enter answers the active dialog with its default (positive) button (Go's
/// `(a *wdActuator) TapKey` extra behaviour).
fn wd_tap_key(d: &WdDesktop, key: &str, mods: Option<&[String]>) {
    if key == "f4" {
        if let Some(m) = mods {
            if m.iter().any(|x| x == "alt") {
                let mut st = d.lock();
                if let Some(id) = st.wins.iter().find(|w| w.active).map(|w| w.id) {
                    wd_close_requested(&mut st, id);
                }
                return;
            }
        }
    }
    if key == "enter" {
        let mut st = d.lock();
        if let Some((id, comp)) = st
            .wins
            .iter()
            .find(|w| w.dialog_of != 0 && w.active)
            .map(|w| (w.id, w.dialog_of))
        {
            st.dialog_clicks.push("(enter)".to_string());
            WdDesktop::remove_locked(&mut st, id);
            WdDesktop::remove_locked(&mut st, comp);
        }
    }
}

/// Applies the engine's actions to a [`WdDesktop`] (Go's `wdActuator`).
pub struct WdActuator {
    inner: Arc<FakeActuator>,
    d: Arc<WdDesktop>,
}

impl WdActuator {
    /// A new actuator acting on `d`.
    pub fn new(d: Arc<WdDesktop>) -> Arc<WdActuator> {
        Arc::new(WdActuator {
            inner: FakeActuator::new(),
            d,
        })
    }
    /// The left clicks recorded.
    pub fn clicks(&self) -> Vec<(i32, i32)> {
        self.inner.clicks()
    }
    /// The keys recorded.
    pub fn keys(&self) -> Vec<String> {
        self.inner.keys()
    }
    /// The double clicks recorded.
    pub fn double_clicks(&self) -> Vec<(i32, i32)> {
        self.inner.double_clicks()
    }
    /// The right clicks recorded.
    pub fn right_clicks(&self) -> Vec<(i32, i32)> {
        self.inner.right_clicks()
    }
    /// The commands recorded.
    pub fn commands(&self) -> Vec<String> {
        self.inner.commands()
    }
    /// The drags recorded.
    pub fn drags(&self) -> Vec<[i32; 4]> {
        self.inner.drags()
    }
    /// The texts typed.
    pub fn typed(&self) -> Vec<String> {
        self.inner.typed()
    }
}

impl Actuator for WdActuator {
    fn click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        let _ = self.inner.click(ctx, x, y);
        wd_click(&self.d, x, y);
        Ok(())
    }
    fn double_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        let _ = self.inner.double_click(ctx, x, y);
        wd_click(&self.d, x, y);
        Ok(())
    }
    fn right_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.inner.right_click(ctx, x, y)
    }
    fn move_to(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.inner.move_to(ctx, x, y)
    }
    fn type_text(&self, ctx: &Ctx, text: &str) -> anyhow::Result<()> {
        self.inner.type_text(ctx, text)
    }
    fn tap_key(&self, ctx: &Ctx, key: &str, mods: Option<&[String]>) -> anyhow::Result<()> {
        let _ = self.inner.tap_key(ctx, key, mods);
        wd_tap_key(&self.d, key, mods);
        Ok(())
    }
    fn scroll(&self, ctx: &Ctx, x: i32, y: i32, amount: i32) -> anyhow::Result<()> {
        self.inner.scroll(ctx, x, y, amount)
    }
    fn drag_to(&self, ctx: &Ctx, x: i32, y: i32, to_x: i32, to_y: i32) -> anyhow::Result<()> {
        self.inner.drag_to(ctx, x, y, to_x, to_y)
    }
    fn run(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        let _ = self.inner.run(ctx, command);
        wd_on_command(&mut self.d.lock(), self.d.w, self.d.h, command);
        Ok(())
    }
    fn run_sync(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        let _ = self.inner.run_sync(ctx, command);
        wd_on_command(&mut self.d.lock(), self.d.w, self.d.h, command);
        Ok(())
    }
}

/// Runs a request against the fake desktop (Go's `runWD`).
pub fn run_wd(d: &Arc<WdDesktop>, request: &str) -> (Arc<FakeReporter>, Arc<WdActuator>, Runner) {
    init_test_scale();
    let s = new_test_space();
    let act = WdActuator::new(d.clone());
    let rep = FakeReporter::new();
    let cap: CaptureFn = {
        let d = d.clone();
        Arc::new(move |_ctx: &Ctx| Ok(d.screen()))
    };
    let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> = {
        let d = d.clone();
        Arc::new(move |_ctx: &Ctx| Ok(d.windows_json()))
    };
    let mut r = Runner::new(RunnerDeps {
        space: Some(s),
        task_id: "wd".to_string(),
        request: request.to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(cap),
        windows: Some(wins),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        retry_delay: Duration::from_millis(1),
        max_time: Duration::from_secs(120),
        ..Default::default()
    });
    let _ = r.run(&Ctx::background());
    (rep, act, r)
}

/// Runs a request against the fake desktop on the given space (Go's
/// `r3amRunner`).
pub fn r3am_runner(
    s: &Arc<Space>,
    d: &Arc<WdDesktop>,
    request: &str,
) -> (Arc<FakeReporter>, Arc<WdActuator>, Runner) {
    init_test_scale();
    let act = WdActuator::new(d.clone());
    let rep = FakeReporter::new();
    let cap: CaptureFn = {
        let d = d.clone();
        Arc::new(move |_ctx: &Ctx| Ok(d.screen()))
    };
    let wins: Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync> = {
        let d = d.clone();
        Arc::new(move |_ctx: &Ctx| Ok(d.windows_json()))
    };
    let mut r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "r3am".to_string(),
        request: request.to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(cap),
        windows: Some(wins),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(2),
        retry_delay: Duration::from_millis(1),
        max_time: Duration::from_secs(120),
        ..Default::default()
    });
    let _ = r.run(&Ctx::background());
    (rep, act, r)
}

/// An actuator that does nothing the desktop would react to: the window
/// stays open whatever the engine tries (Go's `stuckActuator`).
pub struct StuckActuator {
    inner: Arc<WdActuator>,
}

impl StuckActuator {
    /// Wraps `inner` (its recorded actions still accumulate for the other
    /// operations).
    pub fn new(inner: Arc<WdActuator>) -> Arc<StuckActuator> {
        Arc::new(StuckActuator { inner })
    }
}

impl Actuator for StuckActuator {
    fn click(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
        Ok(())
    }
    fn double_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.inner.double_click(ctx, x, y)
    }
    fn right_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.inner.right_click(ctx, x, y)
    }
    fn move_to(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.inner.move_to(ctx, x, y)
    }
    fn type_text(&self, ctx: &Ctx, text: &str) -> anyhow::Result<()> {
        self.inner.type_text(ctx, text)
    }
    fn tap_key(&self, _ctx: &Ctx, _key: &str, _mods: Option<&[String]>) -> anyhow::Result<()> {
        Ok(())
    }
    fn scroll(&self, ctx: &Ctx, x: i32, y: i32, amount: i32) -> anyhow::Result<()> {
        self.inner.scroll(ctx, x, y, amount)
    }
    fn drag_to(&self, ctx: &Ctx, x: i32, y: i32, to_x: i32, to_y: i32) -> anyhow::Result<()> {
        self.inner.drag_to(ctx, x, y, to_x, to_y)
    }
    fn run(&self, _ctx: &Ctx, _command: &str) -> anyhow::Result<()> {
        anyhow::bail!("commands disabled in this test")
    }
    fn run_sync(&self, _ctx: &Ctx, _command: &str) -> anyhow::Result<()> {
        anyhow::bail!("commands disabled in this test")
    }
}

// ---------------------------------------------------------------------------
// Drawing test lines with font bytes (Go: crash_test.go `drawTestLine` /
// `crashPageTestFont`; menuentry_test.go `paintMenuScreen`)
// ---------------------------------------------------------------------------

/// A bold sans font file for the crash-page / menu-entry screens, or `None`
/// when the machine has none (Go: `crashPageTestFont(t)` skips then).
pub fn crash_page_test_font() -> Option<Vec<u8>> {
    for p in [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
    ] {
        if let Ok(raw) = std::fs::read(p) {
            if !raw.is_empty() {
                return Some(raw);
            }
        }
    }
    None
}

/// Draws a line of text with the font `raw` at `px` pixels, dark grey on the
/// frame, baseline at `y + ascent`, returning the line's box (Go's
/// `drawTestLine`).
pub fn draw_test_line(img: &mut Frame, raw: &[u8], px: i32, text: &str, x: i32, y: i32) -> Rect {
    let Ok(font) = FontArc::try_from_vec(raw.to_vec()) else {
        return Rect::default();
    };
    let em = font.units_per_em().unwrap_or(1000.0).max(1.0);
    let height_unscaled = {
        let h = font.height_unscaled();
        if h > 0.0 { h } else { 1.0 }
    };
    let scale = PxScale::from(px as f32 * height_unscaled / em);
    let scaled = font.as_scaled(scale);
    let asc = scaled.ascent().ceil() as i32;
    // Draw with the same colour as Go's drawTestLine (dark grey 20,20,20) and
    // with the font the box was measured in (DejaVu, not the embedded mono).
    draw_text_at_with(img, &font, scale, text, x, y + asc, [20, 20, 20, 255]);
    let mut pen = 0.0f32;
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if let Some(p) = prev {
            pen += scaled.kern(font.glyph_id(p), font.glyph_id(c));
        }
        pen += scaled.h_advance(font.glyph_id(c));
        prev = Some(c);
    }
    Rect::new(
        x - 2,
        y,
        x + pen.ceil() as i32 + 2,
        y + scaled.height().ceil() as i32 + 6,
    )
}

// ---------------------------------------------------------------------------
// More test helpers (Go: kde_panel_test.go `kdeAppWindow`,
// terminalfs_test.go `textDrawer`)
// ---------------------------------------------------------------------------

/// A window entry of the engine's own window-list spelling (Go's
/// `kdeAppWindow`).
pub fn kde_app_window(id: i32, title: &str, class: &str, stack_rank: i32, r: Rect) -> String {
    json!({
        "id": id,
        "title": title,
        "class": class,
        "instance": class,
        "type": "normal",
        "x": r.x0,
        "y": r.y0,
        "width": r.w(),
        "height": r.h(),
        "stackRank": stack_rank,
        "state": [],
    })
    .to_string()
}

/// A text drawer for the fake terminals and file managers (Go's `textDrawer`):
/// a monospace font at 14 px whose baseline origin is the point given.
pub struct TextDrawer {
    font: FontArc,
    scale: PxScale,
}

impl TextDrawer {
    /// A drawer over an installed monospace font (DejaVu Sans Mono or
    /// Liberation Mono), or `None` when the machine has none (Go's
    /// `newTextDrawer(t)` skips then).
    pub fn new() -> Option<TextDrawer> {
        let raw = [
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
        ]
        .into_iter()
        .find_map(|p| std::fs::read(p).ok())?;
        let font = FontArc::try_from_vec(raw).ok()?;
        let em = font.units_per_em().unwrap_or(1000.0).max(1.0);
        let height_unscaled = {
            let h = font.height_unscaled();
            if h > 0.0 { h } else { 1.0 }
        };
        let scale = PxScale::from(14.0 * height_unscaled / em);
        Some(TextDrawer { font, scale })
    }
    /// Draws `text` with its baseline origin at (`x`, `y`).
    pub fn draw(&self, img: &mut Frame, x: i32, y: i32, text: &str, c: [u8; 4]) {
        let scaled = self.font.as_scaled(self.scale);
        let mut pen = x as f32;
        let mut prev: Option<char> = None;
        for ch in text.chars() {
            if let Some(p) = prev {
                pen += scaled.kern(self.font.glyph_id(p), self.font.glyph_id(ch));
            }
            let id = self.font.glyph_id(ch);
            if id.0 != 0 {
                let glyph = id.with_scale_and_position(self.scale, point(pen, y as f32));
                if let Some(outlined) = self.font.outline_glyph(glyph) {
                    let bounds = outlined.px_bounds();
                    let (bx, by) = (bounds.min.x as i32, bounds.min.y as i32);
                    outlined.draw(|gx, gy, coverage| {
                        let px = bx + gx as i32;
                        let py = by + gy as i32;
                        if !img.contains(px, py) {
                            return;
                        }
                        let a = coverage.clamp(0.0, 1.0);
                        let dst = img.at(px, py);
                        let mix = |s: u8, d: u8| -> u8 {
                            (s as f32 * a + d as f32 * (1.0 - a))
                                .round()
                                .clamp(0.0, 255.0) as u8
                        };
                        img.set(
                            px,
                            py,
                            [mix(c[0], dst[0]), mix(c[1], dst[1]), mix(c[2], dst[2]), 255],
                        );
                    });
                }
                pen += scaled.h_advance(id);
            }
            prev = Some(ch);
        }
    }
    /// The drawn width of `text` in whole pixels (Go's
    /// `font.MeasureString(d.face, text).Ceil()`).
    pub fn measure(&self, text: &str) -> i32 {
        let scaled = self.font.as_scaled(self.scale);
        let mut pen = 0.0f32;
        let mut prev: Option<char> = None;
        for ch in text.chars() {
            if let Some(p) = prev {
                pen += scaled.kern(self.font.glyph_id(p), self.font.glyph_id(ch));
            }
            pen += scaled.h_advance(self.font.glyph_id(ch));
            prev = Some(ch);
        }
        pen.ceil() as i32
    }
}

// ---------------------------------------------------------------------------
// The wd-desktop task runner and terminal actuator
// (Go: compound_test.go `runTask`/`wdTerminalRunning`,
// constraint_undo_test.go `wdTermActuator`, memory_recall_test.go `wdSession`)
// ---------------------------------------------------------------------------

/// The session of a wd-desktop task: the fake desktop's screen and windows and
/// the actuator given (Go's `wdSession`).
struct WdSession {
    d: Arc<WdDesktop>,
    act: Arc<dyn Actuator>,
}

impl Session for WdSession {
    fn capture_screenshot(&self, _ctx: &Ctx) -> anyhow::Result<Arc<Frame>> {
        Ok(self.d.screen())
    }
    fn windows_json(&self, _ctx: &Ctx) -> anyhow::Result<String> {
        Ok(self.d.windows_json())
    }
    fn cursor_position(&self) -> (i32, i32) {
        (0, 0)
    }
    fn task_actuator(&self) -> Option<Arc<dyn Actuator>> {
        Some(self.act.clone())
    }
}

/// Runs one task through `Engine::run` on a fake desktop, with `s` set as the
/// default space while it runs (Go: `runTask`). Panics when the task returns an
/// error (Go's `t.Fatalf`); the outcome is read from the returned reporter.
pub fn run_task(
    s: &Arc<Space>,
    d: &Arc<WdDesktop>,
    act: Arc<dyn Actuator>,
    task: &mut Task,
) -> Arc<FakeReporter> {
    init_test_scale();
    let rep = FakeReporter::new();
    let sess = WdSession { d: d.clone(), act };
    set_default(Some(s.clone()));
    let deps = Dependencies {
        reporter: Some(rep.clone()),
        session: Some(Arc::new(sess)),
        ..Default::default()
    };
    let res = Engine::new().run(&Ctx::background(), task, &deps);
    set_default(None);
    s.stop_crash_watch();
    if let Err(err) = res {
        panic!("{}: {err}", task.message);
    }
    rep
}

/// The wd actuator plus what an "open a terminal" command does: a terminal
/// window appears (Go: `wdTermActuator`).
pub struct WdTermActuator {
    inner: Arc<WdActuator>,
    d: Arc<WdDesktop>,
}

impl WdTermActuator {
    /// A terminal-capable actuator over `d`.
    pub fn new(d: Arc<WdDesktop>) -> Arc<WdTermActuator> {
        let inner = WdActuator::new(d.clone());
        Arc::new(WdTermActuator { inner, d })
    }

    /// Adds one terminal window unless a terminal is already open.
    pub fn add_terminal(&self) {
        for id in self.d.ids() {
            if let Some(w) = self.d.by_id(id) {
                let hay = format!("{}{}", w.class, w.title).to_lowercase();
                if hay.contains("terminal") {
                    return;
                }
            }
        }
        self.d.add(WdWin {
            id: 501,
            title: "Terminal - root@host: ~".into(),
            class: "Xfce4-terminal".into(),
            instance: "xfce4-terminal".into(),
            rect: Rect::new(120, 110, 820, 610),
            active: true,
            ..Default::default()
        });
    }
}

impl Actuator for WdTermActuator {
    fn click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.inner.click(ctx, x, y)
    }
    fn double_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.inner.double_click(ctx, x, y)
    }
    fn right_click(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.inner.right_click(ctx, x, y)
    }
    fn move_to(&self, ctx: &Ctx, x: i32, y: i32) -> anyhow::Result<()> {
        self.inner.move_to(ctx, x, y)
    }
    fn type_text(&self, ctx: &Ctx, text: &str) -> anyhow::Result<()> {
        self.inner.type_text(ctx, text)?;
        if text.contains("terminal") {
            self.add_terminal();
        }
        Ok(())
    }
    fn tap_key(&self, ctx: &Ctx, key: &str, mods: Option<&[String]>) -> anyhow::Result<()> {
        self.inner.tap_key(ctx, key, mods)
    }
    fn scroll(&self, ctx: &Ctx, x: i32, y: i32, amount: i32) -> anyhow::Result<()> {
        self.inner.scroll(ctx, x, y, amount)
    }
    fn drag_to(&self, ctx: &Ctx, x: i32, y: i32, to_x: i32, to_y: i32) -> anyhow::Result<()> {
        self.inner.drag_to(ctx, x, y, to_x, to_y)
    }
    fn run(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        self.inner.run(ctx, command)?;
        if command.contains("terminal") {
            self.add_terminal();
        }
        Ok(())
    }
    fn run_sync(&self, ctx: &Ctx, command: &str) -> anyhow::Result<()> {
        self.inner.run_sync(ctx, command)?;
        if command.contains("terminal") {
            self.add_terminal();
        }
        Ok(())
    }
}

/// A desktop with one terminal window already running, and the actuator that
/// opens more (Go: `wdTerminalRunning`).
pub fn wd_terminal_running(_s: &Arc<Space>, d: &Arc<WdDesktop>) -> (u32, Arc<WdTermActuator>) {
    let act = WdTermActuator::new(d.clone());
    act.add_terminal();
    (501, act)
}

// ---------------------------------------------------------------------------
// Test helpers from the browser/page test files (Go: browseropen_test.go
// `openBrowserRunner`, wide_page_test.go `drawPageText`/`widePageFont`/
// `widePageScreen`, look_test.go `fillCircle`/`fillX`/`lookImage`/
// `changedCopy`, overlay_text_test.go `countColor`, pagebar_test.go
// `drawPageWord`/`navBarPage`, browserchrome_test.go `labelEv`,
// browserui_test.go `archiveAliasesForTest`, browser_install_test.go
// `freshToolsOnPath`, heap_growth_test.go `growthScreen`)
// ---------------------------------------------------------------------------

/// The window-list closure type of `RunnerDeps`.
pub type TestWindowsFn = Arc<dyn Fn(&Ctx) -> anyhow::Result<String> + Send + Sync>;

/// Builds a runner for "open a browser" on a synthetic desktop where the
/// browser window appears once its command has run (Go: `openBrowserRunner`).
pub fn open_browser_runner(
    request: &str,
    windows: TestWindowsFn,
) -> (
    Runner,
    Arc<FakeActuator>,
    Arc<FakeReporter>,
    Arc<FrameSource>,
) {
    init_test_scale();
    let s = new_test_space();
    let before = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .img;
    let after = new_synth_screen(1920, 1080)
        .with_panel()
        .with_applications_button()
        .with_window(Rect::new(100, 100, 1100, 800))
        .img;
    let act = FakeActuator::new();
    let rep = FakeReporter::new();
    let src = FrameSource::new(vec![Arc::new(before), Arc::new(after)]);
    act.set_advance({
        let src = src.clone();
        move || src.advance()
    });
    let r = Runner::new(RunnerDeps {
        space: Some(s.clone()),
        task_id: "openbrowser".to_string(),
        request: request.to_string(),
        reporter: Some(rep.clone()),
        actuator: Some(act.clone()),
        no_sentinel: true,
        capture: Some(frame_capture(&src)),
        windows: Some(windows),
        poll_base: Duration::from_millis(1),
        poll_max: Duration::from_millis(5),
        retry_delay: Duration::from_millis(1),
        max_time: Duration::from_secs(10),
        ..Default::default()
    });
    (r, act, rep, src)
}

/// Fills a circle of radius `r` centred at (`cx`, `cy`) (Go: `fillCircle`).
pub fn fill_circle(img: &mut Frame, cx: i32, cy: i32, r: i32, c: [u8; 4]) {
    for y in (cy - r).max(0)..=(cy + r).min(img.h as i32 - 1) {
        for x in (cx - r).max(0)..=(cx + r).min(img.w as i32 - 1) {
            let (dx, dy) = (x - cx, y - cy);
            if dx * dx + dy * dy <= r * r {
                img.set(x, y, c);
            }
        }
    }
}

/// Draws an "X" in `box_` with strokes `thick` pixels wide (Go: `fillX`).
pub fn fill_x(img: &mut Frame, box_: Rect, thick: i32, c: [u8; 4]) {
    let w = box_.w().max(1);
    let h = box_.h().max(1);
    for i in 0..w.max(h) {
        let x1 = box_.x0 + i * w / w.max(h);
        let y1 = box_.y0 + i * h / w.max(h);
        let x2 = box_.x1 - 1 - i * w / w.max(h);
        let y2 = box_.y0 + i * h / w.max(h);
        for dy in 0..thick {
            for dx in 0..thick {
                for (x, y) in [(x1 + dx, y1 + dy), (x2 - dx, y2 + dy)] {
                    if img.contains(x, y) {
                        img.set(x, y, c);
                    }
                }
            }
        }
    }
}

/// Counts the pixels of exactly colour `c` (Go: `countColor`).
pub fn count_color(img: &Frame, c: [u8; 4]) -> i32 {
    let mut n = 0;
    for y in 0..img.h as i32 {
        for x in 0..img.w as i32 {
            let p = img.at(x, y);
            if p[0] == c[0] && p[1] == c[1] && p[2] == c[2] {
                n += 1;
            }
        }
    }
    n
}

/// A deep copy of the frame (Go: `changedCopy`).
pub fn changed_copy(img: &Frame) -> Frame {
    img.clone()
}

/// An evidence labelled with `text` (Go: `labelEv` from browserchrome_test.go).
pub fn label_ev(r: Rect, text: &str) -> Evidence {
    let mut e = Evidence::new(C_LABEL, "pixel.letters", 0.8, r);
    e.set_detail("text", text);
    e
}

/// Puts only `sh` and the named tools (plus `name=binary` links) on `PATH`:
/// a computer without any browser installed (Go: `freshToolsOnPath`). The
/// machine's own desktop entries are hidden by pointing `TH_XDG_APP_DIRS` at
/// an empty directory. The environment is restored when the guard is dropped.
pub struct FreshPath {
    path_dir: TempDir,
    _home: TempDir,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _guard: std::sync::MutexGuard<'static, ()>,
}

static FRESH_PATH_LOCK: Mutex<()> = Mutex::new(());

impl FreshPath {
    /// Creates the fresh PATH with `sh` and `keep` (`"firefox=/bin/true"`).
    /// Returns `None` when a kept tool is not on this machine (Go: `t.Skip`).
    pub fn new(keep: &[&str]) -> Option<FreshPath> {
        let guard = FRESH_PATH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = TempDir::new("fresh-path");
        let old_path = std::env::var_os("PATH");
        for name in std::iter::once("sh").chain(keep.iter().copied()) {
            let (name, src) = match name.split_once('=') {
                Some((n, s)) => (n, s),
                None => (name, name),
            };
            let found: Option<std::path::PathBuf> = if src.contains('/') {
                let p = std::path::PathBuf::from(src);
                if p.exists() { Some(p) } else { None }
            } else {
                std::env::var_os("PATH").and_then(|p| {
                    std::env::split_paths(&p).map(|d| d.join(src)).find(|c| c.is_file())
                })
            };
            let Some(found) = found else {
                // Go: t.Skipf("no %s on this machine to put on the fresh PATH")
                return None;
            };
            if std::os::unix::fs::symlink(&found, dir.join(name)).is_err() {
                return None;
            }
        }
        let home = TempDir::new("fresh-home");
        let xdg = home.join("applications");
        let _ = std::fs::create_dir_all(&xdg);
        let saved = vec![
            ("PATH", old_path),
            ("HOME", std::env::var_os("HOME")),
            ("TH_XDG_APP_DIRS", std::env::var_os("TH_XDG_APP_DIRS")),
        ];
        // SAFETY: only the env-mutating tests run in this process, and they
        // are serialised by FRESH_PATH_LOCK; the values are restored on drop.
        unsafe {
            std::env::set_var("PATH", dir.str());
            std::env::set_var("HOME", home.str());
            std::env::set_var("TH_XDG_APP_DIRS", &xdg);
        }
        forget_command_works();
        Some(FreshPath { path_dir: dir, _home: home, saved, _guard: guard })
    }
    /// The fresh PATH directory.
    pub fn dir(&self) -> String {
        self.path_dir.str()
    }
}

impl Drop for FreshPath {
    fn drop(&mut self) {
        for (k, v) in &self.saved {
            match v {
                Some(v) => unsafe { std::env::set_var(k, v) },
                None => unsafe { std::env::remove_var(k) },
            }
        }
        forget_command_works();
    }
}

/// Creates a directory holding symlinks to `sh` and the named tools only
/// (Go: `freshToolsOnPath`) and returns its path; the directory is kept for
/// the rest of the process. A tool that is not on this machine is skipped.
pub fn fresh_tools_on_path(keep: &[&str]) -> String {
    let dir = TempDir::new("fresh-path");
    for name in std::iter::once("sh").chain(keep.iter().copied()) {
        let (name, src) = match name.split_once('=') {
            Some((n, s)) => (n, s),
            None => (name, name),
        };
        let found: Option<std::path::PathBuf> = if src.contains('/') {
            let p = std::path::PathBuf::from(src);
            if p.exists() { Some(p) } else { None }
        } else {
            std::env::var_os("PATH").and_then(|p| {
                std::env::split_paths(&p).map(|d| d.join(src)).find(|c| c.is_file())
            })
        };
        if let Some(found) = found {
            let _ = std::os::unix::fs::symlink(&found, dir.join(name));
        }
    }
    let path = dir.str();
    std::mem::forget(dir);
    path
}

/// The window manager's list JSON for the layer tests: desktop defaulted to
/// -2 (Go: `layerTestX11`).
pub fn layer_test_x11(ws: &[X11Window]) -> String {
    let ws: Vec<X11Window> = ws
        .iter()
        .map(|w| {
            let mut w = w.clone();
            if w.desktop == 0 {
                w.desktop = -2;
            }
            w
        })
        .collect();
    serde_json::json!({"windows": ws, "desktop": 0, "desktops": 1}).to_string()
}

/// Paints the Firefox tab crash page ("Gah. Your tab just crashed." — We can
/// help! — Close Tab / Restore This Tab) inside a window on a desktop and
/// returns the frame and the box of the Restore This Tab label (Go's
/// `crashPageScreen`). `None` when no sans font is installed.
pub fn crash_page_screen() -> Option<(Frame, Rect)> {
    let raw = crash_page_test_font()?;
    let mut sc = new_synth_screen(1920, 1080).with_panel().with_window(Rect::new(100, 100, 1100, 800));
    draw_test_line(&mut sc.img, &raw, 28, "Gah. Your tab just crashed.", 160, 300);
    draw_test_line(&mut sc.img, &raw, 18, "We can help!", 160, 380);
    draw_test_line(&mut sc.img, &raw, 18, "Choose Restore This Tab to reload the page.", 160, 430);
    draw_test_line(&mut sc.img, &raw, 20, "Close Tab", 160, 520);
    let restore = draw_test_line(&mut sc.img, &raw, 20, "Restore This Tab", 360, 520);
    Some((sc.img, restore))
}

// ---------------------------------------------------------------------------
// Helpers of the page / calculator test files (glm-rust-1, port-only round).
// Go: wide_page_test.go `widePageScreen`, page_observation_test.go
// `maxBrowserPageScreen`, browsertab_test.go `browserX11JSON`,
// pagebar_test.go `drawPageWord`/`navBarPage`, r3ah_fixes_test.go
// `drawGalculatorPad` with its `key` closure.
// ---------------------------------------------------------------------------

/// The scale of the font `raw` at `px` pixels, the way the page-text helpers
/// above size a font (`drawPageText`).
fn page_font_scale(font: &FontArc, px: i32) -> PxScale {
    let em = font.units_per_em().unwrap_or(1000.0).max(1.0);
    let height = {
        let h = font.height_unscaled();
        if h > 0.0 { h } else { 1.0 }
    };
    PxScale::from(px as f32 * height / em)
}

/// The ascent of the font `raw` at `px` pixels in whole pixels (Go's
/// `face.Metrics().Ascent.Ceil()`); 0 when the font cannot be parsed.
pub fn page_text_ascent(raw: &[u8], px: i32) -> i32 {
    let Ok(font) = FontArc::try_from_vec(raw.to_vec()) else {
        return 0;
    };
    let scale = page_font_scale(&font, px);
    font.as_scaled(scale).ascent().ceil() as i32
}

/// The advance of `text` in the font `raw` at `px` pixels, in whole pixels
/// (Go's `font.Drawer.MeasureString(text).Ceil()`, kerning included); 0 when
/// the font cannot be parsed.
pub fn page_text_width(raw: &[u8], px: i32, text: &str) -> i32 {
    let Ok(font) = FontArc::try_from_vec(raw.to_vec()) else {
        return 0;
    };
    let scale = page_font_scale(&font, px);
    let scaled = font.as_scaled(scale);
    let mut pen = 0.0f32;
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if let Some(p) = prev {
            pen += scaled.kern(font.glyph_id(p), font.glyph_id(c));
        }
        pen += scaled.h_advance(font.glyph_id(c));
        prev = Some(c);
    }
    pen.ceil() as i32
}

/// Draws `text` with the font bytes `raw` at `px` pixels with its baseline at
/// `y` in the colour `col` (Go's `font.Drawer{Dot: fixed.P(x, y)}.DrawString`).
/// Nothing is drawn when the font cannot be parsed.
pub fn draw_text_baseline(
    img: &mut Frame,
    raw: &[u8],
    px: i32,
    col: [u8; 4],
    text: &str,
    x: i32,
    y: i32,
) {
    let Ok(font) = FontArc::try_from_vec(raw.to_vec()) else {
        return;
    };
    let scale = page_font_scale(&font, px);
    draw_text_at_with(img, &font, scale, text, x, y, col);
}

/// A key of galculator's pad as the Go calculator tests draw it (the `key`
/// closure of r3ah_fixes_test.go `drawGalculatorPad`): a grey box with its
/// 12 px caption in black, the baseline at `y0 + (y1 - y0 + ascent*2/3) / 2`
/// and the measured width centred in the box.
pub fn draw_key_label(img: &mut Frame, raw: &[u8], x0: i32, y0: i32, x1: i32, y1: i32, text: &str) {
    fill(img, Rect::new(x0, y0, x1, y1), [0xe9, 0xe9, 0xe9, 255]);
    let w = page_text_width(raw, 12, text);
    let ascent = page_text_ascent(raw, 12);
    let baseline = y0 + (y1 - y0 + ascent * 2 / 3) / 2;
    draw_text_baseline(img, raw, 12, [0, 0, 0, 255], text, x0 + (x1 - x0 - w) / 2, baseline);
}

/// Draws galculator's window as it is on the Xfce desktop (Go's
/// `drawGalculatorPad`): a display, then C / AC / backspace, the memory row,
/// and the digit grid with the operation column and the √ % = column beside
/// it. Returns the frame and the window's rectangle; `None` when DejaVuSans
/// (the font Go draws it with) is not installed — the ported tests return
/// then.
pub fn draw_galculator_pad() -> Option<(Frame, Rect)> {
    let raw = font_file("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")?;
    let win = Rect::new(789, 365, 1130, 742);
    let mut img = new_synth_screen(1920, 1080).with_panel().with_window(win).img;
    fill(&mut img, Rect::new(win.x0 + 2, win.y0 + 30, win.x1 - 2, win.y1 - 2), [0xf5, 0xf5, 0xf5, 255]);
    fill(&mut img, Rect::new(win.x0 + 6, win.y0 + 54, win.x1 - 6, win.y0 + 113), [255, 255, 255, 255]); // the display
    let x = |col: i32| win.x0 + 13 + col * 65;
    let y = |row: i32| win.y0 + 137 + row * 40;
    draw_key_label(&mut img, &raw, x(3) - 20, y(0), x(3) + 35, y(0) + 25, "C");
    draw_key_label(&mut img, &raw, x(3) + 45, y(0), x(4) - 20, y(0) + 25, "AC");
    draw_key_label(&mut img, &raw, x(4) + 5, y(0), x(4) + 60, y(0) + 25, "<-");
    for (col, text) in ["(", ")", "MS", "MR", "M+"].into_iter().enumerate() {
        let col = col as i32;
        draw_key_label(&mut img, &raw, x(col), y(1), x(col) + 55, y(1) + 34, text);
    }
    let rows: [&[&str]; 4] = [
        &["7", "8", "9", "/", "sqrt"],
        &["4", "5", "6", "*", "%"],
        &["1", "2", "3", "-", "="],
        &["0", ".", "+/-", "+"],
    ];
    for (r, row) in rows.iter().enumerate() {
        for (c, text) in row.iter().enumerate() {
            let (r, c) = (r as i32, c as i32);
            let mut y1 = y(r + 2) + 34;
            if *text == "=" {
                y1 = y(r + 2) + 68;
            }
            draw_key_label(&mut img, &raw, x(c), y(r + 2), x(c) + 55, y1, text);
        }
    }
    // the number shown on the display, at its right
    draw_text_baseline(&mut img, &raw, 12, [0, 0, 0, 255], "0", win.x1 - 24, win.y0 + 92);
    Some((img, win))
}

/// The window-manager list of one browser window (Go's `browserX11JSON`).
pub fn browser_x11_json(id: u32, title: &str, class: &str, active: bool, w: Rect) -> String {
    json!({
        "windows": [{
            "id": id,
            "title": title,
            "class": class,
            "instance": class,
            "type": "normal",
            "x": w.x0,
            "y": w.y0,
            "width": w.w(),
            "height": w.h(),
            "active": active,
            "state": [],
        }]
    })
    .to_string()
}

/// Paints a maximised browser page (1920 wide) the way a real site lays out a
/// wide window (Go's `widePageScreen`): a coloured navigation bar with white
/// text, a centred heading, a row of three filled buttons side by side and a
/// three-column paragraph row. Returns the frame and the boxes of the three
/// gold buttons; `None` when no sans font is installed (Go skips then).
pub fn wide_page_screen() -> Option<(Frame, Vec<Rect>)> {
    let raw = wide_page_font()?;
    let mut img = new_synth_screen(1920, 1080).img;
    fill(&mut img, Rect::new(0, 0, 1920, 1080), [255, 255, 255, 255]);
    // The navigation bar: a filled strip of its own colour with white text.
    fill(&mut img, Rect::new(0, 110, 1920, 142), [171, 43, 40, 255]);
    draw_page_text(&mut img, &raw, 14, [255, 255, 255, 255], "Documentation", 300, 116);
    // A white search field and button at the right end of the bar (as a
    // site's header draws them): the bar is not a solid rule across the page.
    fill(&mut img, Rect::new(1300, 114, 1440, 138), [255, 255, 255, 255]);
    draw_page_text(&mut img, &raw, 14, [90, 90, 90, 255], "Search", 1312, 117);
    fill(&mut img, Rect::new(1450, 114, 1560, 138), [255, 255, 255, 255]);
    draw_page_text(&mut img, &raw, 14, [171, 43, 40, 255], "Donate", 1462, 117);
    // A heading on the page's paper.
    draw_page_text(&mut img, &raw, 14, [34, 34, 34, 255], "Download FreeBSD 15.2", 830, 300);
    // Three buttons side by side, 4 px apart (a row of buttons in a wide
    // window): a filled box of gold with a dark label written on it.
    let gold = [250, 204, 46, 255];
    let label = [153, 0, 0, 255];
    let mut boxes: Vec<Rect> = Vec::new();
    for (bx, text) in [(840, "amd64"), (930, "aarch64"), (1025, "other")] {
        let w = if text == "aarch64" { 70 } else { 58 };
        fill(&mut img, Rect::new(bx, 360, bx + w, 386), gold);
        draw_page_text(&mut img, &raw, 14, label, text, bx + 8, 365);
        boxes.push(Rect::new(bx, 360, bx + w, 386));
    }
    // A three-column paragraph at the same rows: the columns are far apart,
    // the lines of each column are close together.
    let columns: [(i32, [&str; 3]); 3] = [
        (300, ["FreeBSD is widely recognized", "for its network performance", "and stability at scale"]),
        (840, ["bhvve is FreeBSD's modern", "hypervisor with support for", "virtio and PCI passthrough"]),
        (
            1380,
            [
                "FreeBSD jails provide isolation",
                "for services and applications",
                "each jail with its own filesystem",
            ],
        ),
    ];
    for (col_x, lines) in columns {
        for (j, ln) in lines.into_iter().enumerate() {
            draw_page_text(&mut img, &raw, 14, [34, 34, 34, 255], ln, col_x, 520 + j as i32 * 24);
        }
    }
    Some((img, boxes))
}

/// A maximised Chromium-style browser window showing the wide FreeBSD-like
/// page (Go's `maxBrowserPageScreen`), with the browser's own tab strip and
/// toolbar above the page. `None` when no sans font is installed.
pub fn max_browser_page_screen() -> Option<(Frame, Vec<Rect>)> {
    let (mut img, boxes) = wide_page_screen()?;
    let raw = wide_page_font()?;
    // The browser's chrome over the top of the page: tab strip and toolbar.
    fill(&mut img, Rect::new(0, 27, 1920, 61), [211, 227, 253, 255]);
    fill(&mut img, Rect::new(0, 61, 1920, 105), [240, 240, 240, 255]);
    fill(&mut img, Rect::new(100, 70, 1400, 98), [255, 255, 255, 255]);
    draw_page_text(&mut img, &raw, 12, [40, 40, 40, 255], "New Tab", 72, 42);
    draw_page_text(&mut img, &raw, 12, [40, 40, 40, 255], "freebsd.org", 150, 78);
    Some((img, boxes))
}

/// A bold sans font for the page's words (the font list of Go's
/// `drawPageWord`: DejaVuSans-Bold, else LiberationSans-Bold); `None` when
/// neither is installed (Go skips the test then).
pub fn bold_page_font() -> Option<Vec<u8>> {
    for p in [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
    ] {
        if let Some(raw) = font_file(p)
            && !raw.is_empty()
        {
            return Some(raw);
        }
    }
    None
}

/// Paints a word on the page with the bold sans font in the colour given and
/// returns the box the glyphs occupy (Go's `drawPageWord`): the baseline sits
/// one ascent below `y`, the box is `(x, y, x + width, y + ascent)`. `None`
/// when no bold sans font is installed.
pub fn draw_page_word(img: &mut Frame, px: i32, text: &str, x: i32, y: i32, c: [u8; 4]) -> Option<Rect> {
    let raw = bold_page_font()?;
    let ascent = page_text_ascent(&raw, px);
    draw_text_baseline(img, &raw, px, c, text, x, y + ascent);
    let w = page_text_width(&raw, px, text);
    Some(Rect::new(x, y, x + w, y + ascent))
}

/// Paints a page like a site's home page (Go's `navBarPage`): a dark
/// navigation bar with white items and a white Donate button on it, a search
/// field, and text on the white paper below. Returns the frame and the boxes
/// of the words painted on the bar (keyed by the lower-cased word); `None`
/// when no bold sans font is installed (Go skips then).
pub fn nav_bar_page() -> Option<(Frame, HashMap<String, Rect>)> {
    let mut img = Frame::new(1920, 1080);
    let white = [255, 255, 255, 255];
    let red = [171, 43, 40, 255];
    fill(&mut img, Rect::new(0, 0, 1920, 1080), white);
    fill(&mut img, Rect::new(0, 115, 1920, 185), red);
    let mut boxes: HashMap<String, Rect> = HashMap::new();
    let mut x = 285;
    // the logo: a white blob and the site's name
    fill(&mut img, Rect::new(x, 128, x + 48, 172), white);
    x += 60;
    draw_page_word(&mut img, 20, "FreeBSD", x, 139, white)?; // the wordmark beside the logo
    x = 460;
    for item in ["About", "Get FreeBSD", "Documentation", "Community", "Developers", "Support"] {
        let r = draw_page_word(&mut img, 14, item, x, 143, white)?;
        boxes.insert(item.to_lowercase(), r);
        if item == "Get FreeBSD" {
            // Go reads `boxes["get"]` (no such key: the zero Rect, width 0).
            let get_w = boxes.get("get").copied().unwrap_or_default().w();
            let all = boxes["get freebsd"];
            boxes.insert("freebsd".to_string(), Rect::new(x + get_w + 6, 143, all.x1, 160));
        }
        x += boxes[item.to_lowercase().as_str()].w() + 30;
        draw_page_word(&mut img, 10, "v", x - 22, 146, white)?; // the dropdown mark after the item
    }
    // the search field: a white box with a grey placeholder at its left
    fill(&mut img, Rect::new(1346, 137, 1497, 163), white);
    boxes.insert(
        "search".to_string(),
        draw_page_word(&mut img, 11, "Search", 1354, 144, [110, 110, 110, 255])?,
    );
    // the Donate button: a white box with its red label centred in it
    fill(&mut img, Rect::new(1540, 128, 1634, 172), white);
    boxes.insert("donate".to_string(), draw_page_word(&mut img, 14, "Donate", 1556, 143, red)?);
    // the page's own text, on the paper
    draw_page_word(&mut img, 26, "The Power to Serve", 825, 430, [40, 40, 40, 255])?;
    draw_page_word(&mut img, 15, "Download FreeBSD 15.2", 860, 517, [40, 40, 40, 255])?;
    Some((img, boxes))
}

// ---------------------------------------------------------------------------
// The Go package's own test screenshots (glm-rust-1; Go: real_test.go
// `testdata/samples`, layers_real_test.go `loadTestPNG`, zz_gate_test.go)
// ---------------------------------------------------------------------------

/// The Go package's `testdata` directory (the real screenshots its tests
/// read: `samples/xfce-applications.png`, `galculator.png`): the crate's own
/// `testdata` when present, else the Go package's in this checkout, else
/// `$TH_GO_TESTDATA`. `None` when none of them exists (the ported tests
/// return then, as Go's do when the file is missing).
pub fn go_testdata_dir() -> Option<std::path::PathBuf> {
    go_testdata_dirs().into_iter().find(|p| p.is_dir())
}

/// Every place the testdata can live, in preference order: the crate's
/// `testdata/` (the ported Go testdata lives there), then `$TH_GO_TESTDATA`.
pub fn go_testdata_dirs() -> Vec<std::path::PathBuf> {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut tried = vec![base.join("testdata")];
    if let Ok(dir) = std::env::var("TH_GO_TESTDATA") {
        tried.push(std::path::PathBuf::from(dir));
    }
    tried
}

/// The first candidate testdata dir that actually holds `rel` (a path relative
/// to the `testdata` folder). The crate's own `testdata` only mirrors a few
/// fixtures, so a directory that exists can still lack the file asked for —
/// checking for the file avoids picking an incomplete copy.
pub fn go_testdata_file(rel: &str) -> Option<std::path::PathBuf> {
    go_testdata_dirs()
        .into_iter()
        .map(|d| d.join(rel))
        .find(|p| p.exists())
}

/// A decoded image of the Go testdata, by name relative to its `testdata`
/// folder (Go's `loadTestPNG` / `image.Decode`), or `None` when it is not
/// there or cannot be decoded (Go's tests skip then).
pub fn load_go_testdata(name: &str) -> Option<Frame> {
    let img = image::open(go_testdata_file(name)?).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some(Frame::from_rgba(w, h, rgba.into_raw()))
}

// ---------------------------------------------------------------------------
// Crash backtraces
// ---------------------------------------------------------------------------

/// Installs a SIGSEGV/SIGBUS/SIGILL/SIGABRT handler that prints a Rust
/// backtrace to stderr before the process dies with the same signal.
///
/// The test profile builds with `debug = "line-tables-only"` (full debuginfo
/// makes rustc segfault on this crate), so the printed frames carry file:line.
/// Without this a signal crash in a test binary only prints
/// "signal: 11, SIGSEGV: invalid memory reference" with no indication of
/// where it happened. The handler runs on a dedicated alternate stack so it
/// still works when the crash is a stack overflow.
#[cfg(unix)]
pub mod crash_handler {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};

    static IN_HANDLER: AtomicBool = AtomicBool::new(false);
    static INSTALLED: AtomicBool = AtomicBool::new(false);

    fn write_stderr(bytes: &[u8]) {
        let mut off = 0;
        while off < bytes.len() {
            let n = unsafe {
                libc::write(
                    2,
                    bytes[off..].as_ptr() as *const c_void,
                    bytes.len() - off,
                )
            };
            if n <= 0 {
                break;
            }
            off += n as usize;
        }
    }

    extern "C" fn on_signal(sig: libc::c_int, _info: *mut libc::siginfo_t, _ctx: *mut c_void) {
        if IN_HANDLER.swap(true, Ordering::SeqCst) {
            // A second fault while printing the first one: die quietly.
            unsafe {
                libc::signal(sig, libc::SIG_DFL);
                libc::raise(sig);
            }
            return;
        }
        let name: &[u8] = match sig {
            libc::SIGSEGV => b"SIGSEGV",
            libc::SIGBUS => b"SIGBUS",
            libc::SIGILL => b"SIGILL",
            libc::SIGABRT => b"SIGABRT",
            libc::SIGFPE => b"SIGFPE",
            _ => b"signal",
        };
        write_stderr(b"\n=== th-engine test crashed: ");
        write_stderr(name);
        write_stderr(b" ===\n");
        // `force_capture` allocates and walks the stack with the unwinder;
        // fine for a fault from bad memory access (the heap is still intact).
        let bt = std::backtrace::Backtrace::force_capture();
        let text = format!("{bt}\n=== end crash backtrace ===\n");
        write_stderr(text.as_bytes());
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
    }

    /// Installs the handler once for the whole test process. Safe to call
    /// from every test; later calls are a no-op.
    pub fn install() {
        if INSTALLED.swap(true, Ordering::SeqCst) {
            return;
        }
        // 1 MiB alternate signal stack, leaked for the life of the process.
        let stack = vec![0u8; 1 << 20].into_boxed_slice();
        let stack_ptr = stack.as_ptr() as *mut c_void;
        std::mem::forget(stack);
        unsafe {
            let mut ss: libc::stack_t = std::mem::zeroed();
            ss.ss_sp = stack_ptr;
            ss.ss_size = 1 << 20;
            ss.ss_flags = 0;
            libc::sigaltstack(&ss, std::ptr::null_mut());

            for sig in [libc::SIGSEGV, libc::SIGBUS, libc::SIGILL, libc::SIGABRT, libc::SIGFPE] {
                let mut sa: libc::sigaction = std::mem::zeroed();
                sa.sa_sigaction = on_signal as *const () as libc::sighandler_t;
                sa.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK | libc::SA_RESETHAND;
                libc::sigemptyset(&mut sa.sa_mask);
                libc::sigaction(sig, &sa, std::ptr::null_mut());
            }
        }
    }
}

#[cfg(not(unix))]
pub mod crash_handler {
    pub fn install() {}
}

/// Installs the crash handler at binary load time, before `main`, so even a
/// test that never calls `init_test_scale` still gets a backtrace on a
/// signal crash.
#[used]
#[unsafe(link_section = ".init_array")]
static INIT_CRASH_HANDLER: extern "C" fn() = {
    extern "C" fn init() {
        crash_handler::install();
    }
    init
};

#[cfg(test)]
mod crash_handler_smoke_tests {
    /// Not part of the suite: run it by hand with
    /// `./test.sh -p th-engine --lib segfault_prints_backtrace -- --ignored --exact`
    /// to see what the crash handler prints.
    #[test]
    #[ignore = "deliberately crashes the test process to exercise the crash handler"]
    fn segfault_prints_backtrace() {
        unsafe {
            std::ptr::write_volatile(0xdead_beef as *mut u8, 1);
        }
    }
}
