//! Port of `backend/internal/execution-engine/concept-space/v1/pager.go`.
//!
//! `pagerProber` finds the workspace switcher (the pager) in a panel: a row
//! of equal adjacent cells, one per virtual desktop, the current one darker.
//! Each cell is a workspace; the row is the switcher. Read from the pixels
//! alone — the column profile along the panel's middle rows: a cell is a span
//! of uniform columns unlike the panel, the cells are cut apart by darker
//! border lines or by a change of fill.

use crate::*;
use std::sync::{LazyLock, Mutex};

/// Finds the workspace switcher in a panel: a row of equal adjacent cells (one
/// per virtual desktop), the current one darker.
///
/// Go: `pagerProber` / `PagerProber`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PagerProber;

impl Prober for PagerProber {
    fn id(&self) -> &str {
        "pixel.pager"
    }

    fn kind(&self) -> &str {
        "pixel"
    }

    fn desc(&self) -> &str {
        "Finds the workspace switcher in a panel: a row of equal adjacent cells (one per virtual desktop), the current one darker."
    }

    fn needs(&self) -> Vec<String> {
        vec!["desktop.panel".to_string()]
    }

    fn probe(&self, _ctx: &Ctx, obs: &Observation, px: &Pixels, _scope: &Scope) -> anyhow::Result<Vec<Evidence>> {
        let mut out: Vec<Evidence> = Vec::new();
        // Whole panel strips: the panel prober also reports partial strips (a
        // panel's ends, its items' spans); the cells are read along a whole
        // strip.
        let mut panels: Vec<Rect> = Vec::new();
        for pn in obs.evidence("desktop.panel") {
            if pn.conf < 0.5 {
                continue;
            }
            panels.push(pn.rect.clamp(obs.w, obs.h));
        }
        // Pieces of one strip (the same rows, touching or within a gap of 40
        // px) are one strip.
        let mut merged: Vec<Rect> = Vec::new();
        for pr in panels {
            let mut absorbed = false;
            for i in 0..merged.len() {
                let m = merged[i];
                if abs64(m.y0 - pr.y0) <= 6 && abs64(m.y1 - pr.y1) <= 14 {
                    // the same rows: one strip, whatever lies between the pieces
                    merged[i] = Rect::new(m.x0.min(pr.x0), m.y0.min(pr.y0), m.x1.max(pr.x1), m.y1.max(pr.y1));
                    absorbed = true;
                    break;
                }
            }
            if !absorbed {
                merged.push(pr);
            }
        }
        for pr in merged {
            if pr.h() < 12 || pr.w() < 60 || (pr.w() > obs.w * 9 / 10 && pr.h() < 20) {
                // the full-width strips of the screen edge are panels too; fine
                // — only their height must be enough to hold the cells
                if pr.h() < 12 {
                    continue;
                }
            }
            let bg = dominant_color(obs, pr, 6);
            let (y0, y1) = (pr.y0 + 4, pr.y1 - 4);
            if y1 - y0 < 4 {
                continue;
            }
            // Per column: the mean color and how uniform the column is.
            let n = pr.x1 - pr.x0;
            if n < 40 {
                continue;
            }
            let mut col: Vec<Rgb> = vec![Rgb::default(); n as usize];
            let mut uniform: Vec<f64> = vec![0.0; n as usize];
            for i in 0..n {
                let x = pr.x0 + i;
                let (mut sr, mut sg, mut sb) = (0i32, 0i32, 0i32);
                let (mut cnt, mut same) = (0i32, 0i32);
                let mut y = y0;
                while y < y1 {
                    let c = px.at(x, y);
                    sr += c.r as i32;
                    sg += c.g as i32;
                    sb += c.b as i32;
                    cnt += 1;
                    y += 2;
                }
                if cnt == 0 {
                    continue;
                }
                let m = Rgb::new((sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8);
                col[i as usize] = m;
                let mut y = y0;
                while y < y1 {
                    if dist(px.at(x, y), m) <= 18 {
                        same += 1;
                    }
                    y += 2;
                }
                uniform[i as usize] = same as f64 / cnt as f64;
            }
            let mut cell: Vec<bool> = vec![false; n as usize];
            for i in 0..n {
                cell[i as usize] = uniform[i as usize] >= 0.75 && dist(col[i as usize], bg) > 16;
            }
            // Runs of cell columns (a border line between cells is not a cell
            // column: up to 3 such columns are bridged).
            let mut start: i32 = -1;
            let mut gap: i32 = 0;
            let mut cells_n = 0;
            for c in &cell {
                if *c {
                    cells_n += 1;
                }
            }
            pager_trace(&format!("panel {} bg {} cell columns {} of {}", rect_v(pr), rgb_v(bg), cells_n, n));
            let mut flush = |a: i32, b: i32, out: &mut Vec<Evidence>| {
                pager_trace(&format!("run {}..{} (x {}..{}) width {}", a, b, pr.x0 + a, pr.x0 + b, b - a));
                if b - a < 28 {
                    return;
                }
                let evs = split_run(&col, a, b, pr.x0, y0, y1, bg);
                pager_trace(&format!("run {}..{}: {} evidence", a, b, evs.len()));
                out.extend(evs);
            };
            for i in 0..n {
                if cell[i as usize] {
                    if start < 0 {
                        start = i;
                    }
                    gap = 0;
                } else if start >= 0 {
                    gap += 1;
                    if gap > 30 {
                        flush(start, i - gap + 1, &mut out);
                        start = -1;
                    }
                }
            }
            if start >= 0 {
                flush(start, n, &mut out);
            }
        }
        // The best switcher only: the longest row of cells.
        if out.len() > 1 {
            let mut switchers = 0;
            let mut keep_idx: Option<usize> = None;
            for (i, e) in out.iter().enumerate() {
                if e.concept_id == "de.workspace-switcher" {
                    switchers += 1;
                    let wider = match keep_idx {
                        None => true,
                        Some(k) => e.rect.w() > out[k].rect.w(),
                    };
                    if wider {
                        keep_idx = Some(i);
                    }
                }
            }
            if let (true, Some(keep)) = (switchers > 1, keep_idx) {
                let keep_rect = out[keep].rect;
                let mut filtered: Vec<Evidence> = Vec::new();
                for (i, e) in out.into_iter().enumerate() {
                    if e.concept_id == "de.workspace-switcher" && i != keep {
                        continue;
                    }
                    if e.concept_id == "workspace" && !keep_rect.pad(2).contains_rect(&e.rect) {
                        continue;
                    }
                    filtered.push(e);
                }
                out = filtered;
            }
        }
        Ok(out)
    }
}

/// The debug hook of the pager detector (Go's `PagerDebug`): a debugging tool
/// may install a printer of its reasoning.
pub static PAGER_DEBUG: LazyLock<Mutex<Option<Box<dyn Fn(&str) + Send + Sync>>>> = LazyLock::new(|| Mutex::new(None));

fn pager_trace(msg: &str) {
    if let Ok(g) = PAGER_DEBUG.lock() {
        if let Some(f) = g.as_ref() {
            f(msg);
        }
    }
}

/// A colour as Go's `%v` prints its `rgb` struct.
fn rgb_v(c: Rgb) -> String {
    format!("{{{} {} {}}}", c.r, c.g, c.b)
}

/// A rect as Go's `%v` prints it (`{x0 y0 x1 y1}`).
fn rect_v(r: Rect) -> String {
    format!("{{{} {} {} {}}}", r.x0, r.y0, r.x1, r.y1)
}

/// Cuts a run of cell columns into cells (by darker border lines or a change
/// of fill) and emits the switcher and its cells when they look like a pager:
/// at least two cells of about the same width. `x_base` is the screen x of
/// column `a`.
///
/// Go: `(*pagerProber).splitRun`.
fn split_run(col: &[Rgb], a: i32, b: i32, x_base: i32, y0: i32, y1: i32, bg: Rgb) -> Vec<Evidence> {
    let bright = |i: i32| -> i32 { col[i as usize].r as i32 + col[i as usize].g as i32 + col[i as usize].b as i32 };
    // Cells: spans of columns unlike the panel (the pager draws its cells a
    // couple of pixels apart, so the panel's color shows between them).
    let mut cells: Vec<(i32, i32)> = Vec::new();
    let mut x = a;
    while x < b {
        if dist(col[x as usize], bg) <= 16 {
            x += 1;
            continue;
        }
        let s = x;
        while x < b && dist(col[x as usize], bg) > 16 {
            x += 1;
        }
        cells.push((s, x));
    }
    // A span holding two fills (the current cell drawn against another with
    // no gap between them) is two cells.
    let mut split: Vec<(i32, i32)> = Vec::new();
    for c in &cells {
        let mut last = c.0;
        let mut x = c.0 + 4;
        while x + 3 < c.1 {
            if dist(col[(x - 1) as usize], col[(x + 1) as usize]) > 24
                && dist(col[(x - 1) as usize], col[x as usize]) <= 24
                && dist(col[(x + 1) as usize], col[x as usize]) <= 24
            {
                x += 1;
                continue; // a border line, not a fill change
            }
            if dist(col[(x - 2) as usize], col[(x + 1) as usize]) > 36
                && dist(col[(x - 4) as usize], col[(x - 2) as usize]) <= 16
                && dist(col[(x + 1) as usize], col[(x + 3) as usize]) <= 16
            {
                split.push((last, x));
                last = x;
            }
            x += 1;
        }
        split.push((last, c.1));
    }
    // Thin spans are borders, not cells.
    let cells: Vec<(i32, i32)> = split.into_iter().filter(|c| c.1 - c.0 >= 14).collect();
    pager_trace(&format!("cells {:?}", cells));
    if cells.len() < 2 {
        return Vec::new();
    }
    // Equal widths (a pager draws its cells alike): each within a third of
    // the median — the current cell may be drawn narrower (a pressed button).
    let mut widths: Vec<i32> = cells.iter().map(|c| c.1 - c.0).collect();
    widths.sort();
    let med = widths[widths.len() / 2];
    for cw in &widths {
        if cw * 2 < med || *cw > med * 4 / 3 || *cw > 160 {
            return Vec::new();
        }
    }
    // Which cell is current: the darkest fill (the pager shades the current
    // one).
    let mut current = 0usize;
    let mut dark_b = 1i32 << 30;
    for (k, c) in cells.iter().enumerate() {
        let mid = (c.0 + c.1) / 2;
        let br = bright(mid);
        if br < dark_b {
            current = k;
            dark_b = br;
        }
    }
    let row = Rect::new(
        x_base + cells[0].0,
        y0 - 4,
        x_base + cells[cells.len() - 1].1,
        y1 + 4,
    );
    let mut out: Vec<Evidence> = Vec::new();
    let mut switcher = Evidence::new(
        "de.workspace-switcher",
        "pixel.pager",
        round(0.6 + 0.08 * cells.len() as f64, 2.0),
        row,
    );
    switcher.set_detail("shape", "rectangle");
    switcher.set_detail("shapeConf", 0.7f64);
    switcher.set_detail("count", cells.len() as i64);
    switcher.set_detail("current", current as i64);
    switcher.set_detail("static", true);
    out.push(switcher);
    for (k, c) in cells.iter().enumerate() {
        let r = Rect::new(x_base + c.0, y0 - 4, x_base + c.1, y1 + 4);
        // A cell of a row of equal cells in a panel is a workspace with little
        // doubt; the shaded one (the current workspace) with less.
        let mut conf = 0.84;
        let mut e = Evidence::new("workspace", "pixel.pager", conf, r);
        e.set_detail("shape", "rectangle");
        e.set_detail("shapeConf", 0.8f64);
        e.set_detail("index", k as i64);
        e.set_detail("count", cells.len() as i64);
        e.set_detail("static", true);
        if k == current {
            conf = 0.92;
            e.conf = conf;
            e.set_detail("current", true);
        }
        out.push(e);
        let mut geo = Evidence::new("geo.rectangle", "pixel.pager", 0.85, r);
        geo.set_detail("shape", "rectangle");
        geo.set_detail("shapeConf", 0.85f64);
        geo.set_detail("static", true);
        out.push(geo);
    }
    out
}

/// Lists the workspace switcher's cells on a frame from left to right, and
/// which of them is the current workspace (-1 when unknown).
///
/// Go: `PagerCells`.
pub fn pager_cells(obs: &Observation) -> (Vec<Rect>, i32) {
    let mut cells: Vec<Rect> = Vec::new();
    let mut current: i32 = -1;
    for e in obs.evidence("workspace") {
        if e.prober_id != "pixel.pager" {
            continue;
        }
        cells.push(e.rect);
        if e.detail_bool("current") {
            current = cells.len() as i32 - 1;
        }
    }
    cells.sort_by(|a, b| a.x0.cmp(&b.x0));
    (cells, current)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The workspace switcher's cells come out left to right, and the current
    /// one is the cell that carries the `current` flag; another prober's
    /// workspace evidence is not a pager cell.
    ///
    /// Go: `PagerCells` (pager.go).
    #[test]
    fn pager_cells_are_left_to_right_and_flag_the_current() {
        let obs = Observation::new_shared(0, None, None);
        let mut a = Evidence::new("workspace", "pixel.pager", 0.92, Rect::new(100, 0, 150, 20));
        a.set_detail("index", 0i64);
        a.set_detail("current", true);
        obs.add(a);
        let mut b = Evidence::new("workspace", "pixel.pager", 0.84, Rect::new(200, 0, 250, 20));
        b.set_detail("index", 1i64);
        obs.add(b);
        // another prober's "workspace" evidence is not a pager cell
        obs.add(Evidence::new("workspace", "pixel.other", 0.9, Rect::new(0, 0, 50, 20)));
        let (cells, cur) = pager_cells(&obs);
        assert_eq!(
            cells,
            vec![Rect::new(100, 0, 150, 20), Rect::new(200, 0, 250, 20)],
            "pager cells"
        );
        assert_eq!(cur, 0, "the current workspace is the flagged cell");
        let empty = Observation::new_shared(0, None, None);
        let (cells, cur) = pager_cells(&empty);
        assert!(cells.is_empty());
        assert_eq!(cur, -1);
    }
}
