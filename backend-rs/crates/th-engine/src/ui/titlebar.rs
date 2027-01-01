//! Port of `backend/internal/execution-engine/concept-space/v1/titlebar.go`.
//!
//! `titlebarProber` finds windows by their title bar alone. Every window
//! manager draws a strip at the top of a window with the title at the left and
//! two to four small buttons at the right; a window whose body has the
//! desktop's own color (a black terminal on a black desktop) is invisible to
//! the cover and frame probers, but its title bar is not. The window's bounds
//! follow from the bar: the same width, down to the last row that is not the
//! desktop.

use crate::*;

/// Finds a window by its title bar: a uniform strip with text at the left and
/// small buttons at the right; the window extends below it to the last row
/// that is not the desktop.
///
/// Go: `titlebarProber` / `TitlebarProber`.
#[derive(Clone, Copy, Debug, Default)]
pub struct TitlebarProber;

impl Prober for TitlebarProber {
    fn id(&self) -> &str {
        "pixel.titlebar"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Finds a window by its title bar: a uniform strip with text at the left and small buttons at the right; the window extends below it to the last row that is not the desktop."
    }

    fn needs(&self) -> Vec<String> {
        vec!["desktop.label".to_string()]
    }

    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let Some(s) = scope.space.as_deref() else {
            return Ok(Vec::new());
        };
        if obs.w < 200 {
            return Ok(Vec::new());
        }
        let me = self.id();
        // Once per frame: the window probers are reached through many concepts.
        for e in obs.evidence_all(C_WINDOW) {
            if e.prober_id == me {
                return Ok(Vec::new());
            }
        }
        let desktop = desktop_color(px, scope);
        let mut out: Vec<Evidence> = Vec::new();
        let mut wins: Vec<Rect> = Vec::new();
        // 1. The header is the top band of a window: for every window any
        // prober placed, its top is the first row that is not the desktop (a
        // candidate may start at the panel above it), that band is its header
        // when it differs from the body under it or shows a few glyphs at its
        // right (buttons), and a desktop-colored gap in the band splits
        // neighbors that were merged. Where windows can begin: under the top
        // panel.
        let mut panel_bottom = 28;
        for pn in obs.evidence("desktop.panel") {
            if pn.rect.y0 <= 8 && pn.rect.y1 + 2 > panel_bottom {
                panel_bottom = pn.rect.y1 + 2;
            }
        }
        // The browser pages on screen: a picture or a paragraph of a page is
        // not a window, however much it looks like a covered patch.
        let areas = page_areas(obs, Some(s.graph().as_ref()));
        let mut fixed: Vec<Rect> = Vec::new();
        for w in obs.evidence_all(C_WINDOW) {
            if w.rect.h() < 80
                || w.rect.w() < 120
                || (w.detail_string("from") == "titlebar" && w.rect.y0 > 2)
            {
                continue; // already placed from its own title bar
            }
            if w.rect.w() >= obs.w * 19 / 20 && w.rect.h() >= obs.h * 3 / 5 {
                continue; // the whole screen is not a window candidate
            }
            if w.prober_id != "x11.windows" && rect_in_areas(w.rect, &areas) {
                continue; // a picture or paragraph of the page a browser shows is not a window
            }
            let mut parts: Vec<Rect> = vec![w.rect];
            if w.rect.w() > 400 {
                parts = split_at_gaps(px, obs, w.rect, desktop, panel_bottom);
            }
            for part in parts {
                let top = first_window_row(px, obs, part, desktop, panel_bottom);
                if top < 0 || top > part.y0 + part.h() / 2 {
                    continue;
                }
                let band = Rect::new(
                    part.x0 + 2,
                    top,
                    part.x1 - 2,
                    top + 30.min((part.y1 - top) / 3),
                );
                let body = Rect::new(
                    band.x0,
                    band.y1 + 2,
                    band.x1,
                    (part.y1 - 2).min(band.y1 + 30),
                );
                if body.y1 <= body.y0 {
                    continue;
                }
                let buttons = Rect::new((band.x1 - 110).max(band.x0), band.y0, band.x1, band.y1);
                let gl = 1.0 - px.rect_estimate(buttons, 24, 40).share;
                if dist(
                    px.rect_estimate(band, 24, 40).color,
                    px.rect_estimate(body, 24, 40).color,
                ) < 25
                    && gl < 0.01
                {
                    continue;
                }
                let win = Rect::new(part.x0, top, part.x1, part.y1);
                fixed.push(win);
                out.push(Evidence::new("geo.rectangle", me, 0.8, band));
                let mut hdr = Evidence::new("desktop.window-header", me, 0.8, band);
                hdr.set_detail("titleBar", true);
                hdr.set_detail("from", "window-top");
                out.push(hdr);
            }
        }
        // The placed windows take their true tops (and separate where they
        // were merged): the candidates they came from no longer describe them.
        obs.retain_evidence(C_WINDOW, |e| {
            // The window manager's own list is the ground truth of what
            // windows exist and how big they are: a maximized window covers the
            // screen and is a window still. Only pixel candidates are cleaned
            // up here.
            if e.prober_id == "x11.windows" {
                return true;
            }
            // A window does not start in the panel; a candidate that does is
            // not one.
            if e.prober_id != me
                && ((e.rect.y0 < panel_bottom - 2 && e.rect.h() < obs.h - 40)
                    || (e.rect.w() >= obs.w * 19 / 20 && e.rect.h() >= obs.h * 3 / 5)
                    || overlaps_any(e.rect, &fixed)
                    || rect_in_areas(e.rect, &areas))
            {
                return false; // starts in the panel, is the whole screen, was placed anew from its title bar, or lies in a browser page
            }
            true
        });
        if !fixed.is_empty() {
            for win in &fixed {
                let mut e = Evidence::new(C_WINDOW, me, 0.88, *win);
                e.set_detail("from", "titlebar");
                out.push(e);
            }
        }
        // 2. Without a candidate (a window the other probers could not place),
        // a strip with a title at the left or buttons at the right is a title
        // bar.
        let mut y = 28;
        while y < obs.h - 40 {
            // a title bar is at least 14 rows tall: an 8-row grid meets every one
            if ctx.is_done() {
                return Err(anyhow::anyhow!("context canceled"));
            }
            let mut x = 0;
            while x < obs.w - 160 {
                let c = px.at(x, y);
                let mut x2 = x + 16;
                while x2 < obs.w && dist(px.at(x2, y), c) <= 30 {
                    x2 += 16;
                }
                if x2 - x < 168 || dist(c, desktop) < 40 {
                    x = x2 + 16;
                    continue;
                }
                // Exact ends, then the strip's vertical extent at its left end.
                while x > 0 && dist(px.at(x - 1, y), c) <= 30 {
                    x -= 1;
                }
                while x2 < obs.w && dist(px.at(x2, y), c) <= 30 {
                    x2 += 1;
                }
                // The strip's height: the widest extent found at a few columns
                // — the title may run far to the right, and the ends hold the
                // icon and the buttons, any of which would cut a single column
                // short.
                let (mut y0, mut y1) = (y, y);
                for f in [2, 7, 4] {
                    // thirds: middle, right of the title, between
                    let xm = x + (x2 - x) * f / 10;
                    let (mut a0, mut a1) = (y, y);
                    while a0 > 2 && dist(px.at(xm, a0 - 1), c) <= 30 {
                        a0 -= 1;
                    }
                    while a1 < obs.h - 2 && dist(px.at(xm, a1), c) <= 30 {
                        a1 += 1;
                    }
                    if a1 - a0 > y1 - y0 {
                        y0 = a0;
                        y1 = a1;
                    }
                }
                // The scan row may run through the title: the strip's top rows
                // are clean, so its true ends are found along them (title and
                // buttons are inside the bar, not before it).
                if y1 - y0 >= 10 {
                    let ey = y0 + 2;
                    while x > 0 && dist(px.at(x - 1, ey), c) <= 30 {
                        x -= 1;
                    }
                    while x2 < obs.w && dist(px.at(x2, ey), c) <= 30 {
                        x2 += 1;
                    }
                }
                let bar = Rect::new(x, y0, x2, y1);
                x = x2 + 16;
                if bar.h() >= 10 {
                    y = y.max(bar.y1 - 1); // the rest of this strip would only find the same bar
                }
                if bar.h() < 10 || bar.h() > 60 || bar.w() < 160 || bar.y0 <= 2 {
                    continue;
                }
                // A panel is a band at the screen's edge, not a title bar.
                let mut is_panel = false;
                for pn in obs.evidence("desktop.panel") {
                    if pn.rect.iou(&bar) > 0.3 {
                        is_panel = true;
                        break;
                    }
                }
                if is_panel {
                    continue;
                }
                // Buttons at the right, a title somewhere in the left three
                // fifths (it may be long, or centered: nothing is required to
                // be empty).
                let w = bar.w();
                let left = Rect::new(bar.x0 + 2, bar.y0 + 2, bar.x0 + w * 60 / 100, bar.y1 - 2);
                let right = Rect::new(
                    left.x1.max(bar.x1 - 110),
                    bar.y0 + 2,
                    bar.x1 - 2,
                    bar.y1 - 2,
                );
                // Tolerant of a gradient bar; sampled coarsely first and finely
                // only where a title is plausible (the scan is most of this
                // prober's cost).
                let gl = |r: Rect, n: i32| -> f64 { 1.0 - px.rect_estimate(r, n, 50).share };
                let (l, rg) = (gl(left, 40), gl(right, 24));
                if (l < 0.004 || l > 0.4) && (rg < 0.01 || rg > 0.5) {
                    continue;
                }
                let win = Rect::new(bar.x0, bar.y0, bar.x1, window_bottom(px, obs, bar, desktop));
                if win.h() < 60 {
                    continue;
                }
                // A picture or a text block of the browser page is not a
                // window, however much its top band looks like a title bar.
                if page_body_box(obs, Some(s.graph().as_ref()), bar)
                    || page_body_box(obs, Some(s.graph().as_ref()), win)
                {
                    continue;
                }
                // The next strips below belong to this window: don't rescan
                // them.
                y = y.max(win.y1);
                if wins.iter().any(|o| o.iou(&win) > 0.5) {
                    continue;
                }
                wins.push(win);
                // A window starts at its title bar: a region that merely
                // overlaps it (from the panel down to its bottom) is not where
                // the window is.
                obs.retain_evidence(C_WINDOW, |e| {
                    !(e.prober_id != me && e.rect.iou(&win) > 0.5 && abs64(e.rect.y0 - win.y0) > 12)
                });
                // The bar is a rectangle (what a header requires) at the top
                // of the window.
                out.push(Evidence::new("geo.rectangle", me, 0.85, bar));
                let mut hdr = Evidence::new("desktop.window-header", me, 0.85, bar);
                hdr.set_detail("titleBar", true);
                out.push(hdr);
                out.push(Evidence::new("geo.rectangle", me, 0.8, win));
                let mut e = Evidence::new(C_WINDOW, me, 0.88, win);
                e.set_detail("from", "titlebar");
                out.push(e);
            }
            y += 8;
        }
        Ok(out)
    }
}

