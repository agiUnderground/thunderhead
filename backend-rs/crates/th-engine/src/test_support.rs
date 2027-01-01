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
        if std::env::var("TH_LIVE_URL").map(|v| !v.is_empty()).unwrap_or(false) {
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
    SynthScreen { img: Frame::filled(w, h, [0, 0, 0, 255]) }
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
        fill(&mut self.img, Rect::new(20, 60, 200, 90), [0x34, 0x65, 0xa4, 255]);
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
        fill(&mut self.img, Rect::new(r.x0, r.y0, r.x1, r.y0 + 28), WINDOW_HEADER);
        for i in 0..6 {
            // title text
            let x = r.x0 + 12 + i * 7;
            fill(&mut self.img, Rect::new(x, r.y0 + 9, x + 4, r.y0 + 20), TEXT_DARK);
        }
        // three buttons: minimize, maximize, close (rightmost), each with a glyph
        for (i, bx) in [r.x1 - 96, r.x1 - 64, r.x1 - 32].into_iter().enumerate() {
            fill(&mut self.img, Rect::new(bx, r.y0 + 2, bx + 28, r.y0 + 26), BUTTON_FACE);
            let (gx, gy) = (bx + 9, r.y0 + 9);
            match i {
                0 => {
                    fill(&mut self.img, Rect::new(gx, gy + 8, gx + 10, gy + 10), TEXT_DARK);
                }
                1 => {
                    fill(&mut self.img, Rect::new(gx, gy, gx + 10, gy + 2), TEXT_DARK);
                    fill(&mut self.img, Rect::new(gx, gy + 8, gx + 10, gy + 10), TEXT_DARK);
                    fill(&mut self.img, Rect::new(gx, gy, gx + 2, gy + 10), TEXT_DARK);
                    fill(&mut self.img, Rect::new(gx + 8, gy, gx + 10, gy + 10), TEXT_DARK);
                }
                _ => {
                    for d in 0..10 {
                        // an "x"
                        fill(&mut self.img, Rect::new(gx + d, gy + d, gx + d + 1, gy + d + 1), TEXT_DARK);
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
        fill(&mut self.img, Rect::new(r.x0 + 8, r.y0 + 8, r.x1 - 8, r.y1 - 8), ORANGE);
        for i in 0..4 {
            // the icon's name, light text on the dark desktop
            let x = r.x0 + i * 12;
            fill(&mut self.img, Rect::new(x, r.y1 + 4, x + 8, r.y1 + 15), LIGHT_TEXT);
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
    let Ok(font) = FontArc::try_from_slice(TEST_FONT) else {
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
        let width: f32 = text.chars().map(|c| scaled.h_advance(font.glyph_id(c))).sum();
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
                        (s as f32 * a + d as f32 * (1.0 - a)).round().clamp(0.0, 255.0) as u8
                    };
                    img.set(
                        px,
                        py,
                        [mix(color[0], dst[0]), mix(color[1], dst[1]), mix(color[2], dst[2]), 255],
                    );
                });
            }
            pen_x += scaled.h_advance(id);
        }
        prev = Some(c);
    }
}

/// The font's bytes, or `None` when the machine has no such font (Go's
/// `fontFile(t, path)` skips the test then; the ported tests return early).
pub fn font_file(path: &str) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

/// Draws text black on white at a pixel size into a 1400×90 frame and
/// returns the observation and a box around the drawn line (Go's
/// `renderReadText(t, raw, px, text)`).
pub fn render_read_text(raw: &[u8], px: i32, text: &str) -> Option<(Arc<Observation>, Rect)> {
    let font = FontArc::try_from_slice(raw).ok()?;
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
                    let v = (255.0 * (1.0 - coverage.clamp(0.0, 1.0))).round().clamp(0.0, 255.0) as u8;
                    img.set(x, y, [v, v, v, 255]);
                });
            }
            pen_x += scaled.h_advance(id);
        }
        prev = Some(c);
    }
    let width = (pen_x - 20.0).ceil() as i32;
    let box_ = Rect::new(12, 15, (20 + width + 12).min(1400), 75);
    Some((Observation::new_shared(1, Some(Arc::new(img)), None), box_))
}
