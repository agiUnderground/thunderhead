//! Window header and button detection from a captured frame (port of
//! `backend/internal/vision/vision.go`).

use serde::{Deserialize, Serialize};
use th_core::{Frame, Rect};

use crate::processor::{pixel_rgba, rgba16, Rgba};

const MIN_BUTTONS: usize = 2;
const MAX_BUTTONS: usize = 4;
const MIN_BUTTON_WIDTH: i32 = 4;
const MAX_BUTTON_WIDTH: i32 = 44;
const MIN_BUTTON_GAP: i32 = 2;
const MAX_BUTTON_GAP: i32 = 48;

/// Prevents an unbounded downward border search.
const MAX_HEIGHT_SEARCH: i32 = 2000;

/// Go's `image.Point` JSON shape (`{"X":..,"Y":..}`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImagePoint {
    #[serde(rename = "X")]
    pub x: i32,
    #[serde(rename = "Y")]
    pub y: i32,
}

/// Go's `image.Rectangle` JSON shape (`{"Min":{"X":..,"Y":..},"Max":{..}}`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageRect {
    #[serde(rename = "Min")]
    pub min: ImagePoint,
    #[serde(rename = "Max")]
    pub max: ImagePoint,
}

impl ImageRect {
    pub fn from_rect(r: Rect) -> ImageRect {
        ImageRect {
            min: ImagePoint { x: r.x0, y: r.y0 },
            max: ImagePoint { x: r.x1, y: r.y1 },
        }
    }

    pub fn to_rect(&self) -> Rect {
        Rect::new(self.min.x, self.min.y, self.max.x, self.max.y)
    }
}

/// The detected window description returned by [`detect_window`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub window: Window,
}

/// The detected window geometry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub title: String,
    pub bbox: ImageRect,
    pub header: ImageRect,
    pub buttons: Vec<Button>,
}

/// A detected title-bar button.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Button {
    pub name: String,
    pub bbox: ImageRect,
}

