use th_core::{Frame, Rect};
use th_vision::*;

fn set_raw(f: &mut Frame, x: i32, y: i32, r: u8, g: u8, b: u8, a: u8) {
    f.set(x, y, [r, g, b, a]);
}

fn synthetic_window() -> (Frame, Rect) {
    let (w, h) = (200u32, 100u32);
    let mut f = Frame::filled(w, h, [30, 30, 30, 255]);
    for y in 10..20 {
        for x in 20..60 {
            set_raw(&mut f, x, y, 220, 220, 220, 255);
        }
    }
    for (a, b) in [(120, 130), (140, 150)] {
        for y in 10..16 {
            for x in a..b {
                set_raw(&mut f, x, y, 220, 220, 220, 255);
            }
        }
    }
    for y in 9..100 {
        set_raw(&mut f, 160, y, 80, 80, 80, 255);
    }
    for y in 9..100 {
        set_raw(&mut f, 0, y, 80, 80, 80, 255);
    }
    for x in 0..161 {
        set_raw(&mut f, x, 9, 80, 80, 80, 255);
    }
    (f, Rect::new(20, 10, 60, 20))
}

fn structured_image(w: u32, h: u32) -> Frame {
    let mut f = Frame::filled(w, h, [255, 255, 255, 255]);
    let mut idx: u32 = 0;
    for v in 0..60u32 {
        let count = 100 - v;
        for _ in 0..count {
            let x = (idx % w) as i32;
            let y = (idx / w) as i32;
            set_raw(&mut f, x, y, v as u8, v as u8, v as u8, 255);
            idx += 1;
        }
    }
    set_raw(&mut f, 1, 1, 200, 100, 50, 128);
    set_raw(&mut f, 2, 2, 200, 100, 50, 0);
    set_raw(&mut f, 78, 58, 10, 250, 10, 255);
    f
}

fn main() {
    let (img, bbox) = synthetic_window();
    match detect_window(&img, bbox, "Terminal") {
        Ok(out) => {
            println!("DETECT_ERR: <nil>");
            println!("DETECT: {out:?}");
        }
        Err(e) => {
            println!("DETECT_ERR: {e}");
        }
    }
    println!("DOM_WINDOW: {}", dominant_colors_to_json_string(&dominant_colors(&img, 5)));

    let st = structured_image(80, 60);
    let pts = [(0, 0), (1, 1), (2, 2), (3, 3), (10, 10), (39, 29)];
    let gray_img = convert_to_grayscale(&st);
    let grays: Vec<String> = pts
        .iter()
        .map(|(x, y)| gray_img.at(*x as u32, *y as u32).to_string())
        .collect();
    println!("GRAY_CHECK: [{}]", grays.join(" "));
    println!("DOM_STRUCT: {}", dominant_colors_to_json_string(&dominant_colors(&st, 12)));
    println!("BB_STRUCT: {:?}", bounding_box_array_to_json_string(&find_bounding_boxes(&st)));
    println!("BB_STRUCT_EMPTY: {:?}", bounding_box_array_to_json_string(&[]));
}
