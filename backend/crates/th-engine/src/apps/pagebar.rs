//! Port of `backend/internal/execution-engine/concept-space/v1/pagebar.go`.
//!
//! ---- Text written on a coloured bar of a page --------------------------------
//!
//! A page's text is not always written on the page's paper: a navigation bar,
//! a header, a footer or a coloured section has a fill of its own, and its
//! text is written against that fill — white on the dark red of a site's
//! navigation bar, say. To the page's paper the whole bar is ink, so the
//! page's own text bands either skip the bar (a solid row across the page is
//! a rule, not a line) or read the bar's gaps as letters ("\".~~-~"). The bars
//! are found first — runs of rows where most of the width is off the paper —
//! and their text is read against the bar's fill, in any colours.
//!
//! A label's box on a bar is the ink's own extent (the rows its glyphs
//! occupy), never the band's: a logo, a field or a button on the same rows is
//! taller than the text, and a box that tall misleads the letter reader's
//! measure of the line ("About" is read "Atmm" in the band's height and read
//! right in the text's own rows).

use crate::*;
use serde_json::json;
use std::time::{Duration, Instant};

/// The tallest strip the bar reader reads as a bar: a navigation bar, a
/// header, a footer. A coloured block taller than this is a hero band
/// ([`hero_blocks`]), read row by row like the page's own rows.
pub const BAR_MAX_H: i32 = 320;

/// The tallest coloured block read as a hero band: a whole coloured page
/// background is not a hero.
pub const HERO_MAX_H: i32 = 760;

/// How long one bar's labels are read for: a few words are what a bar
/// carries; a picture that passed for one is not read whole.
pub const BAR_TEXT_BUDGET: Duration = Duration::from_secs(8);


/// A pixel reader for bulk scans on the same contract as [`Pixels::at`]: it
/// reads the frame slice directly through [`Pixels::bulk_frame`] when no
/// overlay hides pixels and reads are not being recorded, and falls back to
/// `Pixels::at` (which records the overlay and the read) otherwise. Reads in
/// the bulk path are counted with [`Pixels::add_reads`] when the scan is
/// dropped.
pub(crate) struct PxScan<'a> {
    px: &'a Pixels,
    frame: Option<&'a [Rgb]>,
    w: i32,
    h: i32,
    reads: std::cell::Cell<usize>,
}

impl<'a> PxScan<'a> {
    #[inline]
    pub(crate) fn new(px: &'a Pixels) -> PxScan<'a> {
        PxScan {
            px,
            frame: px.bulk_frame(),
            w: px.obs().w,
            h: px.obs().h,
            reads: std::cell::Cell::new(0),
        }
    }

    #[inline]
    pub(crate) fn at(&self, x: i32, y: i32) -> Rgb {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return Rgb::default();
        }
        match self.frame {
            Some(frame) => {
                self.reads.set(self.reads.get() + 1);
                frame.get((y * self.w + x) as usize).copied().unwrap_or_default()
            }
            None => self.px.at(x, y),
        }
    }

    /// The frame's rows for a scan that has clamped its columns to the frame:
    /// `row(y)` is the whole row when the fast path applies (and the scan
    /// counts its own reads), else `None`.
    #[inline]
    pub(crate) fn rows(&self) -> Option<&'a [Rgb]> {
        self.frame
    }

    #[inline]
    pub(crate) fn add_reads(&self, n: usize) {
        if self.frame.is_some() {
            self.px.add_reads(n);
        }
    }
}

impl Drop for PxScan<'_> {
    fn drop(&mut self) {
        if self.frame.is_some() {
            let n = self.reads.get();
            if n > 0 {
                self.px.add_reads(n);
            }
        }
    }
}

