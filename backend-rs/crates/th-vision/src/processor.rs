//! Colour analysis and bounding-box detection (port of
//! `backend/internal/image/processor.go`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use th_core::{Frame, Rect};

/// An RGBA colour with Go's `color.RGBA` JSON shape (capital field names).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Rgba {
    #[serde(rename = "R")]
    pub r: u8,
    #[serde(rename = "G")]
    pub g: u8,
    #[serde(rename = "B")]
    pub b: u8,
    #[serde(rename = "A")]
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        Rgba { r, g, b, a }
    }

    /// An 8-bit RGB colour with full alpha.
    pub const fn from_rgb(c: th_core::Rgb) -> Rgba {
        Rgba { r: c.r, g: c.g, b: c.b, a: 255 }
    }
}

/// Go's `color.RGBA.RGBA()`: each 8-bit channel expanded to 16 bits
/// (`v |= v << 8`). Go's `RGBA` is already alpha-premultiplied, so the
/// expansion does not scale by alpha (that is `NRGBA.RGBA()`'s job).
pub(crate) fn rgba16(c: Rgba) -> (u32, u32, u32, u32) {
    let up = |v: u8| (v as u32) * 0x101;
    (up(c.r), up(c.g), up(c.b), up(c.a))
}

/// The colour of a frame pixel as Go's `image.Image.At` returns it
/// (`color.RGBA`; transparent black outside the frame).
pub(crate) fn pixel_rgba(img: &Frame, x: i32, y: i32) -> Rgba {
    let p = img.at(x, y);
    Rgba { r: p[0], g: p[1], b: p[2], a: p[3] }
}

/// Go's `color.GrayModel` conversion of an RGBA pixel.
pub(crate) fn gray_from_rgba(c: Rgba) -> u8 {
    let (r, g, b, _) = rgba16(c);
    let y = (19595u64 * r as u64 + 38470u64 * g as u64 + 7471u64 * b as u64 + (1 << 15)) >> 24;
    y as u8
}

/// An 8-bit grayscale image (Go's `*image.Gray`), origin at 0,0.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GrayImage {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

impl GrayImage {
    /// A black image of the given size.
    pub fn new(w: u32, h: u32) -> GrayImage {
        GrayImage { w, h, data: vec![0; (w as usize) * (h as usize)] }
    }

    pub fn width(&self) -> i32 {
        self.w as i32
    }

    pub fn height(&self) -> i32 {
        self.h as i32
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.w as i32, self.h as i32)
    }

    /// The gray value at (x, y); 0 outside the image.
    pub fn at(&self, x: u32, y: u32) -> u8 {
        if x >= self.w || y >= self.h {
            return 0;
        }
        self.data[(y as usize) * (self.w as usize) + x as usize]
    }

    /// Write one gray pixel (no-op outside the image).
    pub fn set(&mut self, x: u32, y: u32, v: u8) {
        if x >= self.w || y >= self.h {
            return;
        }
        self.data[(y as usize) * (self.w as usize) + x as usize] = v;
    }
}

/// A colour and its frequency in an image.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ColorCount {
    pub color: Rgba,
    pub count: usize,
    pub percentage: f64,
}

/// Extracts the most dominant colours from an image (at most `max_colors`,
/// sorted by count descending).
pub fn dominant_colors(img: &Frame, max_colors: usize) -> Vec<ColorCount> {
    let total_pixels = (img.w as usize) * (img.h as usize);

    let mut color_counts: BTreeMap<Rgba, usize> = BTreeMap::new();
    for y in 0..img.h {
        for x in 0..img.w {
            let c = pixel_rgba(img, x as i32, y as i32);
            let (r, g, b, _) = rgba16(c);
            let key = Rgba { r: r as u8, g: g as u8, b: b as u8, a: 255 };
            *color_counts.entry(key).or_insert(0) += 1;
        }
    }

    let mut colors: Vec<ColorCount> = color_counts
        .into_iter()
        .map(|(c, cnt)| ColorCount {
            color: c,
            count: cnt,
            percentage: (cnt as f64 / total_pixels as f64) * 100.0,
        })
        .collect();
    // Count descending; ties broken by colour for determinism (Go's map
    // iteration is random).
    colors.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.color.cmp(&b.color)));
    colors.truncate(max_colors);
    colors
}