/// The last row under the bar that is not the desktop: a body of the desktop's
/// color is transparent to this, so the window's own border (or the end of a
/// colored body) is what ends it.
///
/// Go: `windowBottom`.
fn window_bottom(px: &Pixels, obs: &Observation, bar: Rect, desktop: Rgb) -> i32 {
    // The bottom is the last row that is not the desktop, but only while such
    // rows keep coming: a dock or an icon far below the window must not stretch
    // it. A body of the desktop's color is transparent to this, so a black
    // window on a black desktop ends at its own border line: its side borders
    // (found just under the bar) are followed down to the bottom.
    let mut last = bar.y1;
    let (l, r) = frame_sides(px, obs, bar, desktop);
    let mut y = bar.y1;
    while y < obs.h - 28 {
        if row_is_window(px, bar, y, desktop) || sides_hold(px, l, r, y, desktop) {
            last = y;
        } else if y - last > 24 {
            break;
        }
        y += 4;
    }
    obs.h.min(last + 3)
}

/// Finds the window's outer side borders: on a row under the bar, the first
/// non-desktop pixel from outside the bar's ends. (-1 when none.)
///
/// Go: `frameSides`.
fn frame_sides(px: &Pixels, obs: &Observation, bar: Rect, desktop: Rgb) -> (i32, i32) {
    let y = (obs.h - 1).min(bar.y1 + 8);
    let mut l = -1;
    let mut r = -1;
    // The bar's ends may overshoot the frame by a few pixels (a shadow read as
    // part of the strip), so the search reaches well inside them too.
    let mut x = 0.max(bar.x0 - 14);
    let hi = (obs.w - 1).min(bar.x0 + 24);
    while x <= hi {
        if dist(px.at(x, y), desktop) > 36 {
            l = x;
            break;
        }
        x += 1;
    }
    let mut x = (obs.w - 1).min(bar.x1 + 14);
    let lo = 0.max(bar.x1 - 24);
    while x >= lo {
        if dist(px.at(x, y), desktop) > 36 {
            r = x;
            break;
        }
        x -= 1;
    }
    (l, r)
}