/// The runs of rows of the page that are mostly off the paper (every other
/// row is sampled; at least 60% of the sampled columns differ from the page's
/// paper, at least 12 rows tall). A coloured bar, a hero band and a photo
/// across the page are such runs.
pub fn off_paper_runs(px: &Pixels, page: Rect, bg: Rgb) -> Vec<Rect> {
    let page = page.clamp(px.obs().w, px.obs().h);
    if page.w() < 40 || page.h() < 12 {
        return Vec::new();
    }
    const STRIDE: i32 = 4;
    let cols = (page.w() / STRIDE).max(1);
    let scan = PxScan::new(px);
    let frame = scan.rows();
    let sw = scan.w as usize;
    let x0 = page.x0 as usize;
    let ncols = cols as usize;
    let mut evals = 0usize;
    let mut off_paper = |y: i32| -> i32 {
        evals += 1;
        let mut n = 0;
        match frame {
            // Row-major: one pass along the sampled columns of the row.
            Some(frame) => {
                let row = y as usize * sw + x0;
                for i in 0..ncols {
                    if dist(frame[row + i * STRIDE as usize], bg) > 48 {
                        n += 1;
                    }
                }
            }
            None => {
                for i in 0..cols {
                    if dist(px.at(page.x0 + i * STRIDE, y), bg) > 48 {
                        n += 1;
                    }
                }
            }
        }
        n
    };
    let mut out: Vec<Rect> = Vec::new();
    let mut run: i32 = -1;
    let mut y = page.y0;
    while y <= page.y1 {
        if y < page.y1 && off_paper(y) * 10 >= cols * 6 {
            if run < 0 {
                run = y;
            }
            y += 2;
            continue;
        }
        if run >= 0 && y - run >= 12 {
            // Only the rows that are off the paper: the scan looks at every
            // other row, so the run's first or last row may be the paper's.
            while run < y && off_paper(run) * 10 < cols * 6 {
                run += 1;
            }
            while y - 1 > run && off_paper(y - 1) * 10 < cols * 6 {
                y -= 1;
            }
            if y - run >= 12 {
                out.push(Rect::new(page.x0, run, page.x1, y));
            }
        }
        run = -1;
        y += 2;
    }
    if frame.is_some() {
        scan.add_reads(evals * cols as usize);
    }
    out
}

/// The coloured bars of a page: runs of rows where at least 60% of the
/// sampled columns are off the paper, a bar's height tall, split where the
/// fill changes. A hero band (a big coloured block with a picture in it) is
/// taller than a bar and is read by [`hero_blocks`] instead.
pub fn color_bars(px: &Pixels, page: Rect, bg: Rgb) -> Vec<Rect> {
    color_bars_of(px, page, bg, &off_paper_runs(px, page, bg))
}

/// [`color_bars`] on the runs [`off_paper_runs`] has already found: a page
/// probe reads the bars and the hero bands off one scan of the page.
pub(crate) fn color_bars_of(px: &Pixels, page: Rect, bg: Rgb, runs: &[Rect]) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    for run in runs {
        if run.h() > BAR_MAX_H {
            continue; // a hero band, not a bar
        }
        out.extend(split_bar_by_fill(px, page, bg, *run));
    }
    out
}

/// A page's hero band: a large coloured block across the page (a hero banner)
/// and the fill its text is written against.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeroBlock {
    pub rect: Rect,
    pub fill: Rgb,
}

/// The page's hero bands: runs of rows off the paper taller than a bar
/// (`BAR_MAX_H..HERO_MAX_H`) of which one dominant colour covers most of the
/// block — a big coloured section, gradient and picture included. A photo or
/// a collage with no dominant colour is not a hero band.
pub fn hero_blocks(px: &Pixels, page: Rect, bg: Rgb) -> Vec<HeroBlock> {
    hero_blocks_of(px, bg, &off_paper_runs(px, page, bg))
}

/// [`hero_blocks`] on the runs [`off_paper_runs`] has already found.
pub(crate) fn hero_blocks_of(px: &Pixels, bg: Rgb, runs: &[Rect]) -> Vec<HeroBlock> {
    let mut out: Vec<HeroBlock> = Vec::new();
    for run in runs {
        let run = *run;
        if run.h() <= BAR_MAX_H || run.h() > HERO_MAX_H {
            continue;
        }
        let (fill, share) = region_color_share(px, run);
        if share < 0.5 || dist(fill, bg) < 48 {
            continue; // not one coloured block: a photo, a page of pictures
        }
        out.push(HeroBlock { rect: run, fill });
    }
    out
}