/// Errors returned by the vision helpers.
#[derive(Debug, thiserror::Error)]
pub enum VisionError {
    #[error("header detection failed: {0}")]
    Header(String),
    #[error("button detection failed: found {0} buttons")]
    ButtonDetection(usize),
    #[error("JSON encoding failed: {0}")]
    Json(#[from] serde_json::Error),
    #[error("error opening file: {0}")]
    OpenFile(#[source] std::io::Error),
    #[error("error decoding PNG: {0}")]
    DecodePng(String),
}

/// Detects a window header and its title-bar buttons around `text_bbox` and
/// returns the JSON description (2-space indent, Go's `WindowInfo` shape).
pub fn detect_window(img: &Frame, text_bbox: Rect, title: &str) -> Result<String, VisionError> {
    let bg_color = detect_background_color(img, text_bbox);

    let (header, border_right) = detect_header(img, text_bbox, bg_color)
        .map_err(|msg| VisionError::Header(msg.to_string()))?;

    let buttons = detect_buttons(img, header, bg_color, border_right, text_bbox.x1);
    if buttons.len() < MIN_BUTTONS || buttons.len() > MAX_BUTTONS {
        return Err(VisionError::ButtonDetection(buttons.len()));
    }

    // Detect window height using border color
    let window_bottom = detect_window_height(img, header, border_right - 1, bg_color);

    let result = WindowInfo {
        window: Window {
            title: title.to_string(),
            bbox: ImageRect::from_rect(Rect::new(
                header.x0,
                header.y0,
                border_right,
                window_bottom,
            )),
            header: ImageRect::from_rect(header),
            buttons,
        },
    };

    let json_data = serde_json::to_string_pretty(&result)?;
    Ok(json_data)
}

/// Detects the header rectangle and the right border position.
fn detect_header(img: &Frame, text_bbox: Rect, bg_color: Rgba) -> Result<(Rect, i32), &'static str> {
    // Phase 1: Check right side pattern
    let Some((right_header, border_right)) = check_right_pattern(img, text_bbox, bg_color) else {
        return Err("right pattern not found");
    };

    // Phase 2: Expand to the left
    let left_edge = find_left_edge(img, text_bbox, bg_color);

    let title_mid_x = text_bbox.x0 + (text_bbox.x1 - text_bbox.x0) / 2;
    let header_top = find_header_top(img, title_mid_x, text_bbox.y0, bg_color);
    let mut header_bottom = text_bbox.y1 + (text_bbox.y0 - header_top);
    if header_bottom > img.h as i32 {
        header_bottom = img.h as i32;
    }
    let final_header = Rect::new(left_edge, header_top, right_header.x1, header_bottom);

    Ok((final_header, border_right))
}

fn check_right_pattern(img: &Frame, text_bbox: Rect, bg_color: Rgba) -> Option<(Rect, i32)> {
    let (header_right, border_right) = trace_right_edge(img, text_bbox, bg_color);
    if header_right <= text_bbox.x1 {
        return None;
    }
    let temp_header = Rect::new(text_bbox.x0, text_bbox.y0, header_right, text_bbox.y1);

    if !verify_button_pattern(img, temp_header, bg_color, border_right, text_bbox.x1) {
        return None;
    }

    Some((temp_header, border_right))
}

fn trace_right_edge(img: &Frame, text_bbox: Rect, bg_color: Rgba) -> (i32, i32) {
    let mut header_right = text_bbox.x1;
    let mut border_right = img.w as i32;

    let mut x = text_bbox.x1;
    while x < img.w as i32 {
        if is_not_background_column(img, x, text_bbox, bg_color) {
            border_right = x;
            break;
        }
        header_right = x;
        x += 1;
    }
    if border_right > header_right + 1 {
        border_right = header_right + 1;
    }
    (header_right, border_right)
}

#[derive(Clone, Copy, Debug)]
struct ButtonSpan {
    left: i32,
    right: i32,
}

fn scan_buttons(
    img: &Frame,
    header: Rect,
    bg_color: Rgba,
    border_right: i32,
    min_x: i32,
) -> Vec<ButtonSpan> {
    let mut current_x = border_right - 1;
    if current_x > header.x1 {
        current_x = header.x1;
    }
    let mut spans: Vec<ButtonSpan> = Vec::new();
    let mut prev_button_left_edge = 0;

    for i in 0..MAX_BUTTONS {
        if current_x <= min_x {
            break;
        }
        let (right_edge, btn_width) = find_vertical_edge(img, current_x, header, bg_color, true);
        if right_edge == -1 {
            break;
        }
        let left_edge = right_edge - btn_width;
        if left_edge < min_x {
            break;
        }
        if i > 0 {
            let x_delta = prev_button_left_edge - right_edge;
            if !(MIN_BUTTON_GAP..=MAX_BUTTON_GAP).contains(&x_delta) {
                break;
            }
        }
        if !(MIN_BUTTON_WIDTH..=MAX_BUTTON_WIDTH).contains(&btn_width) {
            break;
        }

        spans.push(ButtonSpan { left: left_edge, right: right_edge });
        prev_button_left_edge = left_edge;
        current_x = left_edge - 1;
    }
    spans
}

fn verify_button_pattern(
    img: &Frame,
    header: Rect,
    bg_color: Rgba,
    border_right: i32,
    min_x: i32,
) -> bool {
    let n = scan_buttons(img, header, bg_color, border_right, min_x).len();
    (MIN_BUTTONS..=MAX_BUTTONS).contains(&n)
}

fn find_left_edge(img: &Frame, text_bbox: Rect, bg_color: Rgba) -> i32 {
    let mut left_edge = text_bbox.x0;
    let min_x = 0;

    let mut x = text_bbox.x0 - 1;
    while x >= min_x {
        if !is_background_column(img, x, text_bbox, bg_color) {
            let mut x2 = x;
            while x2 >= min_x {
                if is_background_column(img, x2, text_bbox, bg_color) {
                    left_edge = x2;
                }
                x2 -= 1;
            }
            break;
        }
        x -= 1;
    }
    left_edge
}

fn detect_buttons(
    img: &Frame,
    header: Rect,
    bg_color: Rgba,
    border_right: i32,
    min_x: i32,
) -> Vec<Button> {
    let spans = scan_buttons(img, header, bg_color, border_right, min_x);
    // Right-to-left button names: rightmost is close, then maximize,
    // minimize, roll-up.
    let right_to_left_names = ["close", "maximize", "minimize", "roll-up"];

    let mut pad_y = 5;
    if header.h() <= pad_y * 2 {
        pad_y = 0;
    }

    let mut buttons: Vec<Button> = Vec::with_capacity(spans.len());
    for (i, span) in spans.iter().enumerate() {
        let name = right_to_left_names
            .get(i)
            .map(|s| (*s).to_string())
            .unwrap_or_else(|| "button".to_string());
        let btn = Button {
            name,
            bbox: ImageRect::from_rect(Rect::new(
                span.left,
                header.y0 + pad_y,
                span.right,
                header.y1 - pad_y,
            )),
        };
        // Prepend so buttons are ordered left-to-right
        buttons.insert(0, btn);
    }
    buttons
}

/// Scans from `start_x` for the rightmost non-background column and the
/// background column just left of it; returns `(right_edge, width)`.
fn find_vertical_edge(
    img: &Frame,
    start_x: i32,
    header: Rect,
    bg_color: Rgba,
    search_left: bool,
) -> (i32, i32) {
    let step = if search_left { -1 } else { 1 };

    let mut right_edge = -1;
    let mut x = start_x;
    'found_right_edge: while x >= header.x0 && x <= header.x1 {
        let mut y = header.y0;
        while y < header.y1 {
            if !colors_similar(pixel_rgba(img, x, y), bg_color) {
                right_edge = x;
                break 'found_right_edge;
            }
            y += 1;
        }
        x += step;
    }