/// Converts dominant colours to a JSON string (Go's
/// `DominantColorsToJSONString`): `[{"color":"#RRGGBB","percentage":"12.3%"}]`,
/// or `"null"` for an empty list (Go marshals a nil slice as `null`).
pub fn dominant_colors_to_json_string(colors: &[ColorCount]) -> String {
    if colors.is_empty() {
        return "null".to_string();
    }
    #[derive(Serialize)]
    struct Entry {
        color: String,
        percentage: String,
    }
    let response: Vec<Entry> = colors
        .iter()
        .map(|c| Entry {
            color: format!("#{:02X}{:02X}{:02X}", c.color.r, c.color.g, c.color.b),
            percentage: format!("{:.1}%", c.percentage),
        })
        .collect();
    serde_json::to_string(&response).unwrap_or_default()
}

/// Draws a 1-pixel bounding box on an image.
pub fn draw_bounding_box(img: &mut Frame, x1: i32, y1: i32, x2: i32, y2: i32, border_color: [u8; 4]) {
    let thickness = 1;
    for dy in 0..thickness {
        for dx in 0..thickness {
            let mut x = x1 + dx;
            while x <= x2 + dx {
                if x >= 0 && x < img.w as i32 {
                    img.set(x, y1 + dy, border_color);
                    img.set(x, y2 + dy, border_color);
                }
                x += 1;
            }
            let mut y = y1 + dy;
            while y <= y2 + dy {
                if y >= 0 && y < img.h as i32 {
                    img.set(x1 + dx, y, border_color);
                    img.set(x2 + dx, y, border_color);
                }
                y += 1;
            }
        }
    }
}

/// Finds the bounding box of a connected component of `(x, y)` coordinates:
/// returns `(x1, y1, x2, y2)` (min/max); an empty component yields zeros.
pub fn find_bounding_box(component: &[[i32; 2]]) -> (i32, i32, i32, i32) {
    let Some(first) = component.first() else {
        return (0, 0, 0, 0);
    };
    let (mut x1, mut y1) = (first[0], first[1]);
    let (mut x2, mut y2) = (x1, y1);
    for coords in component {
        let (x, y) = (coords[0], coords[1]);
        if x < x1 {
            x1 = x;
        }
        if x > x2 {
            x2 = x;
        }
        if y < y1 {
            y1 = y;
        }
        if y > y2 {
            y2 = y;
        }
    }
    (x1, y1, x2, y2)
}

/// A bounding box with its index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundingBox {
    pub id: i32,
    pub x: i32,
    pub y: i32,
    pub x2: i32,
    pub y2: i32,
}

/// Finds all bounding boxes in an image: dominant colours of the grayscale
/// image (first 40) with `min_abs_y=6, min_abs_x=9`, then the dominant colours
/// of the image binarised at threshold 98 with `min_abs_y=15, min_abs_x=15`.
pub fn find_bounding_boxes(img: &Frame) -> Vec<BoundingBox> {
    let mut bb_array: Vec<BoundingBox> = Vec::new();
    let mut bb_counter = 1;

    // Process original grayscale image
    let gray = convert_to_grayscale(img);
    let mut rgba = gray_to_rgba(&gray);
    let dominant = find_dominant_colors(&rgba);
    let colors: Vec<Rgba> = dominant.into_iter().take(40).collect();
    let (mut new_boxes, counter) = process_dominant_colors(&rgba, &colors, bb_counter, 6, 9);
    bb_counter = counter;
    bb_array.append(&mut new_boxes);

    // Process binarized image
    let binary = binarize_image(&gray, 98);
    rgba = gray_to_rgba(&binary);
    let colors = find_dominant_colors(&rgba);
    let (mut new_boxes, _counter) = process_dominant_colors(&rgba, &colors, bb_counter, 15, 15);
    bb_array.append(&mut new_boxes);

    bb_array
}