/// Reports whether both side borders are still present on a row.
///
/// Go: `sidesHold`.
fn sides_hold(px: &Pixels, l: i32, r: i32, y: i32, desktop: Rgb) -> bool {
    if l < 0 || r < 0 {
        return false;
    }
    let hold = |x: i32| -> bool {
        for d in -1..=1 {
            if dist(px.at(x + d, y), desktop) > 36 {
                return true;
            }
        }
        false
    };
    hold(l) && hold(r)
}

/// Reports whether most of a row across the bar's width is not the desktop
/// color (a body row, or the window's border line).
///
/// Go: `rowIsWindow`.
fn row_is_window(px: &Pixels, bar: Rect, y: i32, desktop: Rgb) -> bool {
    let (mut n, mut hits) = (0, 0);
    let step = (bar.w() / 24).max(1);
    let mut x = bar.x0 + 2;
    while x < bar.x1 - 2 && n < 24 {
        n += 1;
        if dist(px.at(x, y), desktop) > 36 {
            hits += 1;
        }
        x += step;
    }
    n > 0 && hits * 2 >= n
}

/// The first row of a candidate where most of the width is not the desktop:
/// where the window (its header) really starts.
///
/// Go: `firstWindowRow`.
fn first_window_row(px: &Pixels, _obs: &Observation, r: Rect, desktop: Rgb, from: i32) -> i32 {
    let step = (r.w() / 24).max(1);
    let mut y = r.y0.max(from);
    while y < r.y1 - 40 {
        let (mut n, mut hits) = (0, 0);
        let mut x = r.x0 + 2;
        while x < r.x1 - 2 && n < 24 {
            n += 1;
            if dist(px.at(x, y), desktop) > BG_TOLERANCE {
                hits += 1;
            }
            x += step;
        }
        if n > 0 && hits * 2 >= n {
            return y;
        }
        y += 4;
    }
    -1
}