    if right_edge == -1 {
        return (-1, -1);
    }

    let mut left_edge = -1;
    x = right_edge;
    'found_left_edge: while x >= header.x0 && x <= header.x1 {
        let mut y = header.y0;
        while y < header.y1 {
            if !colors_similar(pixel_rgba(img, x, y), bg_color) {
                x += step;
                continue 'found_left_edge;
            }
            y += 1;
        }
        left_edge = x;
        break 'found_left_edge;
    }

    if left_edge == -1 {
        return (-1, -1);
    }

    (right_edge, right_edge - left_edge)
}

fn find_header_top(img: &Frame, title_mid_x: i32, title_min_y: i32, bg_color: Rgba) -> i32 {
    let mut y = title_min_y;
    while y > 0 {
        if !colors_similar(pixel_rgba(img, title_mid_x, y), bg_color) {
            return y;
        }
        y -= 1;
    }
    title_min_y
}

/// Unused in the detection pipeline (kept for parity with the Go helper).
#[allow(dead_code)]
fn is_background_pixel(img: &Frame, x: i32, text_bbox: Rect, bg_color: Rgba) -> bool {
    let y = text_bbox.y0;
    colors_similar(pixel_rgba(img, x, y), bg_color)
}

fn is_background_column(img: &Frame, x: i32, text_bbox: Rect, bg_color: Rgba) -> bool {
    let mut y = text_bbox.y0;
    while y < text_bbox.y1 {
        if !colors_similar(pixel_rgba(img, x, y), bg_color) {
            return false;
        }
        y += 1;
    }
    true
}

fn is_not_background_column(img: &Frame, x: i32, text_bbox: Rect, bg_color: Rgba) -> bool {
    let height = text_bbox.y1 - text_bbox.y0;
    if height <= 0 {
        return false;
    }
    let mut non_bg = 0;
    let mut y = text_bbox.y0;
    while y < text_bbox.y1 {
        if !colors_similar(pixel_rgba(img, x, y), bg_color) {
            non_bg += 1;
        }
        y += 1;
    }
    // Treat column as border/outside if at least 85% of pixels differ from
    // the header background.
    non_bg * 100 >= height * 85
}