fn gray_to_rgba(gray: &GrayImage) -> Frame {
    let mut out = Frame::new(gray.w, gray.h);
    for y in 0..gray.h {
        for x in 0..gray.w {
            let v = gray.at(x, y);
            out.set(x as i32, y as i32, [v, v, v, 255]);
        }
    }
    out
}

/// Converts bounding boxes to an indented JSON string (4-space indent, like
/// Go's `json.MarshalIndent`); an empty list is `"null"` (Go's nil slice).
pub fn bounding_box_array_to_json_string(bb_array: &[BoundingBox]) -> String {
    if bb_array.is_empty() {
        return "null".to_string();
    }
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut buf = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, formatter);
    match bb_array.serialize(&mut ser) {
        Ok(()) => String::from_utf8(buf).unwrap_or_else(|_| "[]".to_string()),
        Err(_) => "[]".to_string(),
    }
}

/// Processes dominant colours to find bounding boxes: for each colour, the
/// connected components of the exact-colour mask and of the drift-90 mask are
/// measured and kept when they are at least `min_abs_y` tall and `min_abs_x`
/// wide.
pub fn process_dominant_colors(
    rgba_img: &Frame,
    dominant_colors: &[Rgba],
    bb_counter: i32,
    min_abs_y: i32,
    min_abs_x: i32,
) -> (Vec<BoundingBox>, i32) {
    let mut bb_array = Vec::new();
    let mut bb_counter = bb_counter;
    for color in dominant_colors {
        let mask = create_mask(rgba_img, *color, 0);
        let mask2 = create_mask(rgba_img, *color, 90);

        let mut components = find_connected_components(&mask);
        components.extend(find_connected_components(&mask2));

        for component in &components {
            let (x1, y1, x2, y2) = find_bounding_box(component);
            let absy = abs(y1, y2);
            let absx = abs(x1, x2);
            if absy < min_abs_y || absx < min_abs_x {
                continue;
            }
            bb_array.push(BoundingBox { id: bb_counter, x: x1, y: y1, x2, y2 });
            bb_counter += 1;
        }
    }
    (bb_array, bb_counter)
}

/// Converts an image to grayscale using Go's `color.GrayModel`.
pub fn convert_to_grayscale(img: &Frame) -> GrayImage {
    let mut gray = GrayImage::new(img.w, img.h);
    for y in 0..img.h {
        for x in 0..img.w {
            let c = pixel_rgba(img, x as i32, y as i32);
            gray.set(x, y, gray_from_rgba(c));
        }
    }
    gray
}

/// Thresholds a grayscale image: values below `threshold` become 0, the rest
/// 255.
pub fn binarize_image(img: &GrayImage, threshold: u8) -> GrayImage {
    let mut binary = GrayImage::new(img.w, img.h);
    for y in 0..img.h {
        for x in 0..img.w {
            let v = img.at(x, y);
            binary.set(x, y, if v < threshold { 0 } else { 255 });
        }
    }
    binary
}

fn abs(x: i32, y: i32) -> i32 {
    if x < y { y - x } else { x - y }
}

/// Clamps a value between 0 and 255. Like Go's `Clamp`, this is a no-op for
/// `u8` values.
pub fn clamp(value: u8) -> u8 {
    value
}

/// Creates a binary mask (`[y][x]`) for pixels within `drift` of
/// `dominant_color` on every channel. Channel arithmetic wraps like Go's
/// `uint8` arithmetic.
pub fn create_mask(img: &Frame, dominant_color: Rgba, drift: u8) -> Vec<Vec<bool>> {
    let width = img.w as usize;
    let height = img.h as usize;
    let mut mask = vec![vec![false; width]; height];
    let low_r = clamp(dominant_color.r.wrapping_sub(drift));
    let high_r = clamp(dominant_color.r.wrapping_add(drift));
    let low_g = clamp(dominant_color.g.wrapping_sub(drift));
    let high_g = clamp(dominant_color.g.wrapping_add(drift));
    let low_b = clamp(dominant_color.b.wrapping_sub(drift));
    let high_b = clamp(dominant_color.b.wrapping_add(drift));
    for y in 0..height {
        for x in 0..width {
            let c = pixel_rgba(img, x as i32, y as i32);
            let (r, g, b, _) = rgba16(c);
            let (qr, qg, qb) = (r as u8, g as u8, b as u8);
            if qr >= low_r && qr <= high_r && qg >= low_g && qg <= high_g && qb >= low_b && qb <= high_b
            {
                mask[y][x] = true;
            }
        }
    }
    mask
}

