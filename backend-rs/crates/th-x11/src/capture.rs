//! Screen capture and the small image helpers (port of
//! `internal/screenshot/capture.go`).
//!
//! The capture reads the root window pixels with `GetImage` (X11 returns
//! BGRX/BGRA, reordered to opaque RGBA in one pass) and draws a simple red
//! cross at the cursor, exactly like the Go function.

use image::ImageFormat;
use th_core::Frame;
use x11rb::protocol::xproto::ConnectionExt as XprotoExt;
use x11rb::protocol::xproto::ImageFormat as XImageFormat;

use crate::conn::shared_connection;
use crate::error::X11Error;

/// Capture the X11 screen of the `$DISPLAY` display.
///
/// The server passes the configured display (`th_config::display()`), which
/// mirrors Go's use of `*config.Display`; an empty string uses `$DISPLAY`.
pub fn capture_x11_screenshot() -> Result<Frame, X11Error> {
    capture_x11_frame("")
}

/// Capture the X11 screen of a display into an RGBA [`Frame`].
pub fn capture_x11_frame(display: &str) -> Result<Frame, X11Error> {
    let cx = shared_connection(display)?;
    let root = cx.root();
    let width = cx.width();
    let height = cx.height();

    let reply = cx
        .conn()
        .get_image(XImageFormat::Z_PIXMAP, root, 0, 0, width, height, u32::MAX)?
        .reply()
        .map_err(|e| X11Error::Request(e.to_string()))?;

    // Reorder the BGRX/BGRA pixels X11 returns (the padding byte is often
    // 0x00) to opaque RGBA in one pass.
    let mut frame = Frame::new(u32::from(width), u32::from(height));
    let data = &reply.data;
    let n = frame.data.len().min(data.len());
    let mut i = 0;
    while i + 3 < n {
        frame.data[i] = data[i + 2];
        frame.data[i + 1] = data[i + 1];
        frame.data[i + 2] = data[i];
        frame.data[i + 3] = 255;
        i += 4;
    }

    // Draw a simple cursor (red cross) at the pointer position.
    let pointer = cx.query_pointer()?;
    let cursor_x = i32::from(pointer.root_x);
    let cursor_y = i32::from(pointer.root_y);
    let cursor_size = 10i32;
    let mut dx = -cursor_size;
    while dx <= cursor_size {
        if cursor_x + dx >= 0 && cursor_x + dx < i32::from(width) {
            frame.set(cursor_x + dx, cursor_y, [255, 0, 0, 255]);
        }
        if cursor_y + dx >= 0 && cursor_y + dx < i32::from(height) {
            frame.set(cursor_x, cursor_y + dx, [255, 0, 0, 255]);
        }
        dx += 1;
    }

    Ok(frame)
}

/// An 8-bit grayscale image (Go's `image.Gray`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GrayFrame {
    pub w: u32,
    pub h: u32,
    /// Row-major luminance bytes, `w * h` of them.
    pub data: Vec<u8>,
}

impl GrayFrame {
    /// The luminance at (x, y); 0 outside the frame.
    pub fn at(&self, x: i32, y: i32) -> u8 {
        if x < 0 || y < 0 || x as u32 >= self.w || y as u32 >= self.h {
            return 0;
        }
        self.data[(y as usize) * (self.w as usize) + x as usize]
    }
}

/// Convert an RGBA frame to grayscale with Go's luminosity formula
/// `(r*299 + g*587 + b*114) / 1000` on the 16-bit `RGBA()` channel values.
pub fn convert_to_grayscale(img: &Frame) -> GrayFrame {
    let mut out = GrayFrame { w: img.w, h: img.h, data: vec![0; (img.w as usize) * (img.h as usize)] };
    let (pixels, _) = img.data.as_chunks::<4>();
    for (i, px) in pixels.iter().enumerate() {
        let r = u32::from(px[0]) * 257;
        let g = u32::from(px[1]) * 257;
        let b = u32::from(px[2]) * 257;
        out.data[i] = (((r * 299 + g * 587 + b * 114) / 1000) >> 8) as u8;
    }
    out
}

/// Binarize a grayscale image: pixels brighter than `threshold` become 255,
/// the rest 0.
pub fn binarize_image(img: &GrayFrame, threshold: u8) -> GrayFrame {
    let data = img.data.iter().map(|&v| if v > threshold { 255 } else { 0 }).collect();
    GrayFrame { w: img.w, h: img.h, data }
}

/// Encode an RGBA frame to PNG bytes.
pub fn encode_to_png(img: &Frame) -> Result<Vec<u8>, X11Error> {
    let Some(buffer) = image::RgbaImage::from_raw(img.w, img.h, img.data.clone()) else {
        return Err(X11Error::Image("frame data does not match its size".to_string()));
    };
    let mut out = std::io::Cursor::new(Vec::new());
    buffer
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|e| X11Error::Image(e.to_string()))?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grayscale_uses_go_luminosity_formula() {
        let mut frame = Frame::new(2, 1);
        frame.set(0, 0, [255, 255, 255, 255]);
        frame.set(1, 0, [255, 0, 0, 255]);
        let gray = convert_to_grayscale(&frame);
        assert_eq!(gray.at(0, 0), 255);
        // (65535*299)/1000 >> 8 = 76.
        assert_eq!(gray.at(1, 0), 76);
        assert_eq!(gray.at(-1, 0), 0);
    }

    #[test]
    fn binarize_thresholds_pixels() {
        let gray = GrayFrame { w: 3, h: 1, data: vec![0, 127, 128] };
        let binary = binarize_image(&gray, 127);
        assert_eq!(binary.data, vec![0, 0, 255]);
    }

    #[test]
    fn encode_to_png_round_trips() {
        let frame = Frame::filled(2, 2, [10, 20, 30, 255]);
        let png = encode_to_png(&frame).expect("png");
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }
}