fn detect_background_color(img: &Frame, text_bbox: Rect) -> Rgba {
    let mid_x = text_bbox.x0 + (text_bbox.x1 - text_bbox.x0) / 2;
    let mid_y = text_bbox.y0 + (text_bbox.y1 - text_bbox.y0) / 2;
    let sample_points = [
        (text_bbox.x0 - 2, text_bbox.y0),
        (text_bbox.x0 - 2, mid_y),
        (text_bbox.x1 + 2, text_bbox.y0),
        (text_bbox.x1 + 2, mid_y),
        (text_bbox.x0, text_bbox.y0 - 2),
        (mid_x, text_bbox.y0 - 2),
        (text_bbox.x1, text_bbox.y0 - 2),
        (text_bbox.x0, text_bbox.y1 + 2),
        (mid_x, text_bbox.y1 + 2),
        (text_bbox.x1, text_bbox.y1 + 2),
    ];

    let mut color_count: Vec<(String, usize)> = Vec::new();
    for (px, py) in sample_points {
        if px >= 0 && py >= 0 && px < img.w as i32 && py < img.h as i32 {
            let c = rgba_string(pixel_rgba(img, px, py));
            match color_count.iter_mut().find(|(k, _)| *k == c) {
                Some((_, count)) => *count += 1,
                None => color_count.push((c, 1)),
            }
        }
    }

    let mut max_count = 0;
    let mut dominant_color = String::new();
    for (color, count) in &color_count {
        if *count > max_count {
            max_count = *count;
            dominant_color = color.clone();
        }
    }
    parse_color(&dominant_color)
}

/// Loads a PNG image as a frame.
pub fn load_image(path: &str) -> Result<Frame, VisionError> {
    let data = std::fs::read(path).map_err(VisionError::OpenFile)?;
    let img = image::load_from_memory_with_format(&data, image::ImageFormat::Png)
        .map_err(|e| VisionError::DecodePng(e.to_string()))?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Ok(Frame::from_rgba(w, h, rgba.into_raw()))
}

/// Go's `colorsSimilar`: the sum of the 16-bit RGB channel differences is
/// below 0x2000.
pub fn colors_similar(c1: Rgba, c2: Rgba) -> bool {
    let (r1, g1, b1, _) = rgba16(c1);
    let (r2, g2, b2, _) = rgba16(c2);
    abs_diff(r1, r2) + abs_diff(g1, g2) + abs_diff(b1, b2) < 0x2000
}

fn abs_diff(a: u32, b: u32) -> u32 {
    if a > b { a - b } else { b - a }
}

/// Go's `rgbaString`: `RGBA(r,g,b,a)` with the 16-bit channels shifted to 8
/// bits.
fn rgba_string(c: Rgba) -> String {
    let (r, g, b, a) = rgba16(c);
    format!("RGBA({},{},{},{})", r >> 8, g >> 8, b >> 8, a >> 8)
}

/// Go's `parseColor`: parses `RGBA(r,g,b,a)` back into a colour (anything
/// unparsable yields zeros).
fn parse_color(s: &str) -> Rgba {
    let body = s.strip_prefix("RGBA(").and_then(|rest| rest.strip_suffix(')')).unwrap_or("");
    let mut parts = body.split(',');
    let mut next = || parts.next().and_then(|p| p.trim().parse::<u8>().ok()).unwrap_or(0);
    Rgba::new(next(), next(), next(), next())
}

/// Detects the window bottom by tracing the border colour down from the
/// header.
fn detect_window_height(img: &Frame, header: Rect, border_right: i32, bg_color: Rgba) -> i32 {
    let _ = bg_color;
    let border_color = detect_border_color(img, header, border_right);

    let start_y = header.y1;
    let max_y = img.h as i32;
    let mut window_bottom = start_y;

    let mut y = start_y;
    while y < max_y && y < start_y + MAX_HEIGHT_SEARCH {
        let mut valid_border = true;
        for x in [border_right] {
            if x < 0 || x >= img.w as i32 {
                continue;
            }
            if !colors_similar(pixel_rgba(img, x, y), border_color) {
                valid_border = false;
                break;
            }
        }
        if !valid_border {
            return y;
        }
        window_bottom = y;
        y += 1;
    }

    window_bottom
}