/// Finds the distinct colours in an image, most frequent first.
pub fn find_dominant_colors(img: &Frame) -> Vec<Rgba> {
    let mut color_counts: BTreeMap<Rgba, usize> = BTreeMap::new();
    for y in 0..img.h {
        for x in 0..img.w {
            let c = pixel_rgba(img, x as i32, y as i32);
            let (r, g, b, _) = rgba16(c);
            let key = Rgba { r: r as u8, g: g as u8, b: b as u8, a: 255 };
            *color_counts.entry(key).or_insert(0) += 1;
        }
    }
    let mut counts: Vec<(Rgba, usize)> = color_counts.into_iter().collect();
    count_desc(&mut counts);
    counts.into_iter().map(|(c, _)| c).collect()
}

fn count_desc(counts: &mut [(Rgba, usize)]) {
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
}

/// The percentage of pixels in `component` that are set in `mask`.
pub fn calculate_percentage(component: &[[i32; 2]], mask: &[Vec<bool>]) -> f64 {
    let total_pixels = component.len();
    let mut dominant_pixels = 0usize;
    for coords in component {
        let (x, y) = (coords[0] as usize, coords[1] as usize);
        if mask.get(y).and_then(|row| row.get(x)).copied().unwrap_or(false) {
            dominant_pixels += 1;
        }
    }
    (dominant_pixels as f64 / total_pixels as f64) * 100.0
}