/// Cuts a run of bar rows into bars of one fill: the colour is sampled down a
/// column just inside the bar's left edge, and a new bar starts where it
/// changes. Each bar's horizontal extent is the run of off-paper pixels on
/// its middle row (a bar is usually the page's full width).
pub fn split_bar_by_fill(px: &Pixels, page: Rect, bg: Rgb, run: Rect) -> Vec<Rect> {
    let scan = PxScan::new(px);
    let extent = |y: i32| -> (i32, i32) {
        let mut x0 = -1;
        let mut x1 = -1;
        for x in page.x0..page.x1 {
            if dist(scan.at(x, y), bg) > 48 {
                x0 = x;
                break;
            }
        }
        for x in (page.x0..page.x1).rev() {
            if dist(scan.at(x, y), bg) > 48 {
                x1 = x + 1;
                break;
            }
        }
        if x0 < 0 || x1 <= x0 {
            return (page.x0, page.x1);
        }
        (x0, x1)
    };
    let mid_y = run.y0 + run.h() / 2;
    let (x0, x1) = extent(mid_y);
    let cx = (x0 + 6).min(x1 - 1);
    let mut fill = region_color(
        px,
        Rect::new(x0, run.y0, x1, run.y1.min(run.y0 + 6)),
    );
    let mut out: Vec<Rect> = Vec::new();
    let mut start = run.y0;
    let mut y = run.y0 + 4;
    while y < run.y1 {
        let c = scan.at(cx, y);
        if dist(c, fill) > 40 && y - start >= 12 {
            out.push(Rect::new(x0, start, x1, y));
            start = y;
            fill = c;
        }
        y += 4;
    }
    if run.y1 - start >= 12 {
        out.push(Rect::new(x0, start, x1, run.y1));
    }
    out
}

/// [`region_color`] with the share of the region the dominant colour covers.
pub fn region_color_share(px: &Pixels, r: Rect) -> (Rgb, f64) {
    let r = r.clamp(px.obs().w, px.obs().h);
    if r.area() == 0 {
        return (Rgb::default(), 0.0);
    }
    const COLS: i32 = 16;
    const ROWS: i32 = 8;
    let mut samples: Vec<Rgb> = Vec::with_capacity((COLS * ROWS) as usize);
    for j in 0..ROWS {
        let y = r.y0 + (2 * j + 1) * r.h() / (2 * ROWS);
        for i in 0..COLS {
            let x = r.x0 + (2 * i + 1) * r.w() / (2 * COLS);
            samples.push(px.at(x, y));
        }
    }
    let cs = dominant_of(&samples, 24);
    (cs.color, cs.share)
}

/// One thing written on a bar: a word or a run of words (with its chevron), a
/// logo, or a filled box with a label. `lone` says the label is one segment
/// of ink — a box of its own colour on the bar (a button), whose label is
/// read against the box, not against the bar.
#[derive(Clone, Copy, Debug, Default)]
pub struct BarLabel {
    /// Where the words are read.
    pub rect: Rect,
    /// A filled box of its own colour on the bar: its label is read against the box.
    pub lone: bool,
    /// The box itself (lone only).
    pub box_: Rect,
    /// The box's fill (lone only).
    pub fill: Rgb,
}