fn detect_border_color(img: &Frame, header: Rect, border_right: i32) -> Rgba {
    let mut color_count: Vec<(String, usize)> = Vec::new();
    let mut y = header.y0;
    while y < header.y1 {
        for x in [border_right - 1, border_right - 2] {
            if x >= 0 {
                let c = rgba_string(pixel_rgba(img, x, y));
                match color_count.iter_mut().find(|(k, _)| *k == c) {
                    Some((_, count)) => *count += 1,
                    None => color_count.push((c, 1)),
                }
            }
        }
        y += 1;
    }

    let mut max_count = 0;
    let mut dominant_color = String::new();
    for (color, count) in &color_count {
        if *count > max_count {
            max_count = *count;
            dominant_color = color.clone();
        }
    }
    parse_color(&dominant_color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use th_core::Frame;

    #[test]
    fn colors_similar_uses_16bit_threshold() {
        let a = Rgba::new(30, 30, 30, 255);
        let b = Rgba::new(40, 40, 40, 255);
        // 10 * 257 * 3 = 7710 < 0x2000.
        assert!(colors_similar(a, b));
        let c = Rgba::new(41, 40, 40, 255);
        // 11*257 + 10*257 + 10*257 = 7967 < 8192.
        assert!(colors_similar(a, c));
        let d = Rgba::new(42, 40, 40, 255);
        // 12*257+... = 8224 >= 8192.
        assert!(!colors_similar(a, d));
        // Go's color.RGBA is already premultiplied, so alpha is not factored
        // in by RGBA(): the same RGB with a different alpha is similar, while
        // transparent red vs transparent blue is not.
        assert!(colors_similar(Rgba::new(30, 30, 30, 252), Rgba::new(30, 30, 30, 255)));
        assert!(!colors_similar(Rgba::new(255, 0, 0, 0), Rgba::new(0, 0, 255, 0)));
    }

    #[test]
    fn rgba_string_and_parse_color_roundtrip() {
        let c = Rgba::new(10, 20, 30, 255);
        let s = rgba_string(c);
        assert_eq!(s, "RGBA(10,20,30,255)");
        assert_eq!(parse_color(&s), c);
        assert_eq!(parse_color(""), Rgba::new(0, 0, 0, 0));
        assert_eq!(parse_color("garbage"), Rgba::new(0, 0, 0, 0));
    }

    #[test]
    fn detect_background_color_picks_the_dominant_sample() {
        let mut f = Frame::filled(100, 60, [30, 30, 30, 255]);
        // Paint a title text block (white) in the middle.
        let text_bbox = Rect::new(20, 10, 60, 20);
        for y in 10..20 {
            for x in 20..60 {
                f.set(x, y, [255, 255, 255, 255]);
            }
        }
        // All sample points around the text bbox are the window background.
        let bg = detect_background_color(&f, text_bbox);
        assert_eq!(bg, Rgba::new(30, 30, 30, 255));
        let _ = bg;
    }

    /// Builds a synthetic window: dark background, a centred title band, two
    /// title-bar buttons and a continuous right border.
    fn synthetic_window() -> (Frame, Rect) {
        let (w, h) = (200u32, 100u32);
        let bg = [30, 30, 30, 255];
        let fg = [220, 220, 220, 255];
        let border = [80, 80, 80, 255];
        let mut f = Frame::filled(w, h, bg);

        // Title text block: rows 10..=19, cols 20..=59.
        for y in 10..20 {
            for x in 20..60 {
                f.set(x, y, fg);
            }
        }
        // Two buttons inside the title bar: cols 120..=129 and 140..=149,
        // rows 10..=15 (they cover 60% of the title text rows, below the 85%
        // "border column" threshold, so the scan reaches the window border).
        for (a, b) in [(120, 130), (140, 150)] {
            for y in 10..16 {
                for x in a..b {
                    f.set(x, y, fg);
                }
            }
        }
        // Right window border: column 160, from the header top down.
        for y in 9..100 {
            f.set(160, y, border);
        }
        // Left window border at column 0.
        for y in 9..100 {
            f.set(0, y, border);
        }
        // Top border row at y=9.
        for x in 0..161 {
            f.set(x, 9, border);
        }

        (f, Rect::new(20, 10, 60, 20))
    }

    #[test]
    fn detect_window_finds_header_and_buttons() {
        let (frame, text_bbox) = synthetic_window();
        let json = detect_window(&frame, text_bbox, "Terminal").expect("detect_window");

        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let win = &v["window"];
        assert_eq!(win["title"], "Terminal");
        // Go's image.Rectangle JSON shape.
        assert!(win["header"]["Min"]["X"].is_number());
        assert!(win["header"]["Max"]["Y"].is_number());
        assert!(win["bbox"]["Min"]["X"].is_number());
        assert!(win["bbox"]["Max"]["X"].is_number());

        let buttons = win["buttons"].as_array().unwrap();
        assert_eq!(buttons.len(), 2, "json: {json}");
        // Ordered left-to-right: maximize (left), close (right).
        assert_eq!(buttons[0]["name"], "maximize");
        assert_eq!(buttons[1]["name"], "close");
        let b0 = &buttons[0]["bbox"];
        assert_eq!(b0["Min"]["X"], 119);
        assert_eq!(b0["Max"]["X"], 129);
        assert_eq!(b0["Min"]["Y"], 10);
        assert_eq!(b0["Max"]["Y"], 20);
        let b1 = &buttons[1]["bbox"];
        assert_eq!(b1["Min"]["X"], 139);
        assert_eq!(b1["Max"]["X"], 149);
        // Header spans from the title's left edge to just before the border.
        assert_eq!(win["header"]["Min"]["X"], 20);
        assert_eq!(win["header"]["Max"]["X"], 159);
        assert_eq!(win["header"]["Min"]["Y"], 10);
        assert_eq!(win["header"]["Max"]["Y"], 20);
        // Window bbox right edge is the border column.
        assert_eq!(win["bbox"]["Max"]["X"], 160);
        assert_eq!(win["bbox"]["Max"]["Y"], 99);

        // Pretty printed with 2-space indent like Go's MarshalIndent.
        assert!(json.starts_with("{\n  \"window\": {\n    \"title\": \"Terminal\","), "json: {json}");
    }

    #[test]
    fn detect_window_errors_without_button_pattern() {
        // A plain frame with a title block but no buttons or border.
        let mut f = Frame::filled(100, 50, [30, 30, 30, 255]);
        for y in 10..20 {
            for x in 20..40 {
                f.set(x, y, [255, 255, 255, 255]);
            }
        }
        let err = detect_window(&f, Rect::new(20, 10, 40, 20), "t").unwrap_err();
        // No right pattern (no space/buttons to the right) or too few buttons.
        match &err {
            VisionError::Header(msg) => assert_eq!(msg, "right pattern not found"),
            VisionError::ButtonDetection(n) => assert!(*n < 2, "unexpected button count {n}"),
            other => panic!("unexpected error: {other}"),
        }
        assert_eq!(err.to_string(), match err {
            VisionError::Header(_) => "header detection failed: right pattern not found".to_string(),
            VisionError::ButtonDetection(n) => format!("button detection failed: found {n} buttons"),
            _ => unreachable!(),
        });
    }

    #[test]
    fn image_rect_json_matches_go_image_rectangle() {
        let r = ImageRect::from_rect(Rect::new(1, 2, 3, 4));
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            r#"{"Min":{"X":1,"Y":2},"Max":{"X":3,"Y":4}}"#
        );
        assert_eq!(r.to_rect(), Rect::new(1, 2, 3, 4));
    }
}