/// Splits a candidate at columns that show nothing but the desktop from top to
/// bottom (two windows side by side taken as one).
///
/// Go: `splitAtGaps`.
fn split_at_gaps(px: &Pixels, obs: &Observation, r: Rect, desktop: Rgb, from: i32) -> Vec<Rect> {
    // does this column hold anything that is not the desktop (panels and docks
    // excluded)?
    let col = |x: i32| -> bool {
        let mut y = r.y0.max(from);
        let hi = r.y1.min(obs.h - 60);
        while y < hi {
            if dist(px.at(x, y), desktop) > BG_TOLERANCE {
                return true;
            }
            y += 32;
        }
        false
    };
    let mut parts: Vec<Rect> = Vec::new();
    let mut start = r.x0;
    let mut gap = 0;
    let mut x = r.x0;
    while x < r.x1 {
        if !col(x) {
            gap += 16;
            x += 16;
            continue;
        }
        if gap >= 16 && x - gap - start >= 120 {
            parts.push(Rect::new(start, r.y0, x - gap + 4, r.y1));
            start = x;
        }
        gap = 0;
        x += 16;
    }
    if r.x1 - start >= 120 {
        parts.push(Rect::new(start, r.y0, r.x1, r.y1));
    }
    parts
}

/// Reports whether `r` overlaps any of `list` by more than 30% (IoU).
///
/// Go: `overlapsAny`.
pub fn overlaps_any(r: Rect, list: &[Rect]) -> bool {
    for o in list {
        if r.iou(o) > 0.3 {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rect overlapping any of a list by more than 30% IoU is "overlapping".
    ///
    /// Go: `overlapsAny` (titlebar.go).
    #[test]
    fn overlaps_any_cases() {
        let list = vec![Rect::new(0, 0, 100, 100), Rect::new(200, 0, 300, 100)];
        assert!(overlaps_any(Rect::new(10, 10, 90, 90), &list));
        assert!(!overlaps_any(Rect::new(400, 0, 500, 100), &list));
        // just touching edges is not an overlap
        assert!(!overlaps_any(Rect::new(100, 0, 200, 100), &list));
        assert!(!overlaps_any(Rect::new(0, 0, 10, 10), &list));
    }
}

/// Go: `browserui_test.go` — the window buttons are named on the glyphs of
/// the header: the maximize slot is centred on the maximize glyph, not on the
/// close one.
#[cfg(test)]
mod window_button_slot_tests {
    use super::*;
    use crate::test_support::{new_synth_screen, new_test_space};
    use std::sync::Arc;
    use std::time::Duration;

    /// Go: `TestWindowButtonSlotsOnTheGlyphs`.
    #[test]
    fn window_button_slots_on_the_glyphs() {
        let s = new_test_space();
        let win = Rect::new(400, 200, 1200, 800);
        let img = new_synth_screen(1920, 1080).with_window(win).img;
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let ctx = Ctx::background();
        // The synthesised header has three buttons: minimize, maximize, close
        // (rightmost), each 28 wide at X1-96, X1-64, X1-32, with its glyph at
        // bx+9..bx+19, Y0+9..Y0+19.
        for (concept, cx, cy) in [
            ("desktop.window-button.maximize", win.x1 - 50, win.y0 + 14),
            ("desktop.window-button.close", win.x1 - 18, win.y0 + 14),
            ("desktop.window-button.minimize", win.x1 - 82, win.y0 + 14),
        ] {
            let mut best: Option<Arc<Instance>> = None;
            for inst in s.new_evaluator(&obs).evaluate(&ctx, concept, 8) {
                if inst.identified
                    && best
                        .as_ref()
                        .map(|b| inst.posterior > b.posterior)
                        .unwrap_or(true)
                {
                    best = Some(inst);
                }
            }
            let Some(best) = best else {
                panic!("{concept} not identified");
            };
            let (gx, gy) = best.rect.center();
            assert!(
                abs64(gx - cx) <= 4 && abs64(gy - cy) <= 4,
                "{concept} at ({gx},{gy}), want the glyph centre ({cx},{cy})"
            );
        }
    }
}

/// Go: `titlebar_real_test.go` — `TestTitlebarFindsBlackWindowOnBlackDesktop`.
#[cfg(test)]
mod real_screenshot_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    /// A Go testdata PNG looked up under `crates/th-engine/testdata/`, the
    /// Go package tree and `$TH_GO_TESTDATA` (as probers.rs' tests do).
    fn load_go_testdata(name: &str) -> Option<Frame> {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut tried = vec![
            base.join("testdata").join(name),
            base.join("../../../backend/internal/execution-engine/concept-space/v1/testdata")
                .join(name),
        ];
        if let Ok(dir) = std::env::var("TH_GO_TESTDATA") {
            tried.push(std::path::Path::new(&dir).join(name));
        }
        for path in tried {
            let Ok(img) = image::open(&path) else {
                continue;
            };
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            return Some(Frame::from_rgba(w, h, rgba.into_raw()));
        }
        None
    }

    /// The frame is a real Xfce screenshot: a terminal (black body) on a
    /// black starfield wallpaper. The window is found by its title bar and
    /// followed down by its side borders — the body is the desktop's color.
    /// The Go test only logs what the readers see (it asserts nothing).
    /// Ignored by default: it needs the Go testdata `cur.png` screenshot and
    /// reads the pixels of a full screen.
    #[test]
    #[ignore = "needs the Go testdata cur.png screenshot (reads pixels of a full screen)"]
    fn titlebar_finds_black_window_on_black_desktop() {
        let Some(img) = load_go_testdata("cur.png") else {
            return; // the Go test skips when the screenshot is not present
        };
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        let ctx = Ctx::background();
        for cid in ["desktop.panel", "desktop.label", "desktop.window"] {
            s.ensure_evidence(&ctx, &obs, cid, 0)
                .unwrap_or_else(|e| panic!("{cid}: {e}"));
        }
        let px = Pixels::new(obs.clone(), "zz");
        let d = desktop_color(
            &px,
            &Scope {
                space: Some(s.clone()),
                ..Default::default()
            },
        );
        let bg_known = s.any_background_known();
        let stat = s
            .lock_state()
            .env_stats
            .get("desktop.color")
            .copied()
            .unwrap_or(0.0);
        eprintln!("desktop color {d:?}  bgKnown any={bg_known}  envStats desktop.color={stat}");
        let mut y = 116;
        while y <= 150 {
            eprintln!(
                "row {y}: x=852 {:?}  x=900 {:?}  x=1200 {:?}  x=1560 {:?}",
                px.at(852, y),
                px.at(900, y),
                px.at(1200, y),
                px.at(1560, y)
            );
            y += 4;
        }
        let raw = obs.raw_evidence();
        for cid in ["desktop.window", "desktop.window-header", "geo.rectangle"] {
            let empty: Vec<Arc<Evidence>> = Vec::new();
            let list = raw.get(cid).unwrap_or(&empty);
            for (n, e) in list.iter().enumerate() {
                if n < 6 {
                    eprintln!(
                        "{cid} {} {:?} conf={:.2} {}",
                        e.prober_id,
                        e.rect,
                        e.conf,
                        e.detail_string("from")
                    );
                }
            }
            eprintln!("{cid}: {} raw evidence", list.len());
        }
    }
}