/// The labels on one text band of a bar: the ink against the bar's fill.
/// Segments of the text's own height (the median) are words, grouped by gaps
/// of up to one and a half text heights — the text's height sets the gap that
/// separates things, never the band's height: a logo, a field or a button on
/// the same rows is taller than the text and would merge the whole row. A
/// taller segment (a box, an icon, a logo) is a label of its own. Each
/// label's box is the ink's own extent.
pub fn bar_labels(px: &Pixels, band: Rect, fill: Rgb) -> Vec<BarLabel> {
    let sp = px.band_profile(band, fill, 60);
    let segs = px.segments(&sp, 0);
    // A frame column at the band's edge is not a glyph (as in probeBand).
    let margin = 3.max(band.h() / 2);
    let mut clean: Vec<Segment> = Vec::new();
    for sg in segs {
        let w = sg.x1 - sg.x0 + 1;
        let h = sg.y_max - sg.y_min + 1;
        if w <= 8 && h * 10 >= band.h() * 9 && (sg.x0 <= band.x0 + margin || sg.x1 >= band.x1 - margin)
        {
            continue;
        }
        clean.push(sg);
    }
    if clean.is_empty() {
        return Vec::new();
    }
    let mut hs: Vec<i32> = clean.iter().map(|sg| sg.y_max - sg.y_min + 1).collect();
    hs.sort();
    let line_h = 6.max(hs[hs.len() / 2]);
    let split_gap = 6.max(line_h * 3 / 2);
    let keep = |r: Rect| -> bool {
        r.w() >= 6 && r.h() >= 5 && r.w() <= 1000 && r.h() <= 120
    };
    // A taller segment is a label of its own only when it is a filled box of
    // one colour other than the bar's — a button, a field (a logo, an icon or
    // a picture on the bar is not read: nothing written on it is a word).
    let box_ = |sg: &Segment| -> Option<BarLabel> {
        let mut b = BarLabel {
            box_: Rect::new(sg.x0 - 1, sg.y_min, sg.x1 + 2, sg.y_max + 1),
            lone: true,
            ..Default::default()
        };
        if !keep(b.box_) {
            return None;
        }
        let f = filled_box_on_bar(px, b.box_, fill)?;
        b.fill = f;
        b.rect = button_ink_box(px, b.box_, f).pad(3);
        if b.rect.is_empty() {
            return None;
        }
        Some(b)
    };
    let mut out: Vec<BarLabel> = Vec::new();
    let mut group: Vec<Segment> = Vec::new();
    let flush = |group: &mut Vec<Segment>, out: &mut Vec<BarLabel>| {
        if group.is_empty() {
            return;
        }
        let mut r = Rect::new(
            group[0].x0 - 1,
            group[0].y_min,
            group[0].x1 + 2,
            group[0].y_max + 1,
        );
        for sg in &group[1..] {
            r = Rect::new(
                r.x0.min(sg.x0 - 1),
                r.y0.min(sg.y_min),
                r.x1.max(sg.x1 + 2),
                r.y1.max(sg.y_max + 1),
            );
        }
        if keep(r) {
            out.push(BarLabel {
                rect: r,
                ..Default::default()
            });
        }
        group.clear();
    };
    // A tall thing that is no filled box may carry text in some of its rows
    // (a menu opened under a navigation item merges the item with the menu
    // below it): its rows of sparse ink are a line, read on their own.
    let mut split: Vec<Segment> = Vec::new();
    for sg in &clean {
        if sg.y_max - sg.y_min + 1 > 12.max(line_h * 8 / 5) {
            flush(&mut group, &mut out);
            if let Some(b) = box_(sg) {
                out.push(b);
                continue;
            }
            if sg.x1 - sg.x0 + 1 >= 6 * line_h
                && let Some(rows) = sparse_rows(px, sg, fill)
            {
                let sub = Rect::new(sg.x0, rows.0, sg.x1 + 1, rows.1 + 1);
                for s2 in px.segments(&px.band_profile(sub, fill, 60), 0) {
                    if s2.y_max - s2.y_min + 1 <= 12.max(line_h * 8 / 5) {
                        split.push(s2);
                    }
                }
            }
            continue;
        }
        if let Some(last) = group.last()
            && sg.x0 - last.x1 - 1 <= split_gap
        {
            group.push(sg.clone());
            continue;
        }
        flush(&mut group, &mut out);
        group = vec![sg.clone()];
    }
    flush(&mut group, &mut out);
    for sg in &split {
        if let Some(last) = group.last()
            && sg.x0 - last.x1 - 1 <= split_gap
        {
            group.push(sg.clone());
            continue;
        }
        flush(&mut group, &mut out);
        group = vec![sg.clone()];
    }
    flush(&mut group, &mut out);
    out.sort_by(|a, b| a.rect.x0.cmp(&b.rect.x0));
    out
}