/// Finds 4-connected components in a binary mask, scanning rows top to bottom
/// and columns left to right (same stack order as Go).
pub fn find_connected_components(mask: &[Vec<bool>]) -> Vec<Vec<[i32; 2]>> {
    let height = mask.len();
    if height == 0 {
        return Vec::new();
    }
    let width = mask[0].len();
    if width == 0 {
        return Vec::new();
    }

    let mut visited = vec![vec![false; width]; height];
    let mut components: Vec<Vec<[i32; 2]>> = Vec::new();
    let mut stack: Vec<(i32, i32)> = Vec::new();

    for y in 0..height {
        for x in 0..width {
            if mask[y][x] && !visited[y][x] {
                let mut component: Vec<[i32; 2]> = Vec::new();
                stack.push((x as i32, y as i32));
                visited[y][x] = true;

                while let Some((cx, cy)) = stack.pop() {
                    component.push([cx, cy]);
                    for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                        let nx = cx + dx;
                        let ny = cy + dy;
                        if nx >= 0 && nx < width as i32 && ny >= 0 && ny < height as i32 {
                            let (nxu, nyu) = (nx as usize, ny as usize);
                            if mask[nyu][nxu] && !visited[nyu][nxu] {
                                stack.push((nx, ny));
                                visited[nyu][nxu] = true;
                            }
                        }
                    }
                }
                components.push(component);
            }
        }
    }
    components
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gray_conversion_matches_go_gray_model() {
        // Opaque white → 255, black → 0.
        assert_eq!(gray_from_rgba(Rgba::new(255, 255, 255, 255)), 255);
        assert_eq!(gray_from_rgba(Rgba::new(0, 0, 0, 255)), 0);
        // Go color.GrayModel for opaque (255,0,0): (19595*65535 + 32768) >> 24 = 76.
        assert_eq!(gray_from_rgba(Rgba::new(255, 0, 0, 255)), 76);
        assert_eq!(gray_from_rgba(Rgba::new(0, 255, 0, 255)), 150);
        assert_eq!(gray_from_rgba(Rgba::new(0, 0, 255, 255)), 29);
        // Go's color.RGBA is already premultiplied: RGBA() only expands the
        // 8-bit channels, so alpha does not change the gray value.
        assert_eq!(gray_from_rgba(Rgba::new(200, 100, 50, 128)), 124);
        assert_eq!(gray_from_rgba(Rgba::new(200, 100, 50, 0)), 124);
        assert_eq!(gray_from_rgba(Rgba::new(255, 255, 255, 128)), 255);
    }

    #[test]
    fn dominant_colors_counts_and_percentages() {
        let mut f = Frame::new(4, 2);
        for x in 0..4 {
            f.set(x, 0, [255, 0, 0, 255]);
        }
        f.set(0, 1, [0, 255, 0, 255]);
        f.set(1, 1, [0, 255, 0, 255]);
        f.set(2, 1, [0, 0, 255, 255]);
        f.set(3, 1, [0, 0, 255, 255]);

        let colors = dominant_colors(&f, 10);
        assert_eq!(colors.len(), 3);
        assert_eq!(colors[0].count, 4);
        assert_eq!(colors[0].color, Rgba::new(255, 0, 0, 255));
        assert_eq!(colors[0].percentage, 50.0);
        assert_eq!(colors[1].count, 2);
        assert_eq!(colors[2].count, 2);
        // Ties are ordered by colour: green (0,255,0) before blue (0,0,255).
        assert_eq!(colors[1].color, Rgba::new(0, 0, 255, 255));
        assert_eq!(colors[2].color, Rgba::new(0, 255, 0, 255));

        // maxColors truncates.
        assert_eq!(dominant_colors(&f, 1).len(), 1);

        // JSON shape matches Go's DominantColorsToJSONString.
        let json = dominant_colors_to_json_string(&colors);
        assert_eq!(
            json,
            r##"[{"color":"#FF0000","percentage":"50.0%"},{"color":"#0000FF","percentage":"25.0%"},{"color":"#00FF00","percentage":"25.0%"}]"##
        );
        assert_eq!(dominant_colors_to_json_string(&[]), "null");
        // Go's color.RGBA JSON shape (capital field names).
        assert_eq!(
            serde_json::to_string(&colors[0]).unwrap(),
            r#"{"color":{"R":255,"G":0,"B":0,"A":255},"count":4,"percentage":50.0}"#
        );
    }

    #[test]
    fn draw_bounding_box_and_find_bounding_box() {
        let mut f = Frame::new(10, 10);
        draw_bounding_box(&mut f, 2, 3, 5, 7, [1, 2, 3, 255]);
        // Top and bottom edges.
        for x in 2..=5 {
            assert_eq!(f.at(x, 3), [1, 2, 3, 255]);
            assert_eq!(f.at(x, 7), [1, 2, 3, 255]);
        }
        // Left and right edges.
        for y in 3..=7 {
            assert_eq!(f.at(2, y), [1, 2, 3, 255]);
            assert_eq!(f.at(5, y), [1, 2, 3, 255]);
        }
        // Interior untouched.
        assert_eq!(f.at(3, 4), [0, 0, 0, 0]);

        // Out-of-bounds drawing is clipped, not a panic: the box (-2,-2)-(1,1)
        // draws the bottom edge at y=1 and the right edge at x=1.
        let mut g = Frame::new(4, 4);
        draw_bounding_box(&mut g, -2, -2, 1, 1, [9, 9, 9, 255]);
        assert_eq!(g.at(0, 0), [0, 0, 0, 0]);
        assert_eq!(g.at(0, 1), [9, 9, 9, 255]);
        assert_eq!(g.at(1, 0), [9, 9, 9, 255]);
        assert_eq!(g.at(1, 1), [9, 9, 9, 255]);

        assert_eq!(find_bounding_box(&[[3, 4], [1, 9], [5, 2]]), (1, 2, 5, 9));
        assert_eq!(find_bounding_box(&[]), (0, 0, 0, 0));
    }

    #[test]
    fn mask_components_and_percentage() {
        // A 5x5 frame: a 3x2 red block at (1,1).
        let mut f = Frame::new(5, 5);
        for y in 1..=2 {
            for x in 1..=3 {
                f.set(x, y, [255, 0, 0, 255]);
            }
        }
        let red = Rgba::new(255, 0, 0, 255);
        let mask = create_mask(&f, red, 0);
        assert_eq!(mask.len(), 5);
        assert_eq!(mask[0].len(), 5);
        assert!(mask[1][1]);
        assert!(mask[2][3]);
        assert!(!mask[0][0]);

        let components = find_connected_components(&mask);
        assert_eq!(components.len(), 1);
        assert_eq!(components[0].len(), 6);
        assert_eq!(find_bounding_box(&components[0]), (1, 1, 3, 2));
        assert_eq!(calculate_percentage(&components[0], &mask), 100.0);

        // With drift 90 the background (0,0,0) is far from red (diff 255).
        assert!(!mask_has(&create_mask(&f, red, 90), 0, 0));

        // Two separate components.
        let mut g = Frame::new(5, 5);
        g.set(0, 0, [255, 255, 255, 255]);
        g.set(4, 4, [255, 255, 255, 255]);
        let white = Rgba::new(255, 255, 255, 255);
        let comps = find_connected_components(&create_mask(&g, white, 0));
        assert_eq!(comps.len(), 2);
        assert_eq!(find_bounding_box(&comps[0]), (0, 0, 0, 0));
        assert_eq!(find_bounding_box(&comps[1]), (4, 4, 4, 4));

        // calculate_percentage of an empty component is NaN (0/0 in Go).
        assert!(calculate_percentage(&[], &mask).is_nan());
    }

    fn mask_has(mask: &[Vec<bool>], x: usize, y: usize) -> bool {
        mask[y][x]
    }

    #[test]
    fn find_bounding_boxes_finds_a_rectangular_region() {
        // 20x20 white frame with a 12x8 black rectangle at (4,6).
        let mut f = Frame::filled(20, 20, [255, 255, 255, 255]);
        for y in 6..14 {
            for x in 4..16 {
                f.set(x, y, [0, 0, 0, 255]);
            }
        }
        let boxes = find_bounding_boxes(&f);
        // The black rectangle (drift 0 and drift 90 masks) produces boxes
        // spanning at least x=4..=15, y=6..=13.
        assert!(!boxes.is_empty());
        assert!(boxes.iter().any(|b| b.x == 4 && b.y == 6 && b.x2 == 15 && b.y2 == 13));
        assert!(boxes.iter().all(|b| b.id >= 1));

        // JSON: 4-space indent like Go's MarshalIndent, empty list is "null".
        let json = bounding_box_array_to_json_string(&boxes);
        assert!(json.starts_with("[\n    {\n        \"id\": "));
        assert_eq!(bounding_box_array_to_json_string(&[]), "null");
    }

    #[test]
    fn binarize_threshold_98() {
        let mut g = GrayImage::new(3, 1);
        g.set(0, 0, 0);
        g.set(1, 0, 97);
        g.set(2, 0, 98);
        let b = binarize_image(&g, 98);
        assert_eq!(b.at(0, 0), 0);
        assert_eq!(b.at(1, 0), 0);
        assert_eq!(b.at(2, 0), 255);
        assert_eq!(clamp(200), 200);
    }

    #[test]
    fn wraparound_mask_matches_go_uint8_arithmetic() {
        // Go: dominantColor.R - drift wraps when R < drift; Clamp is a no-op.
        let f = Frame::filled(1, 1, [10, 20, 30, 255]);
        let c = Rgba::new(10, 20, 30, 255);
        // Low bound wraps to 10 - 90 = 176 (mod 256), high = 100 → empty range.
        let mask = create_mask(&f, c, 90);
        assert!(!mask[0][0]);
        // Drift 200: low = 66, high = 210 → pixel 10 is outside.
        let mask = create_mask(&f, c, 200);
        assert!(!mask[0][0]);
    }
}
