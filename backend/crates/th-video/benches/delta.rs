//! Micro-benchmarks for the delta/tile JPEG encoder (`th-video`).
//!
//! Run with: `cargo bench -p th-video` (release profile, ~5 s).
//! Prints one line per workload: ns/op, ops/s, allocs/op, bytes/op.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use th_core::{Frame, Rect};
use th_video::{Differ, TILE_SIZE};

struct Counting;
static ALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(l.size() as u64, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(n as u64, Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn bench<F: FnMut()>(name: &str, iters: u32, mut f: F) {
    for _ in 0..2 {
        f();
    }
    ALLOCS.store(0, Ordering::Relaxed);
    BYTES.store(0, Ordering::Relaxed);
    let t0 = Instant::now();
    for _ in 0..iters {
        f();
    }
    let dt = t0.elapsed();
    let ns = dt.as_nanos() as f64 / iters as f64;
    let allocs = ALLOCS.load(Ordering::Relaxed) as f64 / iters as f64;
    let bytes = BYTES.load(Ordering::Relaxed) as f64 / iters as f64;
    println!(
        "{name:<28} {:>12.1} ns/op  {:>10.0} ops/s  {:>8.1} allocs/op  {:>12.0} B/op",
        ns,
        1e9 / ns,
        allocs,
        bytes
    );
}

/// A 1920x1080 frame roughly like a desktop: flat panels, a gradient
/// background, a block of text-like high-frequency noise and some widgets.
fn desktop(w: u32, h: u32, seed: u32) -> Frame {
    let mut f = Frame::new(w, h);
    let mut s = seed.wrapping_mul(2654435761).wrapping_add(12345);
    let mut rnd = || {
        s = s.wrapping_mul(1664525).wrapping_add(1013904223);
        (s >> 16) as u8
    };
    for y in 0..h {
        let bg = (40 + (y * 40 / h.max(1)) as u8) as u8;
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            f.data[i] = bg;
            f.data[i + 1] = bg.wrapping_add(10);
            f.data[i + 2] = bg.wrapping_add(20);
            f.data[i + 3] = 255;
        }
    }
    // A panel with a text-like block: high-frequency noisy rows in a few
    // small bands, the rest flat.
    let (px, py, pw, ph) = (300i32, 200i32, 640i32, 480i32);
    for y in py..py + ph {
        for x in px..px + pw {
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            let text_row = (y - py) % 18 < 11 && (x - px) % 8 < 6 && (y - py) % 36 < 22;
            let (r, g, b) = if text_row { (rnd(), rnd(), rnd()) } else { (245, 245, 245) };
            f.data[i] = r;
            f.data[i + 1] = g;
            f.data[i + 2] = b;
        }
    }
    // A darker second window.
    for y in 700i32..1000 {
        for x in 1100i32..1800 {
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            let v = if (y - 700) % 24 < 14 && (x - 1100) % 7 < 5 { rnd() } else { 30 };
            f.data[i] = v;
            f.data[i + 1] = v.wrapping_add(20);
            f.data[i + 2] = v.wrapping_add(40);
        }
    }
    f
}

fn with_changed_tiles(base: &Frame, tiles: &[(i32, i32)]) -> Frame {
    let mut f = base.clone();
    let ts = TILE_SIZE;
    for (ti, (tx, ty)) in tiles.iter().enumerate() {
        let mut s = 7919u32.wrapping_mul(ti as u32 + 1).wrapping_add(17);
        for y in 0..ts {
            for x in 0..ts {
                let px = tx * ts + x;
                let py = ty * ts + y;
                if px >= f.w as i32 || py >= f.h as i32 {
                    continue;
                }
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                let i = ((py as u32 * f.w + px as u32) * 4) as usize;
                f.data[i] = (s >> 16) as u8;
                f.data[i + 1] = (s >> 8) as u8;
                f.data[i + 2] = s as u8;
            }
        }
    }
    f
}

fn main() {
    let base = desktop(1920, 1080, 1);
    let changed = with_changed_tiles(&base, &[(1, 1), (12, 5), (25, 12)]);

    // Full-frame JPEG encode (+ the prev-frame clone the differ keeps).
    let mut d = Differ::new();
    bench("differ_full_1080p", 30, || {
        d.reset();
        let m = d.encode(&base).expect("full frame");
        std::hint::black_box(m.len());
    });

    // Delta with 3 changed 64x64 tiles (sub + JPEG each, plus prev clone).
    let mut d2 = Differ::new();
    d2.encode(&base).expect("prime");
    let mut flip = false;
    bench("differ_delta_3_tiles", 100, || {
        flip = !flip;
        let f = if flip { &changed } else { &base };
        let m = d2.encode(f).expect("tile delta");
        std::hint::black_box(m.len());
    });

    // Unchanged frame: tile scan only, nothing sent.
    let mut d3 = Differ::new();
    d3.encode(&base).expect("prime");
    bench("differ_unchanged_1080p", 300, || {
        assert!(d3.encode(&base).is_none());
    });

    // The subtile copy done per changed tile.
    bench("frame_sub_64x64", 2000, || {
        let s = base.sub(Rect::new(64, 64, 128, 128));
        std::hint::black_box(s.data.len());
    });

    // Whole-frame copy (the Differ keeps a copy of the last frame).
    bench("frame_clone_1080p", 300, || {
        let c = std::hint::black_box(base.clone());
        std::hint::black_box(c.data.len());
    });

    // Whole-buffer comparison of two frames (the fast unchanged-frame path).
    let base2 = base.clone();
    bench("memcmp_1080p", 300, || {
        std::hint::black_box(base.data == base2.data);
    });

    // Delta with a single changed tile.
    let one = with_changed_tiles(&base, &[(12, 5)]);
    let mut d4 = Differ::new();
    d4.encode(&base).expect("prime");
    let mut flip4 = false;
    bench("differ_delta_1_tile", 200, || {
        flip4 = !flip4;
        let f = if flip4 { &one } else { &base };
        let m = d4.encode(f).expect("tile delta");
        std::hint::black_box(m.len());
    });

    // One 64x64 tile encoded as a whole frame: the pure tile-JPEG cost.
    // (Two different tiles are alternated so the unchanged-frame JPEG cache
    // does not short-circuit the encode.)
    let mut d5 = Differ::new();
    d5.set_full_only(true);
    let tile_noise = base.sub(Rect::new(12 * 64, 5 * 64, 13 * 64, 6 * 64));
    let tile_noise2 = changed.sub(Rect::new(12 * 64, 5 * 64, 13 * 64, 6 * 64));
    let mut f5 = false;
    bench("jpeg_64x64_noise", 600, || {
        f5 = !f5;
        let t = if f5 { &tile_noise } else { &tile_noise2 };
        let m = d5.encode(t).expect("tile encode");
        std::hint::black_box(m.len());
    });
    // Fixed per-encode overhead: an 8x8 tile has almost no DCT work.
    let tiny1 = with_changed_tiles(&base, &[(0, 0)]).sub(Rect::new(0, 0, 8, 8));
    let tiny2 = with_changed_tiles(&base, &[(1, 0)]).sub(Rect::new(0, 0, 8, 8));
    let mut f7 = false;
    bench("jpeg_8x8_fixed_overhead", 2000, || {
        f7 = !f7;
        let t = if f7 { &tiny1 } else { &tiny2 };
        let m = d5.encode(t).expect("tile encode");
        std::hint::black_box(m.len());
    });
    let tile_desktop = base.sub(Rect::new(0, 0, 64, 64));
    let tile_desktop2 = base.sub(Rect::new(64, 0, 128, 64));
    let mut f6 = false;
    bench("jpeg_64x64_desktop", 600, || {
        f6 = !f6;
        let t = if f6 { &tile_desktop } else { &tile_desktop2 };
        let m = d5.encode(t).expect("tile encode");
        std::hint::black_box(m.len());
    });

    // Full-frame mode on an unchanged screen (WebRTC `mode=full` sends every
    // frame): the previous JPEG is reused, no encode.
    let mut d6 = Differ::new();
    d6.set_full_only(true);
    d6.encode(&base).expect("prime");
    bench("differ_full_only_unchanged", 300, || {
        let m = d6.encode(&base).expect("unchanged full frame");
        std::hint::black_box(m.len());
    });

    // A typical engine-view delta frame: ~12 changed tiles (the measured
    // live mean is ~34 KB per frame).
    let many = with_changed_tiles(
        &base,
        &[(2, 1), (3, 1), (4, 1), (5, 2), (6, 2), (7, 2), (8, 3), (9, 3), (10, 3), (11, 4), (12, 4), (13, 4)],
    );
    let mut d7 = Differ::new();
    d7.encode(&base).expect("prime");
    let mut flip7 = false;
    bench("differ_delta_12_tiles", 100, || {
        flip7 = !flip7;
        let f = if flip7 { &many } else { &base };
        let m = d7.encode(f).expect("tile delta");
        std::hint::black_box(m.len());
    });
}