/// The line of text inside a tall segment: the longest run of rows whose ink
/// covers at most half of its width (letters on the bar, where a menu's rows
/// are full), kept to the rows that carry most of that ink (the text's own
/// rows, not a fringe of shadow or hover above and below it).
pub fn sparse_rows(px: &Pixels, sg: &Segment, fill: Rgb) -> Option<(i32, i32)> {
    let scan = PxScan::new(px);
    let w = sg.x1 - sg.x0 + 1;
    let mut counts: std::collections::HashMap<i32, i32> = std::collections::HashMap::new();
    let mut rows: Vec<i32> = Vec::new();
    let mut run_last: i32 = -1 << 30;
    for y in sg.y_min..=sg.y_max {
        let mut n = 0;
        for x in sg.x0..=sg.x1 {
            if dist(scan.at(x, y), fill) > 60 {
                n += 1;
            }
        }
        if n > 0 && n * 2 <= w {
            counts.insert(y, n);
            rows.push(y);
        }
    }
    // The longest run of consecutive sparse rows.
    let mut best = (0, -1);
    let mut run = -1;
    rows.push(sg.y_max + 2);
    for y in rows {
        if run >= 0 && y - run_last != 1 {
            if y - run >= 5 && y - run > best.1 - best.0 {
                best = (run, y - 1);
            }
            run = -1;
        }
        run_last = y;
        if run < 0 {
            run = y;
        }
    }
    if best.1 < best.0 {
        return None;
    }
    // The text's rows: those with at least a fifth of the run's most ink,
    // around the densest row, grown by the rows whose ink lies only under (or
    // over) the text's own columns — the top of a capital, a descender — never
    // by a fringe spread over other columns (a shadow, a hover).
    let mut max_n = 0;
    let mut max_y = best.0;
    for y in best.0..=best.1 {
        let c = counts.get(&y).copied().unwrap_or(0);
        if c > max_n {
            max_n = c;
            max_y = y;
        }
    }
    let mut y0 = max_y;
    let mut y1 = max_y;
    while y0 - 1 >= best.0 && counts.get(&(y0 - 1)).copied().unwrap_or(0) * 5 >= max_n {
        y0 -= 1;
    }
    while y1 + 1 <= best.1 && counts.get(&(y1 + 1)).copied().unwrap_or(0) * 5 >= max_n {
        y1 += 1;
    }
    let mut core = vec![false; w as usize];
    for y in y0..=y1 {
        for x in sg.x0..=sg.x1 {
            if dist(scan.at(x, y), fill) > 60 {
                core[(x - sg.x0) as usize] = true;
            }
        }
    }
    let under_text = |y: i32| -> bool {
        let mut any = false;
        for x in sg.x0..=sg.x1 {
            if dist(scan.at(x, y), fill) > 60 {
                if !core[(x - sg.x0) as usize] {
                    return false;
                }
                any = true;
            }
        }
        any
    };
    let mut k = 0;
    while k < 4 && y0 - 1 >= sg.y_min && under_text(y0 - 1) {
        y0 -= 1;
        k += 1;
    }
    let mut k = 0;
    while k < 4 && y1 + 1 <= sg.y_max && under_text(y1 + 1) {
        y1 += 1;
        k += 1;
    }
    if y1 - y0 >= 4 {
        Some((y0, y1))
    } else {
        None
    }
}

/// Whether a box on a bar is a filled rectangle of one colour other than the
/// bar's fill (a button, a field): its dominant colour covers most of it and
/// its corners are that colour. A logo or a picture has the bar's colour at
/// its corners.
pub fn filled_box_on_bar(px: &Pixels, box_: Rect, fill: Rgb) -> Option<Rgb> {
    let inner = box_.pad(1);
    if inner.w() < 4 || inner.h() < 4 {
        return None;
    }
    let (f, share) = region_color_share(px, inner);
    if share < 0.5 || dist(f, fill) < 60 {
        return None;
    }
    let same = |c: Rgb| -> bool { dist(c, f) <= 40 };
    // The corners are looked at a little inside the box: a button's corners
    // are rounded, and the round is the bar's colour.
    let inset = 2.max(inner.w().min(inner.h()) / 8);
    let scan = PxScan::new(px);
    for q in [
        (inner.x0 + inset, inner.y0 + inset),
        (inner.x1 - 1 - inset, inner.y0 + inset),
        (inner.x0 + inset, inner.y1 - 1 - inset),
        (inner.x1 - 1 - inset, inner.y1 - 1 - inset),
    ] {
        if !same(scan.at(q.0, q.1)) {
            return None;
        }
    }
    Some(f)
}

/// Reads the text of one coloured bar of the page and adds the page elements
/// found on it: a link per word read (a navigation item is a link), a button
/// for a filled box of its own colour with a centred label, and the row of
/// text as a text block.
#[allow(clippy::too_many_arguments)]
pub(crate) fn probe_bar(
    ctx: &Ctx,
    obs: &Observation,
    px: &Pixels,
    page: Rect,
    bar: Rect,
    bg: Rgb,
    vocab: &Vocab,
    out: &mut Vec<Evidence>,
) {
    let _ = (obs, page);
    let (fill, share) = region_color_share(px, bar);
    if share < 0.5 || dist(fill, bg) < 48 {
        return; // not one colour: an image or a photo, not a bar with text on it
    }
    let bands = crate::apps::browserui::page_text_bands(px, bar, fill);
    let deadline = Instant::now() + BAR_TEXT_BUDGET;
    let mut read = 0;
    for band in bands {
        if ctx.is_done() {
            return;
        }
        if band.h() < 6 || read >= 6 || Instant::now() > deadline {
            continue;
        }
        let labels = bar_labels(px, band, fill);
        if labels.is_empty() {
            continue;
        }
        read += 1;
        let mut row_texts: Vec<String> = Vec::new();
        let mut row = Rect::default();
        for l in &labels {
            let rd = read_line(px, l.rect, Some(vocab));
            let txt = rd.text.trim().to_string();
            if txt.is_empty() {
                continue;
            }
            row_texts.push(txt.clone());
            row = union_rect(row, l.rect);
            for w in &rd.words {
                let r = word_rect(w);
                if r.area() == 0 {
                    continue;
                }
                let raw: String = w.iter().map(|it| it.s.best).collect();
                bar_word(px, bar, fill, l, r, &raw, &txt, vocab, out);
            }
        }
        if !row.is_empty() && !row_texts.is_empty() {
            let row_text = row_texts.join(" ");
            out.push(Evidence {
                concept_id: "web.page.text-block".to_string(),
                prober_id: PAGE_TEXT_PROBER_ID.to_string(),
                conf: 0.62,
                rect: row,
                at: chrono::Utc::now(),
                details: [
                    ("text".to_string(), json!(row_text)),
                    ("line".to_string(), json!(row_text)),
                    (
                        "bar".to_string(),
                        json!([fill.r as i32, fill.g as i32, fill.b as i32]),
                    ),
                    ("contentRect".to_string(), rect_details(row)),
                    (
                        "note".to_string(),
                        json!("a row of text on a coloured bar of the page"),
                    ),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            });
        }
    }
}

/// Adds the page element a word read on a bar is: a button when the word sits
/// on a filled box of its own colour (centred in it, when the box was the one
/// thing the band showed), a link otherwise.
#[allow(clippy::too_many_arguments)]
fn bar_word(
    px: &Pixels,
    bar: Rect,
    fill: Rgb,
    l: &BarLabel,
    r: Rect,
    raw: &str,
    line: &str,
    vocab: &Vocab,
    out: &mut Vec<Evidence>,
) {
    let word: String = raw
        .trim_matches(|c: char| "()[]{}<>.,;:!?'\"".contains(c))
        .to_string();
    if word.chars().count() < 3 {
        return;
    }
    let mut box_ = Rect::default();
    let mut bfill = Rgb::default();
    let mut ok = false;
    if l.lone {
        // The label of a box is read against the box, and it is a button's
        // only when it sits centred in the box: a field's placeholder is
        // neither a button nor a link.
        box_ = l.box_;
        bfill = l.fill;
        ok = l.rect.contains_rect(&r.pad(-2)) && centred_label(r, l.box_);
        if !ok {
            return;
        }
    } else if let Some(f) = button_around(px, r, fill, bar) {
        box_ = f.0;
        bfill = f.1;
        ok = true;
    }
    if ok {
        let cc = nearest_color_family(bfill);
        let mut label = read_button_label(px, box_, bfill, vocab);
        if label.is_empty() {
            label = raw.to_string();
        }
        out.push(Evidence {
            concept_id: "web.page.button".to_string(),
            prober_id: PAGE_TEXT_PROBER_ID.to_string(),
            conf: 0.84,
            rect: box_,
            at: chrono::Utc::now(),
            details: [
                ("text".to_string(), json!(label)),
                ("word".to_string(), json!(label)),
                ("line".to_string(), json!(line)),
                ("row".to_string(), json!(line)),
                ("color".to_string(), json!(cc)),
                (
                    "fill".to_string(),
                    json!([bfill.r as i32, bfill.g as i32, bfill.b as i32]),
                ),
                (
                    "bar".to_string(),
                    json!([fill.r as i32, fill.g as i32, fill.b as i32]),
                ),
                ("contentRect".to_string(), rect_details(box_)),
                (
                    "note".to_string(),
                    json!("a button on a coloured bar of the page (a filled box with a label)"),
                ),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        });
        return;
    }
    let rect = r.pad(3).clamp(px.obs().w, px.obs().h);
    out.push(Evidence {
        concept_id: "web.page.link".to_string(),
        prober_id: PAGE_TEXT_PROBER_ID.to_string(),
        conf: 0.8,
        rect,
        at: chrono::Utc::now(),
        details: [
            ("text".to_string(), json!(raw)),
            ("word".to_string(), json!(word)),
            ("line".to_string(), json!(line)),
            ("row".to_string(), json!(line)),
            (
                "bar".to_string(),
                json!([fill.r as i32, fill.g as i32, fill.b as i32]),
            ),
            ("contentRect".to_string(), rect_details(r)),
            (
                "note".to_string(),
                json!("a word written on a coloured bar of the page (a navigation item)"),
            ),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    });
}

/// Whether a word lies near the middle of a box (a button's label is centred;
/// a field's placeholder or a title is not).
pub fn centred_label(word: Rect, box_: Rect) -> bool {
    if box_.w() <= 0 {
        return false;
    }
    let (wx, _) = word.center();
    let (bx, _) = box_.center();
    abs64(wx - bx) <= box_.w() / 5
}

// ---- Tests (Go: pagebar_test.go) ---------------------------------------------

#[cfg(test)]
mod pagebar_tests {
    use super::*;
    use crate::test_support::{nav_bar_page, new_test_space, probe};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::time::Duration;

    /// The page's text is read against the background it is written on: the
    /// white items of a dark navigation bar (any colour, not only link blue on
    /// paper) are links of the page with their labels, the white button on the
    /// bar is a page button, and the page's own bands do not read the bar as
    /// garbage.
    ///
    /// Go: `TestNavBarWhiteTextOnDarkBarIsRead`.
    #[test]
    fn nav_bar_white_text_on_dark_bar_is_read() {
        let Some((img, boxes)) = nav_bar_page() else {
            eprintln!("no bold sans font on this machine: skipping the navigation-bar test");
            return;
        };
        let s = new_test_space();
        let obs = s.new_observation(Some(Arc::new(img)), "", Point::default(), false, Duration::ZERO);
        let evs = probe(
            &PageTextProber,
            &obs,
            Scope {
                space: Some(s.clone()),
                rect: Rect::new(0, 109, 1920, 1080),
                concept_id: String::new(),
                anchor: None,
            },
        );
        // (sorted by key: Go iterates the map at random for the fuzzy match)
        let mut links: BTreeMap<String, Evidence> = BTreeMap::new();
        let mut donate: Option<Evidence> = None;
        for e in &evs {
            if e.concept_id == "web.page.link" {
                links.insert(reader_norm(&e.detail_string("word")), e.clone());
            }
            if e.concept_id == "web.page.button"
                && e.detail_string("text").to_lowercase().contains("donate")
            {
                donate = Some(e.clone());
            }
        }
        // A word read with a letter or two wrong is still the item ("deveiopem"
        // for "developers"): the bar is what is tested, not the letter reader.
        let find = |w: &str| -> Option<Evidence> {
            if let Some(e) = links.get(w) {
                return Some(e.clone());
            }
            for (k, e) in &links {
                if k.len() >= 4
                    && (k.len() as i32 - w.len() as i32).abs() <= 2
                    && edit_distance(k, w) <= std::cmp::min(3, (w.len() / 3) as i32)
                {
                    return Some(e.clone());
                }
            }
            None
        };
        for w in ["about", "get", "freebsd", "documentation", "community", "developers", "support"] {
            let Some(e) = find(w) else {
                let read: Vec<String> = links.iter().map(|(k, e)| format!("{k:?} at {:?}", e.rect)).collect();
                panic!("the navigation item {w:?} was not read off the dark bar (links read: {read:?})");
            };
            let Some(want) = boxes.get(w).copied() else {
                continue;
            };
            let (cx, cy) = e.rect.center();
            assert!(
                want.pad(4).contains_point(cx, cy),
                "{w:?} link at {:?}, its centre is not on the painted word {want:?}",
                e.rect
            );
            assert!(!e.detail_string("line").is_empty(), "{w:?} link carries no line text");
        }
        let Some(donate) = donate else {
            panic!("the white Donate button on the bar was not found");
        };
        let (dcx, dcy) = donate.rect.center();
        assert!(
            (1540..=1634).contains(&dcx) && (128..=172).contains(&dcy),
            "Donate button at {:?}, want the white box {{1540 128 1634 172}}",
            donate.rect
        );
        // A field's placeholder is not a button (its label is not centred in the box).
        if let Some(search) = links.get("search") {
            panic!("the search field's placeholder became a link: {:?}", search.rect);
        }
        // The page's own bands skip the bar: what is read inside it is the bar's
        // text, never the bar's gaps.
        for e in &evs {
            if e.concept_id != "web.page.text-block" || e.rect.y0 >= 185 {
                continue;
            }
            assert!(
                reader_norm(&e.detail_string("text")).contains("about"),
                "a text block of the bar reads {:?}, want the bar's words",
                e.detail_string("text")
            );
        }
        // The text on the paper below is still read.
        let paper = evs.iter().any(|e| {
            e.concept_id == "web.page.text-block" && reader_norm(&e.detail_string("text")).contains("serve")
        });
        assert!(paper, "the page's own text below the bar is no longer read");
    }

    /// "click on About" on the page shown resolves to a page link selected by
    /// the word, and the link read off the dark bar is the instance the word
    /// picks.
    ///
    /// Go: `TestClickOnNavBarItemPicksTheBarLink`.
    #[test]
    fn click_on_nav_bar_item_picks_the_bar_link() {
        let Some((img, _boxes)) = nav_bar_page() else {
            eprintln!("no bold sans font on this machine: skipping the navigation-bar click test");
            return;
        };
        let s = new_test_space();
        let obs = s.new_observation(Some(Arc::new(img)), "", Point::default(), false, Duration::ZERO);
        obs.add(Evidence {
            concept_id: "web.page".into(),
            prober_id: "pixel.browser".into(),
            conf: 0.75,
            rect: Rect::new(0, 109, 1920, 1080),
            ..Default::default()
        });
        for e in probe(
            &PageTextProber,
            &obs,
            Scope {
                space: Some(s.clone()),
                rect: Rect::new(0, 109, 1920, 1080),
                concept_id: String::new(),
                anchor: None,
            },
        ) {
            obs.add(e);
        }
        let g = s.graph();
        let res = resolve_local_ctx(
            g,
            "click on About",
            &ResolveContext {
                site: "freebsd.org".to_string(),
                on_screen: Some(Arc::new(|id: &str| id == "web.page" || id == "desktop.web-browser")),
                ..Default::default()
            },
        )
        .unwrap_or_else(|| panic!("click on About -> nothing, want act.click on web.page.link"));
        assert!(
            res.act_on == "web.page.link" && res.action_id == "act.click",
            "click on About -> {res:?}, want act.click on web.page.link"
        );
        let sel = res.params.get("select").and_then(|v| v.as_str()).unwrap_or("");
        assert_eq!(sel.trim(), "about", "select = {sel:?}, want about");
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        r.ep = Some(Episode {
            target: Some(Box::new(res)),
            ..Default::default()
        });
        let mut about: Option<Arc<Instance>> = None;
        for inst in s.new_evaluator(&obs).evaluate(&Ctx::background(), "web.page.link", 64) {
            if !inst.identified {
                continue;
            }
            if r.instance_text_match(&inst) > 0 {
                about = Some(inst);
            }
        }
        let Some(about) = about else {
            panic!("no link instance on the page matches the selector 'about'");
        };
        let (cx, cy) = about.rect.center();
        assert!(
            (460..=520).contains(&cx) && (140..=165).contains(&cy),
            "the 'about' link is at {:?}, want the About item of the bar",
            about.rect
        );
    }
}
