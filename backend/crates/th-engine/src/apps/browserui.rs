//! Port of `backend/internal/execution-engine/concept-space/v1/browserui.go`.
//!
//! ---- The browser's own interface and the page it shows -------------------------
//!
//! A browser window is read from its pixels the way the concept space describes
//! it: under the window's title bar sits the tab strip (tabs, and the new-tab
//! button at its right end), under that the toolbar with the address bar — the
//! wide field whose text is the address of the page shown — and below that the
//! page itself. The address bar's text is the site shown: the current context a
//! request about the page belongs to ("download latest stable kernel" while
//! kernel.org is open is about the files listed on that page).

use crate::*;
use crate::apps::pagebar::PxScan;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

/// The id of the browser chrome prober.
pub const BROWSER_CHROME_PROBER_ID: &str = "pixel.browser";
/// The id of the page text prober.
pub const PAGE_TEXT_PROBER_ID: &str = "pixel.page-text";

/// Reads a browser window's chrome from its pixels.
pub struct BrowserChromeProber;

impl Prober for BrowserChromeProber {
    fn id(&self) -> &str {
        BROWSER_CHROME_PROBER_ID
    }
    fn kind(&self) -> &str {
        "pixel"
    }
    fn desc(&self) -> &str {
        "Reads a browser window's chrome from its pixels: the tab strip and its new-tab button, the address bar (with the site it shows) and the page below."
    }
    fn needs(&self) -> Vec<String> {
        Vec::new()
    }
    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let Some(s) = scope.space.as_ref() else {
            return Ok(Vec::new());
        };
        if ctx.is_done() {
            return Ok(Vec::new());
        }
        let g = s.graph();
        // The layer model is the true stacking order: what lies under another
        // window's text is not this window's chrome.
        let lm = obs.layers();
        let mut out: Vec<Evidence> = Vec::new();
        for w in x11_windows_of(obs) {
            if ctx.is_done() {
                return Ok(out);
            }
            if !w.app() || w.minimized || w.width < 400 || w.height < 240 {
                continue;
            }
            let name = program_named_by(g, &w);
            if name.is_empty() || !g.is_a(&name, "desktop.web-browser") {
                continue;
            }
            let wr = w.rect().clamp(obs.w, obs.h);
            if wr.area() == 0 {
                continue;
            }
            // Only the text this window itself shows is the window's chrome: a
            // line that runs out of the window (another window's row, merged by
            // the letter reader across the screen) or that lies under a window
            // in front of this one is not this browser's.
            let mut z = 0;
            let mut has_z = false;
            if let Some(wl) = lm.find_window(w.id) {
                z = wl.z;
                has_z = true;
            }
            let own = |r: Rect| -> bool {
                if r.is_empty() || !wr.contains_rect(&r) {
                    return false;
                }
                if has_z && !lm.covering(r, z).is_empty() {
                    return false;
                }
                true
            };
            out.extend(read_window(ctx, s, obs, px, wr, &own));
        }
        Ok(out)
    }
}

/// Splits the text lines in the top of a browser window into the rows a person
/// sees: the window title (a centered line alone in its title bar), the tab
/// strip (the row of tab labels — at the very top of the window when the
/// browser draws its own decorations, as Chromium does) and the small marks
/// among them (the new-tab "+", a tab's close "x"). Returns the bottom of the
/// title bar, the tab labels (left to right) and the small marks. Only lines
/// that are the window's own (`own`) are read.
pub fn browser_chrome_rows(
    labels: &[Arc<Evidence>],
    headers: &[Arc<Evidence>],
    wr: Rect,
    own: Option<&dyn Fn(Rect) -> bool>,
    read_text: Option<&dyn Fn(Rect) -> String>,
) -> (i32, Vec<Arc<Evidence>>, Vec<Arc<Evidence>>, Rect) {
    if wr.w() < 200 {
        return (wr.y0 + 30, Vec::new(), Vec::new(), Rect::default());
    }
    let mine = |r: Rect| -> bool {
        if r.is_empty() || !wr.contains_rect(&r) {
            return false;
        }
        if let Some(own) = own
            && !own(r)
        {
            return false;
        }
        true
    };
    // The window's own title bar (what a window manager draws above the
    // page): its header band. A browser under a window manager's title bar
    // (Firefox) has that band and the tab strip under it; one that draws its
    // own tabs at the top of the window (Chromium, with client-side
    // decorations) has its tab strip inside the band.
    let mut hdr: Vec<Rect> = Vec::new();
    for h in headers {
        let hr = h.rect;
        if hr.y0 < wr.y0 - 8
            || hr.y0 > wr.y0 + 12
            || hr.w() < wr.w() * 3 / 4
            || hr.h() > 46
            || hr.y1 <= wr.y0
        {
            continue;
        }
        hdr.push(hr);
    }
    let mut header_bottom = 0;
    for hr in &hdr {
        header_bottom = header_bottom.max(hr.y1);
    }
    let in_header = |r: Rect| -> bool {
        let (cx, cy) = r.center();
        hdr.iter().any(|hr| hr.pad(2).contains_point(cx, cy))
    };
    // The window's own icon at the left end of its title bar is a small
    // picture the text prober may read as a box: it is no tab label and no
    // left mate of the title.
    let window_icon = |r: Rect| -> bool { in_header(r) && r.x0 <= wr.x0 + 48 && r.w() <= 64 };
    // The window title: a line centered in the top of the window (the title
    // bar is about 28 px high; a tab label is left-aligned, not centered).
    // A browser that draws its own tab strip at the top of the window has a
    // row of tab labels there: one of them may sit near the middle of the
    // window when several tabs are open, but a title is alone in its row (bar
    // the window's own small button glyphs).
    // leftMates counts the labels of the same row that lie to the left of r:
    // a window title is the first thing on its title bar (its icon is a small
    // mark), while a tab that happens to sit near the middle of a window has
    // tabs to its left.
    let left_mates = |r: Rect| -> i32 {
        let mut n = 0;
        for l in labels {
            let o = l.rect;
            if !mine(o) || o.h() < 6 || o.w() < 8 {
                continue;
            }
            if o.w() <= 30 && o.h() <= 28 {
                continue; // a mark (a window button's glyph, a tab's close x)
            }
            if window_icon(o) {
                continue; // the title bar's own picture, not a tab beside the title
            }
            if o.y1 <= r.y0 || o.y0 >= r.y1 {
                continue;
            }
            // The pieces of one line (a label read twice, a box inside it, a
            // whole row merged into one label) are that line, not labels
            // beside it.
            if o.contains_rect(&r) || o.overlaps(&r) {
                continue;
            }
            if o.x0 < r.x0 {
                n += 1;
            }
        }
        n
    };
    let mut title_bottom = 0;
    let mut title = Rect::default();
    let center_x = wr.x0 + wr.w() / 2;
    for l in labels {
        let r = l.rect;
        if !mine(r) {
            continue;
        }
        let (cx, _) = r.center();
        if r.y0 > wr.y0 + 24 || r.h() > 36 || r.w() > wr.w() * 2 / 3 {
            continue;
        }
        if abs64(cx - center_x) > wr.w() / 5 {
            continue;
        }
        if left_mates(r) > 0 {
            continue; // a row of tab labels, not a title
        }
        if title.is_empty() || r.y0 < title.y0 || (r.y0 == title.y0 && r.w() > title.w()) {
            title = r;
        }
    }
    if !title.is_empty() {
        title_bottom = title.y1 + 4;
    }
    // Else a thin window header band (the window manager's title bar).
    if title_bottom == 0 && header_bottom > wr.y0 {
        title_bottom = header_bottom;
    }
    if title_bottom == 0 {
        title_bottom = wr.y0 + 30.min(14.max(wr.h() / 12));
    }
    // The tab strip: the row of labels at the top of the window (under any
    // title bar) with the most labels on it — a tab's title, its close mark,
    // the new-tab button. The toolbar row below it holds the address bar's
    // own text and the navigation buttons, and is not the tab strip.
    let mut tab_top = wr.y0;
    if !title.is_empty() {
        tab_top = title.y1 + 2;
    }
    struct RowCluster {
        cy: i32,
        items: Vec<Arc<Evidence>>,
    }
    let mut clusters: Vec<RowCluster> = Vec::new();
    for l in labels {
        let r = l.rect;
        if !mine(r) || r.y0 < tab_top || r.y0 > wr.y0 + 80 || r.h() < 6 || r.w() < 8 {
            continue;
        }
        if !title.is_empty() && (title.contains_rect(&r) || r.iou(&title) >= 0.4) {
            continue;
        }
        let (_, cy) = r.center();
        let mut placed = false;
        for c in clusters.iter_mut() {
            if abs64(cy - c.cy) <= 10 {
                c.items.push(l.clone());
                placed = true;
                break;
            }
        }
        if !placed {
            clusters.push(RowCluster {
                cy,
                items: vec![l.clone()],
            });
        }
    }
    // The tab strip is the topmost row of labels under the title bar: a row
    // of tab titles (each with its close mark, and the new-tab "+" at its
    // end). A row with more labels further down is the toolbar (navigation
    // buttons, the address bar's text, the menu) — in a maximized window the
    // toolbar holds more labels than the tabs and must not be taken for the
    // strip.
    let mut best: i32 = -1;
    clusters.sort_by(|a, b| a.cy.cmp(&b.cy));
    for (i, c) in clusters.iter().enumerate() {
        if c.items.len() >= 2 {
            best = i as i32;
            break;
        }
    }
    // Under a window manager's title bar the topmost row of labels is the
    // title bar's own (its icon, the window title, the window's buttons): the
    // tab strip is the row below the header band. Only when every label of
    // that row lies in the header band and a lower row carries labels is the
    // lower row the strip (a browser that draws its own tabs at the top has
    // them inside the band and keeps its row).
    if best >= 0 && in_header(clusters[best as usize].items[0].rect) {
        let all_in = clusters[best as usize]
            .items
            .iter()
            .all(|it| in_header(it.rect));
        // The band is a title bar when it holds a centered title (or nothing
        // but the window's buttons). A browser that draws its own tabs at the
        // very top of the window (Chromium) has them inside that band too: the
        // row of tab titles — the new-tab "+" among them, or several labels
        // spread from the left with no centered title — is the strip itself
        // and keeps its place, even when the toolbar under it carries several
        // labels of its own.
        let mut strip_in_band = false;
        if all_in {
            let mut bigs = 0;
            let mut titled = false;
            let mut plus = false;
            for it in &clusters[best as usize].items {
                let r = it.rect;
                if r.w() <= 30 && r.h() <= 28 {
                    if let Some(rt) = read_text
                        && rt(r).contains('+')
                    {
                        plus = true;
                    }
                    continue;
                }
                bigs += 1;
                let (cx, _) = r.center();
                if abs64(cx - center_x) <= wr.w() / 5 && left_mates(r) == 0 {
                    titled = true;
                }
            }
            strip_in_band = plus || (bigs >= 2 && !titled);
        }
        if all_in && !strip_in_band {
            for i in (best as usize + 1)..clusters.len() {
                if clusters[i].items.len() >= 2 && !in_header(clusters[i].items[0].rect) {
                    best = i as i32;
                    break;
                }
            }
        }
    }
    if best < 0 && !clusters.is_empty() {
        best = 0;
    }
    let cands: Vec<Arc<Evidence>> = if best >= 0 {
        clusters[best as usize].items.clone()
    } else {
        Vec::new()
    };
    // Small marks (a tab's close "x", the new-tab "+", the tab-search button)
    // are not tabs.
    let mut big: Vec<Arc<Evidence>> = Vec::new();
    let mut marks: Vec<Arc<Evidence>> = Vec::new();
    for l in &cands {
        let r = l.rect;
        if r.w() <= 30 && r.h() <= 28 {
            marks.push(l.clone());
            continue;
        }
        // A wider reading that is still only marks (a tab's close "x" with the
        // new-tab "+" or a tab's edge between them) is the strip's buttons,
        // not a tab: a tab has a title, and a title has letters.
        if let Some(rt) = read_text {
            let txt = rt(r);
            if !txt.is_empty() && !has_letters(&txt) {
                marks.push(l.clone());
                continue;
            }
        }
        big.push(l.clone());
    }
    // A label that contains other labels is the whole tab row merged into one
    // line, not a tab of its own.
    let mut kept: Vec<Arc<Evidence>> = Vec::new();
    for a in &big {
        let mut container = false;
        for b in &big {
            if Arc::ptr_eq(a, b) {
                continue;
            }
            // A couple of pixels of slack: a line read whole may be a pixel
            // shorter than the label it swallowed ("Wikipedia, the free
            // encyclopedia" ending one row above "Example Domain").
            if a.rect.pad(2).contains_rect(&b.rect) && b.rect.area() * 2 <= a.rect.area() {
                container = true;
                break;
            }
        }
        if !container {
            kept.push(a.clone());
        }
    }
    // Labels that overlap one another are one tab (the reader may split a
    // tab's label in two): keep the widest of each overlapping cluster.
    let mut used = vec![false; kept.len()];
    let mut tabs: Vec<Arc<Evidence>> = Vec::new();
    for i in 0..kept.len() {
        if used[i] {
            continue;
        }
        used[i] = true;
        let mut best_tab = kept[i].clone();
        for j in (i + 1)..kept.len() {
            if used[j] {
                continue;
            }
            let b = &kept[j];
            let a = &kept[i];
            if a.rect.overlaps(&b.rect)
                && (a.rect.iou(&b.rect) > 0.05
                    || a.rect.contains_rect(&b.rect)
                    || b.rect.contains_rect(&a.rect))
            {
                used[j] = true;
                // The better reading wins (a line merged from a close mark and
                // the next tab's title reads as marks); of equal readings the
                // wider box is the tab.
                let bt = text_quality(&b.detail_string("text"));
                let best_t = text_quality(&best_tab.detail_string("text"));
                if bt > best_t || (bt == best_t && b.rect.w() > best_tab.rect.w()) {
                    best_tab = b.clone();
                }
            }
        }
        tabs.push(best_tab);
    }
    tabs.sort_by(|a, b| a.rect.x0.cmp(&b.rect.x0));
    // A tab's title read in two pieces ("Search - Wikipedia" split at its
    // words) is one tab: the pieces sit a few pixels apart in the same row,
    // while one tab is separated from the next by its close mark and the next
    // tab's favicon.
    tabs = merge_close_labels(&tabs, 18);
    // The new-tab "+" ends the strip: what lies to its right in the tab row
    // is the window's own controls (minimize, maximize, close), not a tab.
    let mut new_tab = Rect::default();
    if let Some(rt) = read_text {
        for l in &marks {
            // Only a small mark is the new-tab button: a wide letterless
            // reading (the strip's marks read as one line) merely contains a
            // "+" among its marks.
            if l.rect.w() > 30 || l.rect.h() > 28 {
                continue;
            }
            if rt(l.rect).contains('+') && (new_tab.is_empty() || l.rect.x0 < new_tab.x0) {
                new_tab = l.rect;
            }
        }
    }
    if !new_tab.is_empty() {
        tabs.retain(|t| t.rect.x0 < new_tab.x0);
    }
    (title_bottom, tabs, marks, new_tab)
}

/// Joins labels of one row that sit closer together than `gap` pixels (the
/// reader split one line in two): a tab's title in two pieces.
pub fn merge_close_labels(labels: &[Arc<Evidence>], gap: i32) -> Vec<Arc<Evidence>> {
    if labels.len() < 2 {
        return labels.to_vec();
    }
    let mut out: Vec<Arc<Evidence>> = vec![labels[0].clone()];
    for l in &labels[1..] {
        let last = out[out.len() - 1].clone();
        let overlap_y = l.rect.y0 < last.rect.y1 && l.rect.y1 > last.rect.y0;
        if overlap_y && l.rect.x0 - last.rect.x1 <= gap && l.rect.x0 >= last.rect.x0 {
            let merged = Rect::new(
                last.rect.x0,
                last.rect.y0.min(l.rect.y0),
                last.rect.x1.max(l.rect.x1),
                last.rect.y1.max(l.rect.y1),
            );
            let mut e = (*last).clone();
            e.rect = merged;
            if let Some(slot) = out.last_mut() {
                *slot = Arc::new(e);
            }
            continue;
        }
        out.push(l.clone());
    }
    out
}

impl Runner {
    /// Finds a spot in a browser window that gives it the keyboard focus
    /// without changing what it shows: the empty piece of the tab strip just
    /// right of the new-tab "+". A click on a tab label switches to that tab,
    /// and a click on the page may follow a link; the strip itself does
    /// nothing but focus (and drag) the window.
    pub fn browser_focus_spot(&self, ctx: &Ctx, wr: Rect) -> (i32, i32, bool) {
        if wr.is_empty() {
            return (0, 0, false);
        }
        let Some(obs) = self.action_observation() else {
            return (0, 0, false);
        };
        let _ = self
            .s
            .ensure_evidence(ctx, &obs, "browser.tab-new-button", 0);
        for e in obs.evidence("browser.tab-new-button") {
            let (cx, cy) = e.rect.center();
            if !wr.contains_point(cx, cy) {
                continue;
            }
            let mut x = e.rect.x1 + 20;
            if x > wr.x1 - 120 {
                x = e.rect.x1 + 6;
            }
            if x < wr.x1 - 40 {
                return (x, cy, true);
            }
        }
        (0, 0, false)
    }
}

/// Reports whether a browser window differs between two frames: its chrome
/// (the tab strip and the toolbar — a tab added or closed, another page's
/// address) or the page below it (another page shown, the page redrawn). A
/// site loaded is confirmed by the site in the address bar instead.
pub fn browser_changed(obs: &Observation, ref_: Option<&Observation>, r: Rect) -> (bool, String) {
    let Some(ref_) = ref_ else {
        return (false, String::new());
    };
    if ref_.w != obs.w || ref_.h != obs.h || r.area() == 0 {
        return (false, String::new());
    }
    let r = r.clamp(obs.w, obs.h);
    let chrome = Rect::new(r.x0, r.y0, r.x1, r.y0 + 100.min(50.max(r.h() / 6))).clamp(obs.w, obs.h);
    let f = changed_fraction(obs, Some(ref_), chrome, 2);
    if f >= 0.02 {
        return (
            true,
            format!(
                "the browser's tabs and toolbar changed ({:.1}% of the chrome's pixels)",
                f * 100.0
            ),
        );
    }
    let page = Rect::new(r.x0, chrome.y1, r.x1, r.y1).clamp(obs.w, obs.h);
    if page.h() >= 40 {
        let f = changed_fraction(obs, Some(ref_), page, 3);
        if f >= 0.008 {
            return (
                true,
                format!("the page changed ({:.1}% of its pixels)", f * 100.0),
            );
        }
        let before = text_ink(ref_, r);
        let after = text_ink(obs, r);
        if abs64((before * 1000.0) as i32 - (after * 1000.0) as i32) >= 10 {
            return (
                true,
                format!(
                    "the page's text changed ({:.2}% ink before, {:.2}% after)",
                    before * 100.0,
                    after * 100.0
                ),
            );
        }
    }
    (false, String::new())
}

/// Reads one browser window's chrome: tabs, new-tab button, address bar (and
/// the site it shows) and the page area below them.
pub(crate) fn read_window(
    ctx: &Ctx,
    s: &Arc<Space>,
    obs: &Observation,
    px: &Pixels,
    wr: Rect,
    own: &dyn Fn(Rect) -> bool,
) -> Vec<Evidence> {
    let mut out: Vec<Evidence> = Vec::new();
    let mine = |r: Rect| -> bool {
        if r.is_empty() || !wr.contains_rect(&r) {
            return false;
        }
        if !own(r) {
            return false;
        }
        true
    };
    // The text lines in the top of the window: the title bar's own title,
    // the tab strip under it, then the toolbar (the address bar).
    let _ = s.ensure_evidence(ctx, px.obs(), "desktop.window-header", 0);
    let _ = s.ensure_evidence(ctx, px.obs(), "desktop.label", 0);
    let vocab = s.words();
    let read_text = |r: Rect| -> String {
        read_line(px, r.pad(2), Some(&vocab))
            .text
            .trim()
            .to_string()
    };
    let mut labels: Vec<Arc<Evidence>> = obs.evidence("desktop.label");
    let headers: Vec<Arc<Evidence>> = obs.evidence("desktop.window-header");
    let (mut title_bottom, mut tab_labels, _, mut new_tab_mark) =
        browser_chrome_rows(&labels, &headers, wr, Some(own), Some(&read_text));
    if title_bottom - wr.y0 >= 12 {
        // The text prober reads a band against one background colour and cuts
        // its labels at gaps of two line heights: a tinted (gradient) tab
        // strip with a lighter active tab on it defeats that, and a strip of
        // many narrow tabs (Firefox closes the gap between two tab titles to
        // well under two line heights) is read as one line — the strip's
        // labels are read on their own colours as well (chromeBandLabels) and
        // the strip is sorted again. The band is the strip's own row: the
        // rows the tab labels were found on, else the window's top band (a
        // browser that draws its tabs there, under no title bar of its own).
        let mut sy0 = 0;
        let mut sy1 = 0;
        for l in &tab_labels {
            if sy0 == 0 || l.rect.y0 < sy0 {
                sy0 = l.rect.y0;
            }
            if l.rect.y1 > sy1 {
                sy1 = l.rect.y1;
            }
        }
        if sy0 > 0 && sy1 > sy0 {
            sy0 = wr.y0.max(sy0 - 4);
            sy1 = wr.y1.min(sy1 + 4);
        } else {
            sy0 = wr.y0 + 3;
            sy1 = title_bottom - 1;
        }
        let band = Rect::new(wr.x0, sy0, wr.x1, sy1);
        for r in chrome_band_labels(px, band, wr.x0 + 36, wr.x1 - 110) {
            let mut r = r;
            if r.h() > 15 {
                // Taller than a line of text: the tab's shaded top rows came
                // with it (a single wide tab at the window's left) and the
                // letter reader reads the edge as marks. Only the text rows
                // are kept: rows whose ink covers part of the width (glyphs),
                // not a solid edge row.
                let t = text_rows(px, r);
                if t.h() >= 8 && t.h() < r.h() {
                    r = t;
                }
            }
            let txt = read_text(r);
            if let Some(idx) = label_read(&labels, r) {
                // The text prober read this label already: its reading is kept
                // when it is the better one (a tab's title read against its
                // own fill is often cleaner than against the strip's tint —
                // the active tab's white face next to the previous tab's
                // close mark read as one garbled line).
                let l = &labels[idx];
                if text_quality(&l.detail_string("text")) >= text_quality(&txt) {
                    continue;
                }
                let mut e = (**l).clone();
                e.rect = r;
                e.details.insert("text".to_string(), json!(txt));
                e.details.insert("contentRect".to_string(), rect_details(r));
                labels[idx] = Arc::new(e);
                continue;
            }
            labels.push(Arc::new(Evidence {
                concept_id: "desktop.label".to_string(),
                prober_id: "pixel.text".to_string(),
                conf: 0.7,
                rect: r,
                at: chrono::Utc::now(),
                details: [
                    ("text".to_string(), json!(txt)),
                    ("contentRect".to_string(), rect_details(r)),
                    (
                        "note".to_string(),
                        json!("read against the strip's own colour"),
                    ),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            }));
        }
        let (tb, tl, _, nm) =
            browser_chrome_rows(&labels, &headers, wr, Some(own), Some(&read_text));
        title_bottom = tb;
        tab_labels = tl;
        new_tab_mark = nm;
    }
    let mut tab_rects: Vec<Rect> = Vec::new();
    let mut tabs: Vec<Evidence> = Vec::new();
    for l in &tab_labels {
        let r = l.rect;
        tabs.push(Evidence {
            concept_id: "browser.tab".to_string(),
            prober_id: BROWSER_CHROME_PROBER_ID.to_string(),
            conf: 0.75,
            rect: r,
            at: chrono::Utc::now(),
            details: [
                ("contentRect".to_string(), rect_details(r)),
                ("text".to_string(), json!(l.detail_string("text"))),
                (
                    "note".to_string(),
                    json!("a tab of the browser's tab strip"),
                ),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        });
        tab_rects.push(r);
    }
    let mut new_tab: Option<Evidence> = None;
    if !new_tab_mark.is_empty() {
        let nr = new_tab_mark.pad(4).clamp(obs.w, obs.h);
        new_tab = Some(Evidence {
            concept_id: "browser.tab-new-button".to_string(),
            prober_id: BROWSER_CHROME_PROBER_ID.to_string(),
            conf: 0.85,
            rect: nr,
            at: chrono::Utc::now(),
            details: [
                ("text".to_string(), json!("+")),
                ("contentRect".to_string(), rect_details(new_tab_mark)),
                (
                    "note".to_string(),
                    json!("the new-tab button at the right end of the tabs"),
                ),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        });
    }
    // The toolbar under the tabs: the text lines below the tab strip (the
    // address bar's text or placeholder). The reading that is a web address
    // ("kernel.org", "https://…") wins; without one the longest text line is
    // the address bar's placeholder ("Search with DuckDuckGo or enter
    // address" on a new tab) — the field is the address bar still, the site
    // is not known yet.
    let mut url_cands: Vec<(Rect, String)> = Vec::new();
    let mut tab_bottom = title_bottom;
    for r in &tab_rects {
        tab_bottom = tab_bottom.max(r.y1);
    }
    let toolbar_labels = obs.evidence("desktop.label");
    for l in &toolbar_labels {
        let r = l.rect;
        if !mine(r) {
            continue;
        }
        // The address bar's text is in the toolbar row, right under the tab
        // strip — not a heading further down the page. A label a few pixels
        // tall is not a line of text (the icon prober takes pieces of the
        // small address text for names under icons, and reading a sliver
        // yields a host-like garble "r.ql").
        if r.y0 < tab_bottom - 6 || r.y0 > tab_bottom + 55 || r.w() < 20 || r.h() < 8 {
            continue;
        }
        let txt = read_address_bar_text(obs, px, r, &vocab);
        if !txt.is_empty() {
            url_cands.push((r, txt));
        }
    }
    if url_cands.is_empty() && title_bottom - wr.y0 >= 12 {
        // The same for the toolbar row: the address bar is a white field on
        // the toolbar, one block to the text prober; its text is read against
        // the field's own colour.
        let band = Rect::new(wr.x0, title_bottom + 4, wr.x1, wr.y1.min(title_bottom + 56));
        for r in chrome_band_labels(px, band, wr.x0 + 10, wr.x1 - 10) {
            let txt = read_address_bar_text(obs, px, r, &vocab);
            if !txt.is_empty() {
                url_cands.push((r, txt));
            }
        }
    }
    let mut url_label: Option<Rect> = None;
    let mut site = String::new();
    let mut address = String::new();
    for (rect, text) in &url_cands {
        let host = host_in_reading(text);
        if !host.is_empty() {
            url_label = Some(*rect);
            site = host;
            address = text.clone();
            break;
        }
    }
    if url_label.is_none() {
        for (rect, text) in &url_cands {
            if url_label.is_none() || text.chars().count() > address.chars().count() {
                url_label = Some(*rect);
                address = text.clone();
            }
        }
    }
    // No label in the toolbar gave an address (a focused address bar is a
    // filled pill of its own colour, and the text probers read the pill as
    // one band): the field is read directly from its own interior.
    if site.is_empty() {
        let field = browser_address_field(px, wr, tab_bottom);
        if field.area() > 0 {
            let txt = read_address_bar_text(obs, px, field, &vocab);
            if !txt.is_empty() {
                let host = host_in_reading(&txt);
                if !host.is_empty() {
                    url_label = Some(field);
                    site = host;
                    address = txt;
                } else if url_label.is_none() || txt.chars().count() > address.chars().count() {
                    url_label = Some(field);
                    address = txt;
                }
            }
        }
    }
    if !tab_rects.is_empty() {
        let mut y0 = tab_rects[0].y0;
        let mut y1 = tab_rects[0].y1;
        for r in &tab_rects {
            y0 = y0.min(r.y0);
            y1 = y1.max(r.y1);
        }
        let bar = Rect::new(wr.x0 + 2, y0 - 4, wr.x1 - 2, y1 + 4).intersection(&wr);
        out.push(Evidence {
            concept_id: "browser.tab-bar".to_string(),
            prober_id: BROWSER_CHROME_PROBER_ID.to_string(),
            conf: 0.75,
            rect: bar,
            at: chrono::Utc::now(),
            details: [
                ("shape".to_string(), json!("rectangle")),
                ("shapeConf".to_string(), json!(0.8)),
                (
                    "note".to_string(),
                    json!("the row of browser tabs under the title bar"),
                ),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        });
        out.extend(tabs);
        if let Some(nt) = new_tab {
            out.push(nt);
        }
    }
    // The address bar: the field around the address text. A browser whose
    // address bar shows no text at all (a new tab's empty omnibox) still has
    // the field: it is read from its outline in the toolbar row.
    let mut url_bar = Rect::default();
    if let Some(ul) = url_label {
        url_bar = address_field(px, ul, wr);
    }
    if url_bar.area() == 0 {
        url_bar = browser_address_field(px, wr, tab_bottom);
    }
    if url_bar.area() == 0
        && let Some(ul) = url_label
    {
        url_bar = ul.pad(6).intersection(&wr);
    }
    if url_bar.area() > 0 {
        url_bar = url_bar.intersection(&wr);
        out.push(Evidence {
            concept_id: "browser.url-bar".to_string(),
            prober_id: BROWSER_CHROME_PROBER_ID.to_string(),
            conf: 0.85,
            rect: url_bar,
            at: chrono::Utc::now(),
            details: [
                ("shape".to_string(), json!("rectangle")),
                ("shapeConf".to_string(), json!(0.8)),
                ("text".to_string(), json!(address)),
                ("url".to_string(), json!(address)),
                ("site".to_string(), json!(site)),
                ("contentRect".to_string(), rect_details(url_bar)),
                (
                    "note".to_string(),
                    json!("the address bar: the field showing the page's address"),
                ),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        });
        // The site shown is on screen: its address is written in the bar (an
        // empty address bar — a new tab — shows no site yet).
        if !site.is_empty() {
            out.push(Evidence {
                concept_id: "web.site".to_string(),
                prober_id: BROWSER_CHROME_PROBER_ID.to_string(),
                conf: 0.85,
                rect: url_bar,
                at: chrono::Utc::now(),
                details: [
                    ("site".to_string(), json!(site)),
                    ("domain".to_string(), json!(site)),
                    ("url".to_string(), json!(address)),
                    ("text".to_string(), json!(address)),
                    ("contentRect".to_string(), rect_details(url_bar)),
                    (
                        "note".to_string(),
                        json!("the site shown in the browser's address bar"),
                    ),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            });
        }
    }
    // The page: what lies under the chrome.
    let mut page_top = tab_bottom + 4;
    if url_bar.area() > 0 {
        page_top = url_bar.y1 + 2;
    } else if tab_bottom <= title_bottom {
        page_top = title_bottom + 60;
    }
    let page = Rect::new(wr.x0, page_top, wr.x1, wr.y1).clamp(obs.w, obs.h);
    if page.h() >= 60 && page.w() >= 200 {
        out.push(Evidence {
            concept_id: "browser.viewport".to_string(),
            prober_id: BROWSER_CHROME_PROBER_ID.to_string(),
            conf: 0.75,
            rect: page,
            at: chrono::Utc::now(),
            details: [
                ("shape".to_string(), json!("rectangle")),
                ("shapeConf".to_string(), json!(0.8)),
                ("site".to_string(), json!(site)),
                (
                    "note".to_string(),
                    json!("the page area shown under the browser's chrome"),
                ),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        });
        out.push(Evidence {
            concept_id: "web.page".to_string(),
            prober_id: BROWSER_CHROME_PROBER_ID.to_string(),
            conf: 0.75,
            rect: page,
            at: chrono::Utc::now(),
            details: [
                ("site".to_string(), json!(site)),
                ("url".to_string(), json!(address)),
                ("note".to_string(), json!("the web page the browser shows")),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        });
    }
    out
}

/// Reads the address bar's field from a browser window's pixels when its text
/// says nothing (a new tab's empty omnibox): the wide rounded field that sits
/// in the toolbar row under the tabs. It is drawn as an outline (Chromium: a
/// border around a field of the toolbar's own colour) or as a filled band of
/// its own colour (Firefox), so the field's top and bottom edges show as long
/// horizontal changes across the toolbar row. The rows of long horizontal
/// changes are grouped by where they span; the widest group as tall as a
/// field, above the page, is the address bar.
pub fn browser_address_field(px: &Pixels, wr: Rect, top: i32) -> Rect {
    let x0 = wr.x0 + 2;
    let x1 = wr.x1 - 2;
    if x1 - x0 < 200 {
        return Rect::default();
    }
    let y0 = (wr.y0 + 2).max(top + 2);
    let y1 = wr.y1.min(y0 + 96);
    if y1 - y0 < 20 {
        return Rect::default();
    }
    let min_w = (x1 - x0) * 30 / 100;
    let scan = PxScan::new(px);
    let mut rows: Vec<(i32, i32, i32)> = Vec::new();
    for y in y0..y1 {
        let mut best0 = -1;
        let mut best1 = -1;
        let mut start = -1;
        for x in x0..=x1 {
            let changed = x < x1 && dist(scan.at(x, y), scan.at(x, y - 1)) > 12;
            if changed {
                if start < 0 {
                    start = x;
                }
                continue;
            }
            if start >= 0 {
                if x - start > best1 - best0 {
                    best0 = start;
                    best1 = x;
                }
                start = -1;
            }
        }
        if best0 < 0 || best1 - best0 < min_w {
            continue;
        }
        // A change across the whole window is a band boundary (the tab
        // strip ending, the page starting), not a field.
        if best0 <= x0 && best1 >= x1 - 1 {
            continue;
        }
        rows.push((y, best0, best1));
    }
    if rows.is_empty() {
        return Rect::default();
    }
    let tol = 12.max((x1 - x0) / 40);
    // (x0, x1, y0, y1) of a group of edge rows.
    let mut groups: Vec<(i32, i32, i32, i32)> = Vec::new();
    for (y, rx0, rx1) in rows {
        let mut placed = false;
        for g in groups.iter_mut() {
            // The top and bottom edges of one field span the same columns;
            // when a bubble or a popup covers an end of one edge, the rows
            // still start at the same place and overlap most of the shorter
            // one.
            let same_start = abs64(rx0 - g.0) <= tol;
            let same_end = abs64(rx1 - g.1) <= tol;
            let overlap = g.1.min(rx1) - g.0.max(rx0);
            let wider = (g.1 - g.0).max(rx1 - rx0);
            if same_start && (same_end || overlap > 0 && wider > 0 && overlap * 10 >= wider * 7) {
                g.0 = g.0.min(rx0);
                g.1 = g.1.max(rx1);
                g.2 = g.2.min(y);
                g.3 = g.3.max(y);
                placed = true;
                break;
            }
        }
        if !placed {
            groups.push((rx0, rx1, y, y));
        }
    }
    let mut best = Rect::default();
    for g in &groups {
        let h = g.3 - g.2 + 1;
        if h < 16 || h > 70 {
            continue;
        }
        if g.1 - g.0 < min_w {
            continue;
        }
        if best.is_empty() || g.1 - g.0 > best.w() {
            best = Rect::new(g.0, g.2, g.1, g.3 + 1).intersection(&wr);
        }
    }
    best
}

/// Finds a web address (a domain) in a text read from a window: "kernel.org"
/// in "()) kemeI.org", "https://example.com/a" in its reading. "" when the
/// text names no address.
pub fn host_in_reading(text: &str) -> String {
    for tok in text.to_lowercase().split_whitespace() {
        if let Some(host) = host_in_token(tok) {
            return host;
        }
    }
    String::new()
}

/// Finds the domain in one word read off the address bar: the word itself
/// (cut at the path, its punctuation dropped when a glyph was misread next to
/// the address: "v,ikipedia.org"), or the part before the first character
/// that cannot be in a host name (a misread "/" of the path:
/// "duckduckgo.com@q=what+is+vlc").
pub fn host_in_token(tok: &str) -> Option<String> {
    let tok = tok.trim_matches(|c: char| "()[]{}<>\"'.,;:!?|/\\".contains(c));
    let mut tok = tok.to_string();
    if let Some(i) = tok.find("://") {
        tok = tok[i + 3..].to_string();
    }
    if let Some(i) = tok.find(['/', '?', '#']) {
        tok = tok[..i].to_string();
    }
    let host_chars = |s: &str| -> String {
        s.chars()
            .filter(|r| {
                (*r >= 'a' && *r <= 'z')
                    || (*r >= '0' && *r <= '9')
                    || *r == '.'
                    || *r == '-'
                    || *r == '_'
                    || *r == ':'
            })
            .collect()
    };
    if let Some(host) = host_like(&host_chars(&tok)) {
        return Some(host);
    }
    for (i, r) in tok.char_indices() {
        if (r >= 'a' && r <= 'z')
            || (r >= '0' && r <= '9')
            || r == '.'
            || r == '-'
            || r == '_'
            || r == ':'
        {
            continue;
        }
        if i >= 3
            && let Some(host) = host_like(&host_chars(&tok[..i]))
        {
            return Some(host);
        }
        break;
    }
    None
}

/// Reports whether a token read off an address bar names a site host: a
/// domain name ("kernel.org", "www.example.co.uk"), an IP address or
/// "localhost" ("127.0.0.1", "localhost"), or any of those with an explicit
/// port ("127.0.0.1:8001", "localhost:8000", "r4a.test:8001"). The host is
/// returned as read, port included: the port is part of the site's address.
pub fn host_like(tok: &str) -> Option<String> {
    if tok.len() < 4 {
        return None;
    }
    let mut host = tok;
    let mut port = "";
    if let Some(i) = tok.rfind(':') {
        host = &tok[..i];
        port = &tok[i + 1..];
        if port.is_empty() || port.len() > 5 {
            return None;
        }
        if !port.chars().all(|r| r.is_ascii_digit()) {
            return None;
        }
    }
    let _ = port;
    // An IP host or "localhost": no top-level domain is looked for (127.0.0.1
    // ends in a digit), with or without a port.
    if is_ipv4_host(host) || host == "localhost" {
        return Some(tok.to_string());
    }
    // A domain name, with an optional port.
    if !host.contains('.') {
        return None;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() < 2 {
        return None;
    }
    for p in &parts {
        if p.is_empty() {
            return None;
        }
        for r in p.chars() {
            if !((r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') || r == '-' || r == '_') {
                return None;
            }
        }
    }
    let tld = parts[parts.len() - 1];
    if tld.len() < 2 || tld.len() > 8 || domain_file_ext(tld) {
        return None;
    }
    if !tld.chars().all(|r| r >= 'a' && r <= 'z') {
        return None;
    }
    Some(tok.to_string())
}

/// Endings that look like a top-level domain but name a file ("notes.md",
/// "config.json", "image.png"): the word before them is a file name, not a
/// website address (Go `domainFileExt` in resolve.go).
fn domain_file_ext(tld: &str) -> bool {
    matches!(
        tld,
        "txt"
            | "md"
            | "json"
            | "xml"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "log"
            | "html"
            | "htm"
            | "css"
            | "js"
            | "ts"
            | "jsx"
            | "tsx"
            | "go"
            | "py"
            | "rb"
            | "rs"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "java"
            | "php"
            | "sh"
            | "bash"
            | "zsh"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "svg"
            | "webp"
            | "bmp"
            | "ico"
            | "pdf"
            | "doc"
            | "docx"
            | "xls"
            | "xlsx"
            | "ppt"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "csv"
            | "zip"
            | "tar"
            | "gz"
            | "bz2"
            | "xz"
            | "7z"
            | "rar"
            | "iso"
            | "deb"
            | "rpm"
            | "apk"
            | "dmg"
            | "exe"
            | "msi"
            | "mp3"
            | "wav"
            | "ogg"
            | "flac"
            | "mp4"
            | "mkv"
            | "avi"
            | "mov"
            | "webm"
    )
}

/// The colour an address field is filled with: the commonest tone of the
/// field's own interior (the pills a focused omnibox is drawn as). None when
/// the interior is not one tone (a white field on a white toolbar: the
/// toolbar's paper already is the background).
pub fn field_fill(px: &Pixels, r: Rect) -> Option<Rgb> {
    let inset = 2.max(r.h() / 6);
    let inner = Rect::new(
        r.x0 + r.w() / 8,
        r.y0 + inset,
        r.x1 - r.w() / 8,
        r.y1 - inset,
    )
    .clamp(px.obs().w, px.obs().h);
    if inner.w() < 4 || inner.h() < 4 {
        return None;
    }
    let scan = PxScan::new(px);
    let mut counts: std::collections::HashMap<u32, i32> = std::collections::HashMap::new();
    let mut total = 0;
    for j in 0..6 {
        let y = inner.y0 + (2 * j + 1) * inner.h() / 12;
        for i in 0..24 {
            let x = inner.x0 + (2 * i + 1) * inner.w() / 48;
            let c = scan.at(x, y);
            let k = ((c.r as u32 >> 3) << 10) | ((c.g as u32 >> 3) << 5) | (c.b as u32 >> 3);
            *counts.entry(k).or_insert(0) += 1;
            total += 1;
        }
    }
    let mut best_key = 0u32;
    let mut best_n = 0;
    for (k, n) in &counts {
        if *n > best_n {
            best_key = *k;
            best_n = *n;
        }
    }
    if best_n * 100 < total * 60 {
        return None;
    }
    // The mean of the samples of that tone.
    let (mut sr, mut sg, mut sb, mut n) = (0i32, 0i32, 0i32, 0i32);
    for j in 0..6 {
        let y = inner.y0 + (2 * j + 1) * inner.h() / 12;
        for i in 0..24 {
            let x = inner.x0 + (2 * i + 1) * inner.w() / 48;
            let c = scan.at(x, y);
            let k = ((c.r as u32 >> 3) << 10) | ((c.g as u32 >> 3) << 5) | (c.b as u32 >> 3);
            if k == best_key {
                sr += c.r as i32;
                sg += c.g as i32;
                sb += c.b as i32;
                n += 1;
            }
        }
    }
    if n == 0 {
        return None;
    }
    Some(Rgb::new((sr / n) as u8, (sg / n) as u8, (sb / n) as u8))
}

/// Reads the text of a candidate address-bar label. The label a text prober
/// gives for an address field spans the whole field (the field's own tone is
/// a band), most of it empty: the widest ink run of the label is the text,
/// and it is read on its own. A small address (the browser chrome's ~11 px
/// URL text) is read at double size: at 11 px the letter model loses letters
/// ("fmebsd.om" for "freebsd.org"); at 22 px it reads them. The text of a
/// label that is not an address field (a tab label, a placeholder) is read
/// the same way and falls back to the plain read.
pub fn read_address_bar_text(obs: &Observation, px: &Pixels, r: Rect, vocab: &Vocab) -> String {
    let r = r.clamp(obs.w, obs.h);
    if r.w() < 8 || r.h() < 5 {
        return String::new();
    }
    let mut bg = line_background(px, r);
    let read_ink = |ink: Rect, bg: Rgb| -> String {
        if ink.w() < 8 || ink.h() < 4 {
            return String::new();
        }
        // A run taller than one line of text is a field, not the text: a
        // focused omnibox is a filled pill whose fill is a tone off the
        // toolbar's, so the whole pill (its border, its focus ring) is one
        // ink run 30 px tall — read at 11 px it is nonsense ("53 fmebsd.om").
        // The address is the text band inside it, read at double size.
        let ink = if ink.h() > 16 { address_text_band(px, ink, bg) } else { ink };
        if ink.h() <= 16
            && let Some(sub) = scaled_observation(obs, ink.pad(3), 2)
        {
            let sp = Pixels::new(sub.clone(), "");
            let t = read_line(&sp, Rect::new(0, 0, sub.w, sub.h), Some(vocab))
                .text
                .trim()
                .to_string();
            if !t.is_empty() {
                return t;
            }
        }
        read_line(px, ink.pad(2), Some(vocab))
            .text
            .trim()
            .to_string()
    };
    let mut ink = ink_run(px, r, bg);
    // The label is an address field itself (a focused bar is a filled pill
    // of its own colour, marked off from the toolbar all around it): the
    // field's own colour is the paper the address is written on, not the
    // toolbar's.
    if ink.w() >= r.w() * 9 / 10
        && ink.h() >= r.h() - 4
        && let Some(fb) = field_fill(px, r)
    {
        bg = fb;
        ink = ink_run(px, r, bg);
    }
    // The address field carries its own glyphs beside the address (the tune
    // icon, a lock or "Not secure"): a tight run keeps the address alone. The
    // address is what has a host in it; a placeholder ("Search with
    // DuckDuckGo...") is one run of words, read whole by the wider run.
    let ink_t = ink_run_tight(px, r, bg);
    if !host_in_reading(&read_ink(ink_t, bg)).is_empty() {
        return read_ink(ink_t, bg);
    }
    let t = read_ink(ink, bg);
    if !t.is_empty() {
        return t;
    }
    let t = read_ink(ink_run(px, r, bg), bg);
    if !t.is_empty() {
        return t;
    }
    read_line(px, r.pad(2), Some(vocab)).text.trim().to_string()
}

/// Cuts a tall address-bar label down to its line of text: the rows that
/// carry ink without being a solid border (a field's edge, a focus ring
/// across the width), the tallest run of them, and the widest tight run of
/// ink columns on those rows (the address, without the tune icon beside it).
/// A label whose rows hold no single line (or too little ink) comes back
/// unchanged.
pub fn address_text_band(px: &Pixels, r: Rect, bg: Rgb) -> Rect {
    let r = r.clamp(px.obs().w, px.obs().h);
    if r.w() < 8 || r.h() < 8 {
        return r;
    }
    let scan = PxScan::new(px);
    let solid = (r.w() as f64 * 0.8) as i32;
    let mut rows: Vec<i32> = Vec::new();
    for y in r.y0..r.y1 {
        let mut n = 0;
        for x in r.x0..r.x1 {
            if dist(scan.at(x, y), bg) > 24 {
                n += 1;
            }
        }
        if n > 0 && n <= solid {
            rows.push(y);
        }
    }
    if rows.len() < 6 {
        return r;
    }
    let mut best = (rows[0], rows[0] + 1);
    let mut g0 = rows[0];
    let mut prev = rows[0];
    for &y in &rows[1..] {
        if y - prev > 3 {
            if prev + 1 - g0 > best.1 - best.0 {
                best = (g0, prev + 1);
            }
            g0 = y;
        }
        prev = y;
    }
    if prev + 1 - g0 > best.1 - best.0 {
        best = (g0, prev + 1);
    }
    if best.1 - best.0 < 6 {
        return r;
    }
    let band = Rect::new(r.x0, best.0, r.x1, best.1);
    let tight = ink_run_tight(px, band, bg);
    if tight.w() >= 8 && tight.h() >= 4 && tight.h() <= 16 {
        tight
    } else {
        band
    }
}

/// The label of the text prober that already read a label of the strip band:
/// the index of a label of the same extent that covers most of it (None when
/// the band's label is new).
pub fn label_read(labels: &[Arc<Evidence>], r: Rect) -> Option<usize> {
    let area = r.area();
    if area == 0 {
        return None;
    }
    let mut covered = 0;
    let mut best: Option<usize> = None;
    let mut best_area = 0;
    for (i, l) in labels.iter().enumerate() {
        // A label that spans several of the strip's labels (the tab row read
        // as one line) is not a reading of this one: only a label of the same
        // extent reads it.
        if l.rect.iou(&r) < 0.35 {
            continue;
        }
        let o = l.rect.intersection(&r);
        if o.area() > 0 {
            covered += o.area();
            if best.is_none() || o.area() > best_area {
                best = Some(i);
                best_area = o.area();
            }
        }
    }
    if best.is_some() && covered * 10 < area * 6 {
        return None;
    }
    best
}

/// Reports whether a reading has a letter in it: a tab's title has letters, a
/// line of marks has none.
pub fn has_letters(s: &str) -> bool {
    s.chars().any(is_ascii_letter)
}

fn is_ascii_letter(r: char) -> bool {
    r.is_ascii_alphabetic()
}

/// How much a reading reads as text: its letters and digits less the marks
/// among them (a line that begins with a favicon or a close mark read as marks
/// — "1@ wikipedia", "x @) Example Domain" — is a worse reading of the title
/// than the title alone; a garbled line scores near zero).
pub fn text_quality(s: &str) -> i32 {
    let mut n = 0;
    for r in s.chars() {
        if is_ascii_letter(r) {
            n += 1;
        } else if r == ' ' || r == '-' || r == '.' || r == ':' || r == '/' || is_ascii_digit(r) {
            // neutral
        } else {
            n -= 1;
        }
    }
    n
}

/// Finds the lines of ink in a band of a browser's chrome that the text
/// prober can miss: a tab strip is a colour gradient (recent Chromium builds
/// tint it) and the active tab a lighter fill on it, so no single background
/// colour separates the glyphs from the strip — a profile against the band's
/// mean colour makes the active tab one wide "ink" block and loses its title
/// with it. Each row's own dominant colour (sampled across the band, where
/// the strip shows between the tabs) is that row's background; a column is
/// ink where it differs from its row's background on enough rows; ink
/// columns close together are one label (a tab's favicon and title, the
/// address). A wide filled block (the active tab, the address field) is read
/// against its own fill the same way. Labels come back left to right.
pub fn chrome_band_labels(px: &Pixels, band: Rect, x0: i32, x1: i32) -> Vec<Rect> {
    let band = band.clamp(px.obs().w, px.obs().h);
    let x0 = x0.max(band.x0);
    let x1 = x1.min(band.x1);
    if band.h() < 6 || x1 - x0 < 40 {
        return Vec::new();
    }
    band_labels_on_own_ground(px, Rect::new(x0, band.y0, x1, band.y1), 0)
}

/// The labels of one band (depth 0) or of one filled block in it (depth 1);
/// blocks are not looked for inside a block.
pub fn band_labels_on_own_ground(px: &Pixels, band: Rect, depth: i32) -> Vec<Rect> {
    let rows: Vec<i32> = (band.y0..band.y1).collect();
    // Each row's ground: its dominant colour across the band (the strip
    // between the tabs, the field around the address); a row without a clear
    // one keeps the row's above.
    let scan = PxScan::new(px);
    let mut ground: Vec<Rgb> = vec![Rgb::default(); rows.len()];
    let mut prev = region_color(px, band);
    let step = 2.max(band.w() / 64);
    for (i, y) in rows.iter().enumerate() {
        let mut samples: Vec<Rgb> = Vec::with_capacity(64);
        let mut x = band.x0 + 2;
        while x < band.x1 - 2 {
            samples.push(scan.at(x, *y));
            x += step;
        }
        let cs = dominant_of(&samples, 24);
        if cs.share >= 0.35 {
            prev = cs.color;
        }
        ground[i] = prev;
    }
    // The ink columns: pixels off their row's ground on enough rows. Row
    // major: the frame is row-major, and each column's count and extent come
    // out the same whichever order the rows are visited in.
    let mut cols: Vec<(i32, i32, i32)> = vec![(0, -1, 0); band.w() as usize];
    for (i, y) in rows.iter().enumerate() {
        let g = ground[i];
        let yv = *y;
        for (j, c) in cols.iter_mut().enumerate() {
            if dist(scan.at(band.x0 + j as i32, yv), g) <= 40 {
                continue;
            }
            c.0 += 1;
            if c.1 < 0 || yv < c.1 {
                c.1 = yv;
            }
            if yv > c.2 {
                c.2 = yv;
            }
        }
    }
    // Segments of ink columns; a column needs a few rows of ink (a one-row
    // shade is the gradient, not a glyph).
    // (x0, x1, y0, y1, rows)
    let mut segs: Vec<(i32, i32, i32, i32, i32)> = Vec::new();
    let mut j = 0;
    while j < cols.len() {
        if cols[j].0 < 3 {
            j += 1;
            continue;
        }
        let mut k = j;
        let mut s = (
            band.x0 + j as i32,
            band.x0 + j as i32,
            cols[j].1,
            cols[j].2,
            cols[j].0,
        );
        while k + 1 < cols.len() && cols[k + 1].0 >= 3 {
            k += 1;
            let c = cols[k];
            s.1 = band.x0 + k as i32;
            s.2 = s.2.min(c.1);
            s.3 = s.3.max(c.2);
            s.4 = s.4.max(c.0);
        }
        segs.push(s);
        j = k + 1;
    }
    let mut out: Vec<Rect> = Vec::new();
    let mut glyphs: Vec<(i32, i32, i32, i32, i32)> = Vec::new();
    let flush = |glyphs: &mut Vec<(i32, i32, i32, i32, i32)>, out: &mut Vec<Rect>| {
        // Glyphs close together are one label: a tab's favicon and title, an
        // address; a lone glyph wide enough is one too (the new-tab "+").
        let mut group: Vec<(i32, i32, i32, i32, i32)> = Vec::new();
        let emit = |group: &mut Vec<(i32, i32, i32, i32, i32)>, out: &mut Vec<Rect>| {
            if group.is_empty() {
                return;
            }
            let mut r = Rect::new(
                group[0].0 - 1,
                group[0].2,
                group[group.len() - 1].1 + 2,
                group[0].3,
            );
            for g in &group[1..] {
                r.y0 = r.y0.min(g.2);
                r.y1 = r.y1.max(g.3);
            }
            if (group.len() >= 2 || r.w() >= 9) && r.w() >= 8 && r.h() >= 6 {
                out.push(r.clamp(px.obs().w, px.obs().h));
            }
            group.clear();
        };
        for (i, g) in glyphs.iter().enumerate() {
            if i > 0 && g.0 - glyphs[i - 1].1 - 1 > 6.max(g.3 - g.2 + 1) {
                emit(&mut group, out);
            }
            group.push(*g);
        }
        emit(&mut group, out);
        glyphs.clear();
    };
    for s in &segs {
        let wide = s.1 - s.0 + 1 >= 40 && s.4 * 10 >= rows.len() as i32 * 5;
        if wide && depth == 0 {
            // A filled block of the band (the active tab, the address field):
            // its labels are read against its own fill.
            flush(&mut glyphs, &mut out);
            out.extend(band_labels_on_own_ground(
                px,
                Rect::new(s.0 + 2, band.y0, s.1 - 1, band.y1),
                depth + 1,
            ));
            continue;
        }
        if !wide {
            // A thin line as tall as the band is a tab's edge or a rule, not
            // a glyph: what stands on either side of it is a different label
            // (a tab's close mark beside the next tab's favicon is not one).
            if s.1 - s.0 + 1 <= 3 && s.3 - s.2 + 1 >= 13 {
                flush(&mut glyphs, &mut out);
                continue;
            }
            glyphs.push(*s);
        }
    }
    flush(&mut glyphs, &mut out);
    out.sort_by(|a, b| a.x0.cmp(&b.x0));
    // Labels one inside the other (the block and a glyph of its edge) are one.
    let mut kept: Vec<Rect> = Vec::new();
    for (i, r) in out.iter().enumerate() {
        let mut inside = false;
        for (j, o) in out.iter().enumerate() {
            if i != j && o.contains_rect(r) && o.area() > r.area() {
                inside = true;
                break;
            }
        }
        if !inside {
            kept.push(*r);
        }
    }
    kept
}

/// A word (or run of text) read off the screen with its box.
#[derive(Clone, Debug, Default)]
pub struct TextSpan {
    pub rect: Rect,
    pub text: String,
}

/// Reads the text of a label rectangle into words with their boxes: the label
/// is trimmed to its widest ink run (a field's label spans the field, the
/// text is a small part of it) and a small text is read at double size, where
/// the letter model reads the letters it loses at 11 px.
pub fn read_ink_spans(obs: &Observation, px: &Pixels, r: Rect, vocab: &Vocab) -> Vec<TextSpan> {
    let r = r.clamp(obs.w, obs.h);
    if r.w() < 8 || r.h() < 5 {
        return Vec::new();
    }
    let mut bg = line_background(px, r);
    let mut ink = ink_run(px, r, bg);
    // A focused address bar is a filled pill of its own tone (a tone off the
    // toolbar's): its own fill is the paper, and its text band is the line.
    if ink.w() >= r.w() * 9 / 10 && ink.h() >= r.h() - 4 && let Some(fb) = field_fill(px, r) {
        bg = fb;
        ink = ink_run(px, r, bg);
    }
    if ink.w() < 8 || ink.h() < 4 {
        ink = r;
    }
    if ink.h() > 16 {
        ink = address_text_band(px, ink, bg);
    }
    if ink.h() <= 16 {
        let src = ink.pad(3).clamp(obs.w, obs.h);
        if let Some(sub) = scaled_observation(obs, src, 2) {
            let sp = Pixels::new(sub.clone(), "");
            let rd = read_line(&sp, Rect::new(0, 0, sub.w, sub.h), Some(vocab));
            let spans = spans_of_reading(&rd, 2, src.x0, src.y0);
            if !spans.is_empty() {
                return spans;
            }
        }
    }
    let rd = read_line(px, ink.pad(2), Some(vocab));
    spans_of_reading(&rd, 1, 0, 0)
}

/// Turns a reading's words into screen rectangles.
pub fn spans_of_reading(rd: &Reading, scale: i32, off_x: i32, off_y: i32) -> Vec<TextSpan> {
    let mut out: Vec<TextSpan> = Vec::new();
    for w in &rd.words {
        let sb: String = w.iter().map(|it| it.s.best).collect();
        let mut r = word_rect(w);
        if r.area() == 0 {
            continue;
        }
        let txt = sb.trim().to_string();
        if txt.is_empty() {
            continue;
        }
        if scale > 1 {
            r = Rect::new(
                off_x + r.x0 / scale,
                off_y + r.y0 / scale,
                off_x + (r.x1 + scale - 1) / scale,
                off_y + (r.y1 + scale - 1) / scale,
            );
        } else {
            r = Rect::new(r.x0 + off_x, r.y0 + off_y, r.x1 + off_x, r.y1 + off_y);
        }
        out.push(TextSpan { rect: r, text: txt });
    }
    out
}

/// The widest horizontal run of ink columns inside r (gaps up to the box
/// height bridged), tightened to the ink rows: where the text of a label that
/// spans a whole field actually is.
pub fn ink_run(px: &Pixels, r: Rect, bg: Rgb) -> Rect {
    // A word gap (a space) is a share of the line's height: a taller
    // threshold keeps a line of words one run (at 13 px a space is 5-8 px),
    // while the empty field around a short text is far wider still.
    ink_run_gap(px, r, bg, 6.max(r.h()))
}

/// Bridges only glyph-sized gaps (a sixth of the box height): a field that
/// carries a small icon beside its text (the browser's address bar) keeps the
/// icon and the address apart, so the address is a run of its own.
pub fn ink_run_tight(px: &Pixels, r: Rect, bg: Rgb) -> Rect {
    ink_run_gap(px, r, bg, 4.max(r.h() / 6))
}

/// The widest horizontal run of ink columns inside r (gaps up to `gap_max`
/// bridged), tightened to the ink rows.
pub fn ink_run_gap(px: &Pixels, r: Rect, bg: Rgb, gap_max: i32) -> Rect {
    let r = r.clamp(px.obs().w, px.obs().h);
    if r.w() <= 0 || r.h() <= 0 {
        return Rect::default();
    }
    let scan = PxScan::new(px);
    let mut col_ink = vec![false; r.w() as usize];
    for y in r.y0..r.y1 {
        for (j, c) in col_ink.iter_mut().enumerate() {
            if !*c && dist(scan.at(r.x0 + j as i32, y), bg) > 24 {
                *c = true;
            }
        }
    }
    let mut best = Rect::default();
    let mut best_w = 0;
    let mut start = -1;
    let mut last = -1;
    let close_run = |start: &mut i32, last: &mut i32, best: &mut Rect, best_w: &mut i32| {
        if *start >= 0 && *last - *start + 1 > *best_w {
            *best_w = *last - *start + 1;
            *best = Rect::new(r.x0 + *start, r.y0, r.x0 + *last + 1, r.y1);
        }
        *start = -1;
        *last = -1;
    };
    for (i, c) in col_ink.iter().enumerate() {
        let i = i as i32;
        if *c {
            if start < 0 {
                start = i;
            }
            last = i;
            continue;
        }
        if start >= 0 && i - last > gap_max {
            close_run(&mut start, &mut last, &mut best, &mut best_w);
        }
    }
    close_run(&mut start, &mut last, &mut best, &mut best_w);
    if best.is_empty() {
        return Rect::default();
    }
    // Tighten the rows to the ink inside the chosen columns.
    let mut y0 = best.y1;
    let mut y1 = best.y0;
    for y in r.y0..r.y1 {
        for x in best.x0..best.x1 {
            if dist(scan.at(x, y), bg) > 24 {
                if y < y0 {
                    y0 = y;
                }
                if y > y1 {
                    y1 = y;
                }
                break;
            }
        }
    }
    if y1 < y0 {
        return best;
    }
    Rect::new(best.x0, y0, best.x1, y1 + 1)
}

/// Returns a view of the part r of obs scaled by sc (nearest neighbour: the
/// glyph shapes stay crisp): a small text read at double size.
pub fn scaled_observation(obs: &Observation, r: Rect, sc: i32) -> Option<Arc<Observation>> {
    let img = obs.img.as_ref()?;
    if sc < 2 {
        return None;
    }
    let r = r.clamp(obs.w, obs.h);
    if r.w() < 4 || r.h() < 4 {
        return None;
    }
    let (fw, fh) = (img.w as i32, img.h as i32);
    if r.x0 < 0 || r.y0 < 0 || r.x1 > fw || r.y1 > fh {
        return None;
    }
    let (dw, dh) = (r.w() * sc, r.h() * sc);
    let mut data: Vec<u8> = vec![0; (dw as usize) * (dh as usize) * 4];
    for y in 0..dh {
        let sy = r.y0 + y / sc;
        for x in 0..dw {
            let sx = r.x0 + x / sc;
            let si = ((sy * fw + sx) * 4) as usize;
            let di = ((y * dw + x) * 4) as usize;
            data[di..di + 4].copy_from_slice(&img.data[si..si + 4]);
        }
    }
    let frame = Frame::from_rgba(dw as u32, dh as u32, data);
    Some(Arc::new(Observation::new(0, Some(Arc::new(frame)), None)))
}

/// Grows an address bar's text to the field around it: the uniform field
/// colour around the text line, bounded by the toolbar the field sits in.
pub fn address_field(px: &Pixels, label: Rect, wr: Rect) -> Rect {
    let bg = line_background(px, label);
    let scan = PxScan::new(px);
    let same = |x: i32, y: i32| -> bool {
        if x < wr.x0 || x >= wr.x1 || y < wr.y0 || y >= wr.y1 {
            return false;
        }
        dist(scan.at(x, y), bg) <= 12
    };
    // A row just above the text is empty field: the field's ends are read
    // there (the text's own rows have ink in the way).
    let mut y = label.y0 - 3;
    if y < wr.y0 {
        y = (label.y0 + label.y1) / 2;
    }
    let mut lx0 = label.x0;
    let mut lx1 = label.x1;
    let mut i = 0;
    while i < 1200 && lx0 > wr.x0 && same(lx0 - 1, y) {
        lx0 -= 1;
        i += 1;
    }
    let mut i = 0;
    while i < 1600 && lx1 < wr.x1 && same(lx1, y) {
        lx1 += 1;
        i += 1;
    }
    // Vertically: a column clear of the text, just right of it.
    let mut x = label.x1 + 24;
    if x >= lx1 {
        x = (label.x1 + lx1) / 2;
    }
    if x <= lx0 || x >= lx1 {
        return Rect::default();
    }
    let mut ty0 = label.y0;
    let mut ty1 = label.y1;
    let mut i = 0;
    while i < 80 && ty0 > wr.y0 && same(x, ty0 - 1) {
        ty0 -= 1;
        i += 1;
    }
    let mut i = 0;
    while i < 80 && ty1 < wr.y1 && same(x, ty1) {
        ty1 += 1;
        i += 1;
    }
    let field = Rect::new(lx0, ty0, lx1, ty1);
    if field.w() < label.w() * 2 || field.h() < 16 || field.h() > 90 {
        return Rect::default();
    }
    field
}

/// The page area a browser window shows under its chrome. The browser chrome
/// prober measures the page's true top; before it has run, the chrome is
/// taken as the window's top strip (a tab strip and a toolbar, about 90 px on
/// Chromium at 1920).
pub fn page_content_rect(obs: &Observation, w: &X11Window) -> Rect {
    let wr = w.rect().clamp(obs.w, obs.h);
    if wr.area() == 0 {
        return Rect::default();
    }
    let mut best = Rect::default();
    for e in obs.evidence("web.page") {
        if e.rect.is_empty() || e.rect.intersection(&wr).area() * 10 < e.rect.area() * 6 {
            continue;
        }
        if best.is_empty() || e.rect.y0 > best.y0 {
            best = e.rect;
        }
    }
    if !best.is_empty() {
        return best;
    }
    let top = wr.y0 + 90.min(wr.h() / 3);
    if top >= wr.y1 - 40 {
        return Rect::default();
    }
    Rect::new(wr.x0, top, wr.x1, wr.y1)
}

/// Returns the browser chrome on screen: the tab strip and the toolbar (the
/// address bar, its buttons and icons) at the top of every browser window.
/// The pointer is never parked there — resting on a toolbar icon opens the
/// browser's own menus and notices (Chromium's Lens / image-search icon turns
/// the page over to a search engine on a hover alone), and a park is where
/// the pointer waits between actions, not a place to touch.
pub fn browser_chrome_areas(obs: &Observation, g: &Graph) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    for w in x11_windows_of(obs) {
        if !w.app() || w.minimized || w.override_redirect || w.width < 200 || w.height < 120 {
            continue;
        }
        let name = program_named_by(g, &w);
        if name.is_empty() || !g.is_a(&name, "desktop.web-browser") {
            continue;
        }
        let wr = w.rect().clamp(obs.w, obs.h);
        if wr.is_empty() {
            continue;
        }
        let mut top = wr.y0 + 110.min(wr.h() / 3);
        let page = page_content_rect(obs, &w);
        if !page.is_empty() && page.y0 > wr.y0 && page.y0 < wr.y0 + 160 {
            top = page.y0;
        }
        if top <= wr.y0 {
            continue;
        }
        out.push(Rect::new(wr.x0, wr.y0, wr.x1, top.min(wr.y1)));
    }
    out
}

/// Returns the browser page areas on screen: the page the browser chrome
/// prober measured, and the body under the chrome of every browser window the
/// window manager lists.
pub fn page_areas(obs: &Observation, g: Option<&Graph>) -> Vec<Rect> {
    // A crash page is read from its labels (the letter reader names the
    // crash page and its Restore button), so on such an observation the page
    // is not skipped.
    if obs.force_letter_page() {
        return Vec::new();
    }
    let mut out: Vec<Rect> = Vec::new();
    for e in obs.evidence("web.page") {
        if !e.rect.is_empty() {
            out.push(e.rect);
        }
    }
    // The browser windows' bodies are found once per observation: naming a
    // window's program walks the graph, and this is asked on every label.
    let bodies = match obs.page_areas_cache() {
        Some(b) => b,
        None => {
            let mut bodies: Vec<Rect> = Vec::new();
            if let Some(g) = g {
                for w in x11_windows_of(obs) {
                    if !w.app() || w.minimized {
                        continue;
                    }
                    let name = program_named_by(g, &w);
                    if name.is_empty() || !g.is_a(&name, "desktop.web-browser") {
                        continue;
                    }
                    let page = page_content_rect(obs, &w);
                    if !page.is_empty() {
                        bodies.push(page);
                    }
                }
            }
            obs.set_page_areas_cache(bodies.clone());
            bodies
        }
    };
    out.extend(bodies);
    out
}

/// Reports whether at least six tenths of the box lies in one of the areas.
pub fn rect_in_areas(r: Rect, areas: &[Rect]) -> bool {
    if r.is_empty() {
        return false;
    }
    for a in areas {
        if !a.is_empty() && a.intersection(&r).area() * 10 >= r.area() * 6 {
            return true;
        }
    }
    false
}

/// Returns the browser page area a box lies on (at least six tenths of the
/// box), or the zero Rect when it is not on a browser page. A page's own text
/// and pictures are the page text prober's read; the letter reader and the
/// window probers must leave them to it.
pub fn page_content_covering(obs: &Observation, g: Option<&Graph>, r: Rect) -> Rect {
    if r.is_empty() {
        return Rect::default();
    }
    for a in page_areas(obs, g) {
        if a.intersection(&r).area() * 10 >= r.area() * 6 {
            return a;
        }
    }
    Rect::default()
}

/// Reports whether a pixel-proposed box lies in the body of a browser page on
/// screen: the picture or the paragraph of a site is not a window, however
/// much it looks like a covered patch. A box that is a window the window
/// manager lists stays a window (a dialog shown over the page).
pub fn page_body_box(obs: &Observation, g: Option<&Graph>, r: Rect) -> bool {
    if r.is_empty() {
        return false;
    }
    for w in x11_windows_of(obs) {
        if !w.app() || w.minimized {
            continue;
        }
        let wr = w.rect();
        if wr.is_empty() {
            continue;
        }
        if abs64(wr.x0 - r.x0) <= 8
            && abs64(wr.y0 - r.y0) <= 8
            && abs64(wr.x1 - r.x1) <= 8
            && abs64(wr.y1 - r.y1) <= 8
        {
            return false; // the box is a window the manager lists
        }
    }
    rect_in_areas(r, &page_areas(obs, g))
}

/// Reports whether a box is one of the application windows the window
/// manager lists (within a few pixels of its bounds).
pub fn listed_window(obs: &Observation, r: Rect) -> bool {
    for w in x11_windows_of(obs) {
        if !w.app() || w.minimized {
            continue;
        }
        let wr = w.rect();
        if wr.is_empty() {
            continue;
        }
        if abs64(wr.x0 - r.x0) <= 8
            && abs64(wr.y0 - r.y0) <= 8
            && abs64(wr.x1 - r.x1) <= 8
            && abs64(wr.y1 - r.y1) <= 8
        {
            return true;
        }
    }
    false
}

/// How many plain text rows of a page one probe reads: the letter reader is
/// costly and the top rows of the page are what is looked at.
pub const PAGE_ROW_BUDGET: i32 = 20;

/// Bounds how much plain page text one observation reads: the letter reader
/// costs tens of milliseconds per character, and a text-heavy page (a search
/// engine's results: 24 rows of ~60 characters) took over a minute per look —
/// every later look at a browser showing that page paid it again. The top
/// rows are what is looked at; the reading stops once this many characters
/// are read (a row that crosses the line is read whole, so a row's text is
/// never cut).
pub const PAGE_TEXT_CHAR_BUDGET: i32 = 800;

/// How many rows of link-coloured ink one probe reads beyond the plain text
/// budget: the rows a person acts on are the links, and on a search engine's
/// results page they start well below the search box, the tabs and the
/// banners — plain rows of text that would otherwise use up the whole budget
/// before the first result is reached.
pub const PAGE_LINK_ROW_BUDGET: i32 = 28;

/// How long one hero band's text is read for: a hero holds a heading, a
/// button and a short paragraph; a picture that passed for one is not read
/// whole.
pub const HERO_TEXT_BUDGET: std::time::Duration = std::time::Duration::from_secs(12);

/// How long the page's own rows are read for on one frame; the coloured bars
/// are read before it starts.
pub const PAGE_TEXT_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

/// Reports whether a page row is written in the link colour (blue or violet),
/// read from its pixels alone — no letter reading: a row without a link on it
/// is only read while the top text budget lasts. The same colour rule as
/// `link_coloured`, over the row's ink as a whole (a word of blue among dark
/// text is a link inside a paragraph, not a link row).
pub fn row_has_link_ink(px: &Pixels, r: Rect, bg: Rgb) -> bool {
    let r = r.clamp(px.obs().w, px.obs().h);
    if r.area() <= 0 || r.area() > 900 * 48 {
        return false;
    }
    let (mut rs, mut gs, mut bs, mut n) = (0i32, 0i32, 0i32, 0i32);
    let scan = PxScan::new(px);
    match scan.rows() {
        Some(frame) => {
            let sw = px.obs().w as usize;
            for y in r.y0..r.y1 {
                let row = y as usize * sw;
                let cols = &frame[row + r.x0 as usize..row + r.x1 as usize];
                for c in cols {
                    if dist(*c, bg) <= 60 {
                        continue;
                    }
                    rs += c.r as i32;
                    gs += c.g as i32;
                    bs += c.b as i32;
                    n += 1;
                }
            }
            scan.add_reads((r.w() * r.h()) as usize);
        }
        None => {
            for y in r.y0..r.y1 {
                for x in r.x0..r.x1 {
                    let c = px.at(x, y);
                    if dist(c, bg) <= 60 {
                        continue;
                    }
                    rs += c.r as i32;
                    gs += c.g as i32;
                    bs += c.b as i32;
                    n += 1;
                }
            }
        }
    }
    if n < 12 {
        return false;
    }
    let (r_avg, g_avg, b_avg) = (rs / n, gs / n, bs / n);
    // Blue/violet link ink, or the site's own accent colour (freebsd.org's
    // links are a saturated red): a row that carries either holds links.
    if b_avg >= g_avg + 10 && (b_avg >= r_avg + 14 || (r_avg >= g_avg + 12 && b_avg >= r_avg - 12))
    {
        return true;
    }
    r_avg >= g_avg + 14 && r_avg >= b_avg + 14
}

/// Reads the text lines of the page a browser shows and finds the links on
/// them: words whose ink is coloured like a link (a saturated blue), or that
/// name a file to download. The page's rows are read together so a link
/// carries the text of its whole row ("stable: 7.3.11 … [tarball] …"): what a
/// request names ("the stable kernel") picks its row, and the link on that
/// row is the thing acted on.
/// [`text_bands`] over the page a browser shows: the same bands (the same
/// sampled columns, rule columns, row-ink counts and thresholds), from one
/// pass over the frame instead of two.
///
/// The first pass already visits every sampled column of every row; its ink
/// count per row is kept, so the row counts outside the rule columns only
/// need the excluded columns (the vertical rules and inky borders) taken
/// back out — on a page with none (the common case) that is nothing at all.
pub fn page_text_bands(px: &Pixels, pr: Rect, bg: Rgb) -> Vec<Rect> {
    let obs = px.obs();
    let frame = match px.bulk_frame() {
        Some(f)
            if pr.w() > 0
                && pr.h() > 0
                && pr.x0 >= 0
                && pr.y0 >= 0
                && pr.x1 <= obs.w
                && pr.y1 <= obs.h =>
        {
            f
        }
        _ => return text_bands(px, pr, bg),
    };
    let cols = 1.max((pr.w() + 1) / 2);
    let nrows = pr.h();
    let ncols = cols as usize;
    let sw = obs.w as usize;
    let x0 = pr.x0 as usize;
    let mut col_ink = vec![0i32; ncols];
    let mut col_run = vec![0i32; ncols];
    let mut col_best = vec![0i32; ncols];
    let mut col_best_y = vec![0i32; ncols];
    let mut row_ink = vec![0i32; nrows as usize];
    for y in pr.y0..pr.y1 {
        let row = y as usize * sw + x0;
        let mut n = 0i32;
        for i in 0..ncols {
            if dist(frame[row + i * 2], bg) > 48 {
                col_ink[i] += 1;
                col_run[i] += 1;
                if col_run[i] > col_best[i] {
                    col_best[i] = col_run[i];
                    col_best_y[i] = y - col_run[i] / 2;
                }
                n += 1;
            } else {
                col_run[i] = 0;
            }
        }
        row_ink[(y - pr.y0) as usize] = n;
    }
    let mut col_rule = vec![false; ncols];
    let mut dropped: Vec<usize> = Vec::new();
    for i in 0..ncols {
        let x = pr.x0 + i as i32 * 2;
        // A vertical rule is a long unbroken run of ink that is narrow across
        // (a table's border, a frame) — never a filled bar or a box, whose
        // ink run is as wide as the page.
        col_rule[i] = col_best[i] >= 40 && narrow_ink(px, x, col_best_y[i], bg, 48);
        if col_ink[i] * 100 >= nrows * 60 || col_rule[i] {
            dropped.push(i);
        }
    }
    if !dropped.is_empty() {
        for &i in &dropped {
            let off = i * 2;
            for y in pr.y0..pr.y1 {
                if dist(frame[y as usize * sw + x0 + off], bg) > 48 {
                    row_ink[(y - pr.y0) as usize] -= 1;
                }
            }
        }
    }
    let limit = cols * 92 / 100;
    let mut out: Vec<Rect> = Vec::new();
    let (mut run, mut blank) = (-1i32, 0i32);
    for y in pr.y0..pr.y1 {
        let n = row_ink[(y - pr.y0) as usize];
        // A row with a solid bar across most of the window is a rule or a
        // filled control, not text.
        let texty = n >= 1 && n <= limit;
        if texty {
            if run < 0 {
                run = y;
            }
            blank = 0;
        } else if run >= 0 {
            blank += 1;
            if blank > 1 {
                if y - blank + 1 - run >= 5 {
                    out.push(Rect::new(pr.x0, run, pr.x1, y - blank + 1));
                }
                run = -1;
            }
        }
    }
    if run >= 0 && pr.y1 - run >= 5 {
        out.push(Rect::new(pr.x0, run, pr.x1, pr.y1));
    }
    px.add_reads((cols * nrows * 2) as usize);
    out
}

pub struct PageTextProber;

impl Prober for PageTextProber {
    fn id(&self) -> &str {
        PAGE_TEXT_PROBER_ID
    }
    fn kind(&self) -> &str {
        "pixel"
    }
    fn desc(&self) -> &str {
        "Reads the text of the page a browser shows — on the page's paper and on its coloured bars — and finds its links and buttons: the words that open or download something."
    }
    fn needs(&self) -> Vec<String> {
        vec!["web.page".to_string()]
    }
    fn probe(
        &self,
        ctx: &Ctx,
        obs: &Observation,
        px: &Pixels,
        scope: &Scope,
    ) -> anyhow::Result<Vec<Evidence>> {
        let Some(s) = scope.space.as_ref() else {
            return Ok(Vec::new());
        };
        if ctx.is_done() {
            return Ok(Vec::new());
        }
        let page = scope.rect.clamp(obs.w, obs.h);
        if page.w() < 120 || page.h() < 60 {
            return Ok(Vec::new());
        }
        // The page's text lines: bands of ink across the page area (the page's
        // own background, not the window's — a maximised browser window is mostly
        // page, and the tab bar's colour would hide the lines).
        let bg = region_color(px, page);
        // The page's coloured bars (a navigation bar, a header, a footer) are
        // backgrounds of their own: their text is read against the bar's fill
        // below, never as part of the page's bands (to the paper the whole bar
        // is ink, and its gaps read as letters). The runs of rows off the
        // paper are scanned once: the bars and the hero bands are both read
        // from them.
        let runs = off_paper_runs(px, page, bg);
        let bars = color_bars_of(px, page, bg, &runs);
        let in_bar = |b: Rect| -> bool {
            bars.iter().any(|bar| {
                let is = b.intersection(bar);
                is.area() * 2 >= b.area()
            })
        };
        let mut bands = page_text_bands(px, page, bg);
        if bands.is_empty() {
            bands = Vec::new();
        }
        let vocab = s.words();
        let mut out: Vec<Evidence> = Vec::new();
        // The bars first: a navigation bar's items are what a request about the
        // page names, and the page's own rows are many and slow to read.
        for (i, bar) in bars.iter().enumerate() {
            if ctx.is_done() {
                return Ok(out);
            }
            if i >= 3 {
                break; // the top bars are what is looked at; a page can have many coloured sections
            }
            probe_bar(ctx, obs, px, page, *bar, bg, &vocab, &mut out);
        }
        // The page's rows are read from the top down within a budget: a long
        // text page has hundreds of labels, and a request about the page names
        // what is near the top far more often than what is far down it.
        let mut bud = RowBudget {
            deadline: std::time::Instant::now() + PAGE_TEXT_BUDGET,
            ..Default::default()
        };
        for band in &bands {
            if ctx.is_done() {
                return Ok(out);
            }
            if band.h() < 6 || in_bar(*band) {
                continue;
            }
            if (bud.read >= PAGE_ROW_BUDGET && bud.link_rows >= PAGE_LINK_ROW_BUDGET)
                || std::time::Instant::now() > bud.deadline
            {
                break; // the page is long: the top rows and the links are what is looked at
            }
            read_band_rows(
                ctx, obs, px, page, *band, bg, false, &vocab, &mut bud, &mut out,
            )?;
        }
        // The page's hero bands — a large coloured block (a hero banner: a big
        // coloured section with the page's heading, a paragraph and its
        // prominent button inside it, often beside a picture) are read the way
        // the page's own rows are, against the block's fill: the button drawn
        // inside it is a page button named by the words written on it.
        for hb in hero_blocks_of(px, bg, &runs) {
            if ctx.is_done() {
                return Ok(out);
            }
            probe_hero(ctx, obs, px, page, &hb, &vocab, &mut out);
        }
        Ok(out)
    }
}

/// How much of a page's rows one pass reads and how many elements it has
/// made: the top rows and the links are what is looked at, and a long page (a
/// search engine's results, a release list) has hundreds.
pub struct RowBudget {
    pub read: i32,
    pub read_chars: i32,
    pub link_rows: i32,
    pub text_blocks: i32,
    /// Visual lines of links already counted.
    pub link_row_y: std::collections::HashSet<i32>,
    pub deadline: std::time::Instant,
}

impl Default for RowBudget {
    fn default() -> Self {
        RowBudget {
            read: 0,
            read_chars: 0,
            link_rows: 0,
            text_blocks: 0,
            link_row_y: std::collections::HashSet::new(),
            deadline: std::time::Instant::now(),
        }
    }
}

/// Reads one band of a page's rows — a run of rows carrying ink: the filled
/// boxes that are its buttons, the words coloured like a link, and the row of
/// text as a block. `bg` is the colour the band is written on: the page's
/// paper, or the fill of the coloured block the band lies in (a bar, a
/// hero).
#[allow(clippy::too_many_arguments)]
pub(crate) fn read_band_rows(
    ctx: &Ctx,
    obs: &Observation,
    px: &Pixels,
    page: Rect,
    band: Rect,
    bg: Rgb,
    on_fill: bool,
    vocab: &Vocab,
    bud: &mut RowBudget,
    out: &mut Vec<Evidence>,
) -> anyhow::Result<()> {
    let rows = if on_fill {
        page_band_rows_on(px, band, bg, vocab)
    } else {
        page_band_rows(px, band, bg, vocab)
    };
    let graph = obs.space().map(|s| s.graph());
    let mut row_texts: Vec<String> = Vec::new();
    struct WordBox {
        rect: Rect,
        text: String,
    }
    let mut word_boxes: Vec<WordBox> = Vec::new();
    let mut block_rect = Rect::default();
    for row in &rows {
        if ctx.is_done() {
            return Ok(());
        }
        if row.box_ {
            // A filled box of the page (a button): its label is written on
            // the box's own fill colour, not on the page's paper, so it is
            // read against that fill and the box is what is clicked.
            if row.label.is_empty() {
                continue;
            }
            if bud.read >= PAGE_ROW_BUDGET || bud.read_chars >= PAGE_TEXT_CHAR_BUDGET {
                continue;
            }
            bud.read += 1;
            bud.read_chars += row.label.chars().count() as i32;
            let cc = nearest_color_family(row.bg);
            out.push(Evidence {
                concept_id: "web.page.button".to_string(),
                prober_id: PAGE_TEXT_PROBER_ID.to_string(),
                conf: 0.84,
                rect: row.rect,
                at: chrono::Utc::now(),
                details: [
                    ("text".to_string(), json!(row.label)),
                    ("word".to_string(), json!(row.label)),
                    ("line".to_string(), json!(row.label)),
                    ("row".to_string(), json!(row.label)),
                    ("color".to_string(), json!(cc)),
                    (
                        "fill".to_string(),
                        json!([row.bg.r as i32, row.bg.g as i32, row.bg.b as i32]),
                    ),
                    ("contentRect".to_string(), rect_details(row.rect)),
                    (
                        "note".to_string(),
                        json!("a button on the page (a filled box with a label)"),
                    ),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            });
            row_texts.push(row.label.clone());
            block_rect = union_rect(block_rect, row.rect);
            continue;
        }
        // A row without link-coloured ink is read while the top text
        // budget lasts; a row that carries link-coloured ink is read
        // wherever it lies on the page (a search engine's results start
        // below its search box, tabs and banners).
        let has_link = row_has_link_ink(px, row.rect, bg);
        if has_link {
            // One visual line of the page is one row of links: a table row
            // carries many link cells ("[tarball] [pgp] [patch] [view diff]
            // [browse] [changelog]") and the budget counts rows of the page,
            // not cells — the rows are read column by column, so the line's
            // other cells may come later.
            let (_, cy) = row.rect.center();
            let mut known = false;
            for y in &bud.link_row_y {
                if abs64(*y - cy) <= 6.max(row.rect.h() / 2) {
                    known = true;
                    break;
                }
            }
            if !known {
                if bud.link_rows >= PAGE_LINK_ROW_BUDGET {
                    continue;
                }
                bud.link_rows += 1;
                bud.link_row_y.insert(cy);
            }
        } else {
            if bud.read >= PAGE_ROW_BUDGET || bud.read_chars >= PAGE_TEXT_CHAR_BUDGET {
                continue;
            }
            bud.read += 1;
        }
        let rd = read_line(px, row.rect, Some(vocab));
        if !has_link {
            bud.read_chars += rd.text.chars().count() as i32;
        }
        let txt = rd.text.trim().to_string();
        if txt.is_empty() {
            continue;
        }
        row_texts.push(txt);
        block_rect = union_rect(block_rect, row.rect);
        for w in &rd.words {
            let r = word_rect(w);
            if r.area() == 0 {
                continue;
            }
            let sb: String = w.iter().map(|it| it.s.best).collect();
            word_boxes.push(WordBox { rect: r, text: sb });
        }
    }
    if row_texts.is_empty() {
        return Ok(());
    }
    let row_text = row_texts.join(" ");
    // The row as a block of page text: where it is and what it says (the
    // top rows of the page are what is looked at: a page has hundreds).
    let row_rect = block_rect.pad(2);
    if row_rect.area() > 0 && bud.text_blocks < 8 {
        bud.text_blocks += 1;
        out.push(Evidence {
            concept_id: "web.page.text-block".to_string(),
            prober_id: PAGE_TEXT_PROBER_ID.to_string(),
            conf: 0.62,
            rect: row_rect,
            at: chrono::Utc::now(),
            details: [
                ("text".to_string(), json!(row_text)),
                ("line".to_string(), json!(row_text)),
                ("words".to_string(), json!(word_boxes.len())),
                ("contentRect".to_string(), rect_details(row_rect)),
                ("note".to_string(), json!("a row of text on the page")),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        });
    }
    // One visual row of the band: the words on the same line (a table's
    // row, one line of a list) are what a link's neighbours name — not
    // every row the band holds ("6.1.197" names the link on ITS row, not
    // the tarball of the row above).
    let row_of = |wb: &WordBox| -> String {
        let (_, cy) = wb.rect.center();
        let mut parts: Vec<String> = Vec::new();
        for o in &word_boxes {
            let (_, oy) = o.rect.center();
            if abs64(oy - cy) <= 6.max(wb.rect.h() / 2) {
                parts.push(o.text.clone());
            }
        }
        parts.join(" ")
    };
    for wb in &word_boxes {
        let word: String = wb
            .text
            .trim_matches(|c: char| "()[]{}<>.,;:!?'\"".contains(c))
            .to_string();
        if word.chars().count() < 3 {
            continue;
        }
        let mut line_text = row_of(wb);
        if line_text.trim().is_empty() {
            line_text = row_text.clone();
        }
        // A word written on a filled box of its own colour is a button of
        // the page: the box is what is clicked, and its label names it.
        if let Some((box_, fill)) = button_around(px, wb.rect, bg, page) {
            let cc = nearest_color_family(fill);
            let mut label = read_button_label(px, box_, fill, vocab);
            if label.is_empty() {
                label = word.clone();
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
                    ("line".to_string(), json!(line_text)),
                    ("row".to_string(), json!(line_text)),
                    ("color".to_string(), json!(cc)),
                    (
                        "fill".to_string(),
                        json!([fill.r as i32, fill.g as i32, fill.b as i32]),
                    ),
                    ("contentRect".to_string(), rect_details(box_)),
                    (
                        "note".to_string(),
                        json!("a button on the page (a filled box with a label)"),
                    ),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            });
            continue;
        }
        if !link_coloured(px, wb.rect, bg) {
            continue;
        }
        let rect = wb.rect.pad(3).clamp(obs.w, obs.h);
        // A link that names a file (an archive: "tarball", "tar.xz", "zip")
        // is a download link: it is the more credible candidate to act on.
        let isfile = word_names_file(graph.map(|g| g.as_ref()), &word);
        let conf = if isfile { 0.87 } else { 0.82 };
        // A heading-sized link is a result title (a search engine's
        // results, a page's headings): the tall ink tells it from the
        // navigation and the small links beside a paragraph (a 12-13 px
        // UI font with its descenders is 13 px of ink at most; a result
        // title's ink is 15 px or more).
        let heading = wb.rect.h() >= 14;
        out.push(Evidence {
            concept_id: "web.page.link".to_string(),
            prober_id: PAGE_TEXT_PROBER_ID.to_string(),
            conf,
            rect,
            at: chrono::Utc::now(),
            details: [
                ("text".to_string(), json!(wb.text)),
                ("word".to_string(), json!(word)),
                ("line".to_string(), json!(line_text)),
                ("row".to_string(), json!(line_text)),
                ("file".to_string(), json!(isfile)),
                ("heading".to_string(), json!(heading)),
                ("contentRect".to_string(), rect_details(wb.rect)),
                (
                    "note".to_string(),
                    json!("a link on the page (a word coloured like a link)"),
                ),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        });
    }
    Ok(())
}

/// Reads one hero band of the page: a large coloured block whose text is
/// written against the block's own fill. The block is read row by row the way
/// the page's own rows are — its pieces (a heading, a paragraph, the
/// prominent button drawn inside it) are cut by its columns and rows — so a
/// button is a filled box of its own colour with its label read against that
/// fill, whatever the block holds beside it (a picture, a logo, a column of
/// text).
#[allow(clippy::too_many_arguments)]
pub(crate) fn probe_hero(
    ctx: &Ctx,
    obs: &Observation,
    px: &Pixels,
    page: Rect,
    hb: &HeroBlock,
    vocab: &Vocab,
    out: &mut Vec<Evidence>,
) {
    if hb.rect.is_empty() || hb.rect.h() < 6 {
        return;
    }
    let mut bud = RowBudget {
        deadline: std::time::Instant::now() + HERO_TEXT_BUDGET,
        ..Default::default()
    };
    for band in page_text_bands(px, hb.rect, hb.fill) {
        if ctx.is_done() || std::time::Instant::now() > bud.deadline {
            return;
        }
        if band.h() < 6 {
            continue;
        }
        if read_band_rows(
            ctx, obs, px, page, band, hb.fill, true, vocab, &mut bud, out,
        )
        .is_err()
        {
            return;
        }
    }
}

/// One piece of a page's row band: a line of text read on its own background,
/// or a filled box of the page (a button) with the label written on its fill.
#[derive(Clone, Debug, Default)]
pub struct PageRow {
    pub rect: Rect,
    pub bg: Rgb,
    pub box_: bool,
    pub label: String,
}

/// Cuts one band of the page's rows into its pieces. A row of a wide window
/// holds several separate things — a row of buttons, the columns of a
/// paragraph, the items of a navigation bar — so each is read on its own and
/// a label never spans the whole row. The font size is measured from the
/// line's own ink (its x-height band) first: the gaps that separate the
/// pieces and the width a piece may have follow from it.
pub fn page_band_rows(px: &Pixels, band: Rect, page_bg: Rgb, vocab: &Vocab) -> Vec<PageRow> {
    let band = band.clamp(px.obs().w, px.obs().h);
    if band.w() < 4 || band.h() < 4 {
        return Vec::new();
    }
    page_band_rows_on(px, band, band_background(px, band, page_bg), vocab)
}

/// Cuts one band of rows into its pieces on a known background: the page's
/// paper, or the fill of the coloured block the band lies in (a hero band).
/// The background is never switched to the band's own dominant colour here: a
/// band that is one big button on a hero would otherwise be read on the
/// button's own fill and its box lost.
pub fn page_band_rows_on(px: &Pixels, band: Rect, bg: Rgb, vocab: &Vocab) -> Vec<PageRow> {
    let band = band.clamp(px.obs().w, px.obs().h);
    if band.w() < 4 || band.h() < 4 {
        return Vec::new();
    }
    let sp = px.band_profile(band, bg, 60);
    let segs = px.segments(&sp, 0);
    let mut out: Vec<PageRow> = Vec::new();
    let mut text_segs: Vec<Segment> = Vec::new();
    for sg in segs {
        if let Some((box_, fill)) = button_segment(px, &sg, bg, band) {
            out.push(PageRow {
                rect: box_,
                bg: fill,
                box_: true,
                label: read_button_label(px, box_, fill, vocab),
            });
            continue;
        }
        text_segs.push(sg);
    }
    if text_segs.is_empty() {
        return out;
    }
    let lh = page_line_height(px, &text_segs, bg);
    // Column runs: the pieces that belong together (the words of a heading,
    // a column of a paragraph). A gap wider than two line heights is a gutter
    // between the page's columns, not a word gap.
    let split = 10.max(2 * lh);
    let mut runs: Vec<Vec<Segment>> = Vec::new();
    for sg in &text_segs {
        if let Some(last_run) = runs.last_mut()
            && let Some(last) = last_run.last()
            && sg.x0 - last.x1 - 1 <= split
        {
            last_run.push(sg.clone());
            continue;
        }
        runs.push(vec![sg.clone()]);
    }
    // The band's vertical rules (a table's border, a frame): ink on almost
    // every row of the band. They are no text and must not make every row
    // look inky (a bordered table read as one tall block).
    let rule = band_rule_cols(px, band, bg);
    for run in &runs {
        let mut x0 = run[0].x0;
        let mut x1 = run[0].x1;
        for sg in run {
            x0 = x0.min(sg.x0);
            x1 = x1.max(sg.x1);
        }
        for line in page_run_lines(px, x0, x1, band.y0, band.y1, bg, lh, &rule, band.x0) {
            // A line that is a filled box of its own colour with a label
            // written on it is a button of the page — a hero band's
            // prominent button, which stands taller than the text around it
            // and is no segment of its own in a band that holds a whole
            // column of text: its label is read against the box's fill, not
            // against the band (the box is ink to the band).
            if let Some(fill) = line_filled_box(px, line, bg) {
                out.push(PageRow {
                    rect: line,
                    bg: fill,
                    box_: true,
                    label: read_button_label(px, line, fill, vocab),
                });
                continue;
            }
            out.push(PageRow {
                rect: line,
                bg,
                ..Default::default()
            });
        }
    }
    out
}

/// Marks the columns of a band that carry ink on nearly every row: the
/// border of a table or a frame around it. A band shorter than two lines
/// keeps none (a single line's glyph stems are ink on most of its rows).
pub fn band_rule_cols(px: &Pixels, band: Rect, bg: Rgb) -> Vec<bool> {
    let w = band.w();
    let mut out = vec![false; w.max(0) as usize];
    if w <= 0 || band.h() < 40 {
        return out;
    }
    // Row-major: the ink count of every column of the band over its rows.
    let mut counts = vec![0i32; w as usize];
    let scan = PxScan::new(px);
    let in_frame =
        band.x0 >= 0 && band.y0 >= 0 && band.x1 <= px.obs().w && band.y1 <= px.obs().h;
    match scan.rows().filter(|_| in_frame) {
        Some(frame) => {
            let sw = px.obs().w as usize;
            for y in band.y0..band.y1 {
                let row = y as usize * sw + band.x0 as usize;
                for (j, cnt) in counts.iter_mut().enumerate() {
                    if dist(frame[row + j], bg) > 60 {
                        *cnt += 1;
                    }
                }
            }
            scan.add_reads((band.w() * band.h()) as usize);
        }
        None => {
            for y in band.y0..band.y1 {
                for (j, cnt) in counts.iter_mut().enumerate() {
                    if dist(px.at(band.x0 + j as i32, y), bg) > 60 {
                        *cnt += 1;
                    }
                }
            }
        }
    }
    for j in 0..w {
        let x = band.x0 + j;
        // The middle row of the band is inside any rule that spans it (the
        // band's edges may be a horizontal rule across the page).
        if counts[j as usize] * 10 >= band.h() * 9
            && narrow_ink(px, x, band.y0 + band.h() / 2, bg, 60)
        {
            out[j as usize] = true;
        }
    }
    out
}

/// The colour a band of the page is written on: the band's own dominant
/// colour when the band is a filled strip of its own (a coloured navigation
/// bar, a header), else the page's paper.
pub fn band_background(px: &Pixels, band: Rect, page_bg: Rgb) -> Rgb {
    let band = band.clamp(px.obs().w, px.obs().h);
    if band.w() < 4 || band.h() < 4 {
        return page_bg;
    }
    let dom = region_color(px, band);
    if dist(dom, page_bg) <= 30 {
        return page_bg;
    }
    // The strip's colour must cover most of the band: a few coloured buttons
    // on the paper do not make the paper the buttons' colour.
    let mut n = 0;
    let mut hit = 0;
    let scan = PxScan::new(px);
    for j in 0..6 {
        let y = band.y0 + (2 * j + 1) * band.h() / 12;
        for i in 0..24 {
            let x = band.x0 + (2 * i + 1) * band.w() / 48;
            n += 1;
            if dist(scan.at(x, y), dom) <= 26 {
                hit += 1;
            }
        }
    }
    if n > 0 && hit * 100 >= n * 60 {
        return dom;
    }
    page_bg
}

/// The height of one line of the band's text, measured from the ink rows of
/// its segments: the commonest run of ink rows is the x-height band of the
/// line (the body of its lowercase letters, or the capitals of a heading).
/// The icons and pictures beside a line have tall runs and do not count.
pub fn page_line_height(px: &Pixels, segs: &[Segment], bg: Rgb) -> i32 {
    let mut counts: std::collections::HashMap<i32, i32> = std::collections::HashMap::new();
    for sg in segs {
        for h in segment_row_runs(px, sg.x0, sg.x1 + 1, sg.y_min, sg.y_max + 1, bg) {
            if (4..=40).contains(&h) {
                *counts.entry(h).or_insert(0) += 1;
            }
        }
    }
    if counts.is_empty() {
        return 12;
    }
    let mut best = 12;
    let mut best_n = 0;
    for (h, n) in &counts {
        if *n > best_n || (*n == best_n && *h > best) {
            best = *h;
            best_n = *n;
        }
    }
    best
}

/// The heights of the runs of ink rows inside a box: one per line of text the
/// box holds (a glyph cluster is one line; a column of a paragraph as many
/// lines as it has).
pub fn segment_row_runs(px: &Pixels, x0: i32, x1: i32, y0: i32, y1: i32, bg: Rgb) -> Vec<i32> {
    let x0 = 0.max(x0);
    let x1 = px.obs().w.min(x1);
    let y0 = 0.max(y0);
    let y1 = px.obs().h.min(y1);
    if x1 <= x0 || y1 <= y0 {
        return Vec::new();
    }
    let mut out: Vec<i32> = Vec::new();
    let mut start = -1;
    let scan = PxScan::new(px);
    let frame = scan.rows();
    let sw = px.obs().w as usize;
    for y in y0..y1 {
        let ink = match frame {
            Some(frame) => {
                let row = y as usize * sw;
                frame[row + x0 as usize..row + x1 as usize]
                    .iter()
                    .any(|c| dist(*c, bg) > 60)
            }
            None => (x0..x1).any(|x| dist(px.at(x, y), bg) > 60),
        };
        if ink {
            if start < 0 {
                start = y;
            }
            continue;
        }
        if start >= 0 {
            out.push(y - start);
            start = -1;
        }
    }
    if frame.is_some() {
        scan.add_reads(((x1 - x0) * (y1 - y0)) as usize);
    }
    if start >= 0 {
        out.push(y1 - start);
    }
    out
}

/// Cuts one column run of a band into the lines of text it holds: a line is a
/// run of rows carrying ink, tightened to its own ink; the icons and pictures
/// beside a paragraph are tall runs and are not text. A line wider than the
/// row's cap is cut into word-sized chunks.
#[allow(clippy::too_many_arguments)]
pub fn page_run_lines(
    px: &Pixels,
    x0: i32,
    x1: i32,
    y0: i32,
    y1: i32,
    bg: Rgb,
    lh: i32,
    rule: &[bool],
    rule_x0: i32,
) -> Vec<Rect> {
    let x0 = 0.max(x0);
    let x1 = (px.obs().w - 1).min(x1);
    let y0 = 0.max(y0);
    let y1 = px.obs().h.min(y1);
    if x1 < x0 || y1 <= y0 {
        return Vec::new();
    }
    let scan = PxScan::new(px);
    let is_rule = |x: i32| -> bool {
        if rule.is_empty() {
            return false;
        }
        let i = x - rule_x0;
        i >= 0 && (i as usize) < rule.len() && rule[i as usize]
    };
    let row_has_ink = |y: i32| -> bool {
        for x in x0..=x1 {
            if is_rule(x) {
                continue;
            }
            if dist(scan.at(x, y), bg) > 60 {
                return true;
            }
        }
        false
    };
    let mut out: Vec<Rect> = Vec::new();
    let add = |ya: i32, yb: i32, out: &mut Vec<Rect>| {
        let h = yb - ya;
        if h < 4 || h > 48 {
            return;
        }
        let mut lx0 = x1;
        let mut lx1 = x0;
        for y in ya..yb {
            for x in x0..=x1 {
                if is_rule(x) {
                    continue;
                }
                if dist(scan.at(x, y), bg) > 60 {
                    lx0 = lx0.min(x);
                    lx1 = lx1.max(x);
                }
            }
        }
        if lx1 <= lx0 {
            return;
        }
        let line = Rect::new(lx0, ya, lx1 + 1, yb);
        out.extend(page_line_chunks(px, line, bg, lh, rule, rule_x0));
    };
    let mut start = -1;
    for y in y0..y1 {
        if row_has_ink(y) {
            if start < 0 {
                start = y;
            }
            continue;
        }
        if start >= 0 {
            add(start, y, &mut out);
            start = -1;
        }
    }
    if start >= 0 {
        add(start, y1, &mut out);
    }
    out
}

/// Cuts a wide line of the page's text at its word gaps into chunks no wider
/// than a small multiple of the line's height: at a wide window one line can
/// span the screen, and the letter reader reads a word-sized line (a few
/// words) — a screen-wide one it reads poorly.
pub fn page_line_chunks(
    px: &Pixels,
    line: Rect,
    bg: Rgb,
    lh: i32,
    rule: &[bool],
    rule_x0: i32,
) -> Vec<Rect> {
    let line = line.clamp(px.obs().w, px.obs().h);
    let w = line.w();
    let h = line.h();
    if w <= 0 || h <= 0 {
        return Vec::new();
    }
    // The cap is a multiple of the text's own size (the line height measured
    // from its ink rows), not of the band: a tall band around small text must
    // not let a chunk grow with the band.
    let lh = if lh <= 0 { h } else { lh };
    let cap_w = 200.max(14 * lh);
    if w <= cap_w {
        return vec![line];
    }
    let is_rule = |x: i32| -> bool {
        if rule.is_empty() {
            return false;
        }
        let i = x - rule_x0;
        i >= 0 && (i as usize) < rule.len() && rule[i as usize]
    };
    // Row-major: a column is inked when any of the line's rows is ink in it.
    let mut inked = vec![false; w as usize];
    let scan = PxScan::new(px);
    for y in line.y0..line.y1 {
        for x in 0..w {
            if inked[x as usize] || is_rule(line.x0 + x) {
                continue;
            }
            if dist(scan.at(line.x0 + x, y), bg) > 60 {
                inked[x as usize] = true;
            }
        }
    }
    // Word gaps: blank column runs as wide as a space (not the kerning
    // between two letters).
    let gap_word = 3.max(h / 3);
    let mut cuts: Vec<(i32, i32)> = Vec::new();
    let mut x = 0;
    while x < w {
        if inked[x as usize] {
            x += 1;
            continue;
        }
        let s = x;
        while x < w && !inked[x as usize] {
            x += 1;
        }
        if x - s >= gap_word {
            cuts.push((s, x));
        }
    }
    let mut out: Vec<Rect> = Vec::new();
    let chunk = |a: i32, b: i32, out: &mut Vec<Rect>| {
        let mut a = a;
        let mut b = b;
        while a < b && !inked[a as usize] {
            a += 1;
        }
        while b > a && !inked[(b - 1) as usize] {
            b -= 1;
        }
        if b > a {
            out.push(Rect::new(line.x0 + a, line.y0, line.x0 + b, line.y1));
        }
    };
    let mut start = 0;
    loop {
        let mut end = w;
        while end > start && !inked[(end - 1) as usize] {
            end -= 1;
        }
        if end - start <= cap_w {
            chunk(start, end, &mut out);
            break;
        }
        // The last word gap that still fits inside the cap: a chunk is cut
        // between words, never inside one.
        let mut cut_at = -1;
        for c in &cuts {
            if c.0 <= start {
                continue;
            }
            if c.0 - start > cap_w {
                break;
            }
            cut_at = c.0;
        }
        if cut_at <= start {
            // A single word (or a run without a word gap) wider than the
            // cap: cut it at the cap, in a blank column when one is near.
            cut_at = start + cap_w;
            while cut_at > start && inked[(cut_at - 1) as usize] {
                cut_at -= 1;
            }
            if cut_at <= start {
                cut_at = start + cap_w;
            }
        }
        chunk(start, cut_at, &mut out);
        start = cut_at;
    }
    out
}

/// Reports whether one line of a band is a filled box of its own colour — a
/// button drawn on the page's paper or on a coloured block (a hero's
/// "Download Python 3.15.3" button): the box's fill covers most of the line's
/// rectangle and its corners are the fill too (a rounded corner is a blend of
/// the fill and the background, looked at a little inside the box). Its label
/// is then read against the box's own fill, not against the band.
pub fn line_filled_box(px: &Pixels, r: Rect, bg: Rgb) -> Option<Rgb> {
    let r = r.clamp(px.obs().w, px.obs().h);
    if r.w() < 16 || r.h() < 12 || r.h() > 96 || r.w() > 520 {
        return None;
    }
    let scan = PxScan::new(px);
    let mut samples: Vec<Rgb> = Vec::new();
    for j in 0..4 {
        let y = r.y0 + (2 * j + 1) * r.h() / 8;
        for i in 0..6 {
            let x = r.x0 + (2 * i + 1) * r.w() / 12;
            let c = scan.at(x, y);
            if dist(c, bg) > 30 {
                samples.push(c);
            }
        }
    }
    if samples.len() < 4 {
        return None;
    }
    let fill = dominant_of(&samples, 26).color;
    if dist(fill, bg) <= 30 {
        return None;
    }
    if fill_share(px, r, |c| dist(c, fill) <= 26) < 0.6 {
        return None;
    }
    let inset = 3.max(r.w().min(r.h()) / 8);
    let mut ok = 0;
    for q in [
        (r.x0 + inset, r.y0 + inset),
        (r.x1 - 1 - inset, r.y0 + inset),
        (r.x0 + inset, r.y1 - 1 - inset),
        (r.x1 - 1 - inset, r.y1 - 1 - inset),
    ] {
        if dist(scan.at(q.0, q.1), fill) <= 60 {
            ok += 1;
        }
    }
    if ok >= 3 { Some(fill) } else { None }
}

/// Reports whether one segment of a band is a filled box of the page — a
/// button: a solid rectangle of a colour that is not the band's background
/// (the page's paper or a coloured bar), of button size, whose corners carry
/// its fill.
pub fn button_segment(px: &Pixels, sg: &Segment, bg: Rgb, area: Rect) -> Option<(Rect, Rgb)> {
    let r = Rect::new(sg.x0, sg.y_min, sg.x1 + 1, sg.y_max + 1).clamp(px.obs().w, px.obs().h);
    if r.w() < 16 || r.h() < 10 || r.w() > 520 || r.h() > 120 {
        return None;
    }
    if area.x0 > r.x0 || area.x1 < r.x1 || area.y0 > r.y0 || area.y1 < r.y1 {
        return None;
    }
    let scan = PxScan::new(px);
    let mut samples: Vec<Rgb> = Vec::new();
    for j in 0..4 {
        let y = r.y0 + (2 * j + 1) * r.h() / 8;
        for i in 0..6 {
            let x = r.x0 + (2 * i + 1) * r.w() / 12;
            let c = scan.at(x, y);
            if dist(c, bg) > 30 {
                samples.push(c);
            }
        }
    }
    if samples.len() < 4 {
        return None;
    }
    let fill = dominant_of(&samples, 26).color;
    if dist(fill, bg) <= 30 {
        return None;
    }
    let same = |c: Rgb| dist(c, fill) <= 26;
    // The fill covers most of the box with the label's ink on top of it: a
    // bold heading's letters (the "FS" of "ZFS" is dark ink on paper with the
    // paper showing between the letters) are ink, not a filled box — their
    // colour fills only half of their box and the paper the rest.
    if fill_share(px, r, same) < 0.6 {
        return None;
    }
    // The corners are looked at a little inside the box (a rounded corner is
    // a blend of the fill and the background) and within a wider tolerance:
    // a square and a rounded filled box both pass, paper between letters does
    // not (the fill share above has already said the box is filled).
    let inset = 2.max(r.w().min(r.h()) / 8);
    let mut ok = 0;
    for q in [
        (r.x0 + inset, r.y0 + inset),
        (r.x1 - 1 - inset, r.y0 + inset),
        (r.x0 + inset, r.y1 - 1 - inset),
        (r.x1 - 1 - inset, r.y1 - 1 - inset),
    ] {
        if dist(scan.at(q.0, q.1), fill) <= 60 {
            ok += 1;
        }
    }
    if ok < 3 {
        return None;
    }
    Some((r, fill))
}

/// Reports whether a word sits inside a filled box of its own colour — a
/// button on a page: a filled rectangle (a shade that is not the page's
/// paper) with the word written on it. Returns the box and its fill colour.
pub fn button_around(px: &Pixels, word: Rect, bg: Rgb, page: Rect) -> Option<(Rect, Rgb)> {
    let word = word.clamp(px.obs().w, px.obs().h);
    if word.w() < 6 || word.h() < 5 {
        return None;
    }
    let (wmx, _) = word.center();
    let mid_y = word.y0 + word.h() / 2;
    let probes = [
        (wmx, word.y0 - 3),
        (wmx, word.y1 + 2),
        (word.x0 - 3, mid_y),
        (word.x1 + 2, mid_y),
        (wmx, word.y0 - 5),
        (wmx, word.y1 + 4),
        (word.x0 - 5, mid_y),
        (word.x1 + 4, mid_y),
    ];
    let scan = PxScan::new(px);
    let mut found: Option<(Rgb, i32, i32)> = None;
    for q in probes {
        if !page.contains_point(q.0, q.1) {
            continue;
        }
        let c = scan.at(q.0, q.1);
        if dist(c, bg) > 30 {
            found = Some((c, q.0, q.1));
            break;
        }
    }
    let (fill, fx, fy) = found?;
    let same = |c: Rgb| dist(c, fill) <= 26;
    let box_ = grow_filled_box(px, page, fx, fy, &same);
    if box_.w() < word.w() + 6 || box_.h() < word.h() + 4 {
        return None;
    }
    if box_.w() > 520 || box_.h() > 120 {
        return None;
    }
    if !box_.contains_rect(&word) {
        return None;
    }
    // The box is filled, not an outline: the fill covers a real share of it
    // (the label's ink is the rest).
    if fill_share(px, box_, same) < 0.35 {
        return None;
    }
    // Its corners are the fill colour too (a rounded or square filled box).
    for q in [
        (box_.x0 + 1, box_.y0 + 1),
        (box_.x1 - 2, box_.y0 + 1),
        (box_.x0 + 1, box_.y1 - 2),
        (box_.x1 - 2, box_.y1 - 2),
    ] {
        if !same(scan.at(q.0, q.1)) {
            return None;
        }
    }
    Some((box_, fill))
}

/// Reads the label written inside a button: the label's ink on the button's
/// own fill (a filled box is a background of its own — read against the
/// page's paper the whole box is ink). The inner part of the box (clear of
/// its border) is taken, the label's ink found against the fill, and that box
/// read as a line.
pub fn read_button_label(px: &Pixels, box_: Rect, fill: Rgb, vocab: &Vocab) -> String {
    let tbox = button_ink_box(px, box_, fill);
    if tbox.is_empty() {
        return String::new();
    }
    // The label's own ink box and that box with a margin around it are both
    // read: the margin gives a small label the background around its glyphs,
    // but a box's own edge inside the margin (a rounded corner, a shaded
    // fill) can mislead the reader — the label is the surer reading of the
    // two ("Download Python 3.15.3" on the yellow button of a hero is read
    // right on the ink box and garbled with the margin).
    let mut rd = read_line(px, tbox, Some(vocab));
    let padded = read_line(px, tbox.pad(3), Some(vocab));
    if !padded.text.is_empty() && (rd.text.trim().is_empty() || padded.score > rd.score) {
        rd = padded;
    }
    rd.text.trim().to_string()
}

/// The box of a button's label: the extent of the pixels inside the button
/// (clear of its border) that differ from its fill.
pub fn button_ink_box(px: &Pixels, box_: Rect, fill: Rgb) -> Rect {
    let mut inner = box_.pad(-5);
    if inner.w() < 8 || inner.h() < 5 {
        inner = box_.pad(-2);
    }
    if inner.w() < 4 || inner.h() < 4 {
        return Rect::default();
    }
    let (mut x0, mut y0, mut x1, mut y1) = (inner.x1, inner.y1, inner.x0, inner.y0);
    let mut n = 0;
    let scan = PxScan::new(px);
    for y in inner.y0..inner.y1 {
        for x in inner.x0..inner.x1 {
            if dist(scan.at(x, y), fill) > 45 {
                n += 1;
                if x < x0 {
                    x0 = x;
                }
                if x > x1 {
                    x1 = x;
                }
                if y < y0 {
                    y0 = y;
                }
                if y > y1 {
                    y1 = y;
                }
            }
        }
    }
    if n < 4 {
        return Rect::default();
    }
    Rect::new(x0, y0, x1 + 1, y1 + 1)
}

/// Grows the filled box of one colour around a point inside it: the run of
/// that colour on its row, then its height at a column inside the run, then
/// the run again at the top row (clear of the label's ink) and the height at
/// its edge.
pub fn grow_filled_box(
    px: &Pixels,
    area: Rect,
    x: i32,
    y: i32,
    same: &dyn Fn(Rgb) -> bool,
) -> Rect {
    const MAX_W: i32 = 520;
    const MAX_H: i32 = 140;
    let scan = PxScan::new(px);
    let mut lx = x;
    let mut rx = x;
    while lx - 1 >= area.x0 && x - lx < MAX_W && same(scan.at(lx - 1, y)) {
        lx -= 1;
    }
    while rx + 1 < area.x1 && rx - x < MAX_W && same(scan.at(rx + 1, y)) {
        rx += 1;
    }
    let cx = (lx + 2).min(rx);
    let mut ty = y;
    let mut by = y;
    while ty - 1 >= area.y0 && y - ty < MAX_H && same(scan.at(cx, ty - 1)) {
        ty -= 1;
    }
    while by + 1 < area.y1 && by - y < MAX_H && same(scan.at(cx, by + 1)) {
        by += 1;
    }
    let ry = (ty + 1).min(by);
    let mut lx2 = cx;
    let mut rx2 = cx;
    while lx2 - 1 >= area.x0 && cx - lx2 < MAX_W && same(scan.at(lx2 - 1, ry)) {
        lx2 -= 1;
    }
    while rx2 + 1 < area.x1 && rx2 - cx < MAX_W && same(scan.at(rx2 + 1, ry)) {
        rx2 += 1;
    }
    let cx2 = (lx2 + 2).min(rx2);
    let mut ty2 = ry;
    let mut by2 = ry;
    while ty2 - 1 >= area.y0 && ry - ty2 < MAX_H && same(scan.at(cx2, ty2 - 1)) {
        ty2 -= 1;
    }
    while by2 + 1 < area.y1 && by2 - ry < MAX_H && same(scan.at(cx2, by2 + 1)) {
        by2 += 1;
    }
    Rect::new(lx2, ty2, rx2 + 1, by2 + 1)
}

/// The share of a grid of samples inside r that have the fill colour.
pub fn fill_share(px: &Pixels, r: Rect, same: impl Fn(Rgb) -> bool) -> f64 {
    if r.w() <= 0 || r.h() <= 0 {
        return 0.0;
    }
    let mut n = 0;
    let mut hit = 0;
    let scan = PxScan::new(px);
    for j in 0..4 {
        let y = r.y0 + (2 * j + 1) * r.h() / 8;
        for i in 0..8 {
            let x = r.x0 + (2 * i + 1) * r.w() / 16;
            n += 1;
            if same(scan.at(x, y)) {
                hit += 1;
            }
        }
    }
    if n == 0 {
        return 0.0;
    }
    hit as f64 / n as f64
}

/// The box of one word of a reading (all its glyphs).
pub fn word_rect(w: &[GlyphItem]) -> Rect {
    let mut r = Rect::default();
    for it in w {
        r = union_rect(r, it.g.rect);
    }
    r
}

/// The smallest rectangle holding both (the zero rect when one is empty).
pub fn union_rect(a: Rect, b: Rect) -> Rect {
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    Rect::new(
        a.x0.min(b.x0),
        a.y0.min(b.y0),
        a.x1.max(b.x1),
        a.y1.max(b.y1),
    )
}

// ---- Link-coloured ink and file names -------------------------------------------

/// Reports whether a word's ink is coloured like a link: the ink pixels read
/// bluer than they read red (a link is drawn in the link colour, body text in
/// the text colour).
pub fn link_coloured(px: &Pixels, r: Rect, bg: Rgb) -> bool {
    let r = r.clamp(px.obs().w, px.obs().h);
    if r.area() == 0 {
        return false;
    }
    let (mut rs, mut gs, mut bs, mut n) = (0i64, 0i64, 0i64, 0i64);
    let scan = PxScan::new(px);
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let c = scan.at(x, y);
            if dist(c, bg) <= 60 {
                continue;
            }
            rs += c.r as i64;
            gs += c.g as i64;
            bs += c.b as i64;
            n += 1;
        }
    }
    if n < 6 {
        return false;
    }
    let (ravg, gavg, bavg) = (rs / n, gs / n, bs / n);
    // A link is drawn in the link colour: blue when not yet visited, violet
    // once visited — its ink is coloured, blue over green, never grey.
    if bavg >= gavg + 10 && (bavg >= ravg + 14 || (ravg >= gavg + 12 && bavg >= ravg - 12)) {
        return true;
    }
    // A site may draw its links in an accent colour of its own: freebsd.org's
    // links are #a33, a saturated red. Ink that is clearly coloured — one
    // channel far above the other two, never the page's grey/black body
    // text — is link coloured as well.
    let mx = ravg.max(gavg.max(bavg));
    let mn = ravg.min(gavg.min(bavg));
    mx - mn >= 60 && mx <= 235
}

/// Reports whether a word names a file or an archive ("tarball", "tar.xz",
/// "zip"): a word of the graph's file concepts.
pub fn word_names_file(g: Option<&Graph>, word: &str) -> bool {
    let Some(g) = g else {
        return false;
    };
    let w = word
        .trim_matches(|c| "()[]{}<>.,;:!?'\"".contains(c))
        .to_lowercase();
    if w.len() < 3 {
        return false;
    }
    for c in g.concepts() {
        if !g.is_a(&c.id, "file") {
            continue;
        }
        for a in std::iter::once(c.name.as_str()).chain(c.aliases.iter().map(|s| s.as_str())) {
            let al = a.trim().to_lowercase();
            if al.len() < 3 || al.contains(' ') {
                continue;
            }
            if w == al || w.starts_with(&al) || al.starts_with(&w) {
                return true;
            }
        }
    }
    false
}

// ---- Acting on the page: the link the request names ------------------------------

/// Reports whether the request asks for the page to be opened in a new tab of
/// the browser ("open example.com in a new tab", "in another tab"): the way
/// focuses the address bar with Ctrl+L, and a new tab is opened first with
/// Ctrl+T.
pub fn browser_new_tab_wanted(text: &str) -> bool {
    let tokens = tokenize(&text.to_lowercase());
    let mut new_tab = false;
    let mut tab = false;
    for t in &tokens {
        match t.as_str() {
            "new" | "another" | "fresh" | "second" => new_tab = true,
            "tab" | "tabs" => tab = true,
            _ => {}
        }
    }
    new_tab && tab
}

/// Reads a way's "keys" parameter: key combinations pressed in order before
/// the text is typed (Ctrl+T opens a new tab, Ctrl+L focuses the address bar).
pub fn plan_key_sequence(params: &HashMap<String, Value>) -> Vec<String> {
    match params.get("keys") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|x| x.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

impl Runner {
    /// The request's words that pick the thing acted on: all of them but the
    /// action's own and the site's name (the site is the page shown, not what
    /// on it is picked).
    pub(crate) fn selector_words(&self) -> Vec<String> {
        if let Some(t) = self.ep_ref().target.as_deref() {
            if let Some(Value::String(sel)) = t.params.get("select") {
                if !sel.is_empty() {
                    return sel.split_whitespace().map(|s| s.to_string()).collect();
                }
            }
        }
        Vec::new()
    }

    /// Counts the selector words the instance's own text — the word it reads
    /// and the line of the page it lies on — contains; a link that names a
    /// file is a download link. The words are compared as the letter reader
    /// may have read them ("DocumentatI-on" is "documentation").
    pub(crate) fn instance_text_match(&self, inst: &Instance) -> i32 {
        let Some(anchor) = inst.anchor.as_ref() else {
            return 0;
        };
        let sel = self.selector_words();
        if sel.is_empty() {
            return 0;
        }
        let raw_hay = format!(
            "{} {} {}",
            anchor.detail_string("line"),
            anchor.detail_string("text"),
            anchor.detail_string("word")
        );
        let hay = reader_norm(&raw_hay);
        if hay.is_empty() {
            return 0;
        }
        // A versioned name ("download version 6.1.197") picks the row whose
        // version column reads that version: another version's row — even a
        // row that shares a digit with it — is never taken for it.
        let ver = requested_version(&sel);
        if !ver.is_empty() {
            let vs = row_version_score(&raw_hay, &ver);
            if vs > 0 {
                let mut n = sel.len() as i32 + 4;
                if anchor.detail_bool("file") {
                    n += 1; // the tarball of that row is the download link
                }
                return n * 100 + vs;
            }
            if row_has_other_version(&raw_hay, &ver) {
                return 0;
            }
        }
        let mut matched = vec![false; sel.len()];
        let mut n = 0i32;
        let mut direct = 0i32;
        // The selector's words in order, as one phrase, are the strongest
        // match: "hello-2.12.tar.gz" is not "hello-2.10.tar.gz" just because
        // both carry "hello" and "tar".
        let phrase = reader_norm(&sel.join(" "));
        if !phrase.is_empty() && hay.contains(&phrase) {
            n += sel.len() as i32 + 3;
        }
        let hay_words: Vec<String> = hay.split_whitespace().map(|s| s.to_string()).collect();
        for (i, w) in sel.iter().enumerate() {
            let w = reader_norm(w);
            if all_digits(&w) {
                // A version number is matched as a whole word ("12" is not "2").
                for h in &hay_words {
                    if *h == w {
                        matched[i] = true;
                        n += 1;
                        break;
                    }
                }
                continue;
            }
            if w.chars().count() >= 3 && word_read_as(&w, &hay) {
                matched[i] = true;
                n += 1;
                direct += 1;
            }
        }
        // A reliable anchor — a digit the letter reader gets right where it
        // misreads letters ("7" in "Dismiss for 7 days", "sha512" among
        // checksum links, "6.1.197") — finds the row even when the letters
        // around it are read wrong: the anchor word and the words on both
        // sides of it keep the prompt's word lengths.
        for i in anchored_tokens(&sel, &hay_words).keys() {
            let idx = *i as usize;
            if idx < matched.len() && !matched[idx] {
                matched[idx] = true;
                n += 1;
            }
        }
        if n > 0 && anchor.detail_bool("file") {
            n += 1;
        }
        // A word read as the selector reads ("amd64") beats an anchor-only
        // match ("aarch64" shares the digits 64 with "amd64"): the words the
        // reader got right decide between boxes that tie on the count.
        n * 100 + direct * 10
    }

    /// Reports whether every digit-bearing selector word (the version, "7")
    /// is on the candidate: matched as a whole word as the reader read it, or
    /// by the digit anchor (the selector's digits in order inside a word of
    /// the same length — "Dismiss for 7 days" with letters misread). A
    /// candidate whose digits are other digits ("hello-2.10" for
    /// "hello-2.12") is a different version and is never clicked in the named
    /// one's place.
    pub(crate) fn anchor_words_matched(&self, inst: &Instance) -> bool {
        let sel = self.selector_words();
        let Some(anchor) = inst.anchor.as_ref() else {
            return false;
        };
        if sel.is_empty() {
            return false;
        }
        let hay = reader_norm(&format!(
            "{} {} {}",
            anchor.detail_string("line"),
            anchor.detail_string("text"),
            anchor.detail_string("word")
        ));
        let hw: Vec<String> = hay.split_whitespace().map(|s| s.to_string()).collect();
        if hw.is_empty() {
            return false;
        }
        let anch = anchored_tokens(&sel, &hw);
        for (i, w) in sel.iter().enumerate() {
            if !has_digit(w) {
                continue;
            }
            if anch.get(&(i as i32)).copied().unwrap_or(false) {
                continue;
            }
            let want = reader_norm(w);
            let found = hw.iter().any(|h| *h == want);
            if !found {
                return false;
            }
        }
        true
    }

    /// Reports whether the instance's own text reads the selector's words in
    /// order as one phrase ("hello-2.12.tar.gz"): the exact item named, not
    /// merely some of its words.
    pub(crate) fn phrase_match(&self, inst: &Instance) -> bool {
        let Some(anchor) = inst.anchor.as_ref() else {
            return false;
        };
        let sel = self.selector_words();
        if sel.is_empty() {
            return false;
        }
        let raw_hay = format!(
            "{} {} {}",
            anchor.detail_string("line"),
            anchor.detail_string("text"),
            anchor.detail_string("word")
        );
        let ver = requested_version(&sel);
        if !ver.is_empty() && row_version_score(&raw_hay, &ver) > 0 {
            return true;
        }
        let hay = reader_norm(&raw_hay);
        let phrase = reader_norm(&sel.join(" "));
        if !phrase.is_empty() && hay.contains(&phrase) {
            return true;
        }
        // Leading action words of the selector ("download hello 2 12 tar gz")
        // are the request's verb or label, not text of the link: the rest of
        // the selector in order is the phrase.
        let mut cut = 0usize;
        while cut < sel.len() && action_words().contains(&sel[cut].to_lowercase()) {
            cut += 1;
        }
        if cut > 0 && cut < sel.len() {
            let rest = reader_norm(&sel[cut..].join(" "));
            if !rest.is_empty() && hay.contains(&rest) {
                return true;
            }
            // The reader mangles the words of a link drawn over an underline
            // ("which-2.23.tar.gz" read as "wmhich-2-23-t''r-M", the tarball's
            // "tar.gz" coming apart letter by letter) while the version's
            // digits are read right. A link whose own reading carries every
            // digit word of the name, as whole words in order, and one of its
            // words is the selector's word (read right or a letter or two
            // off) is that item: another version carries other digits
            // (which-2.25 is not 2.23).
            let own = reader_norm(&format!(
                "{} {}",
                anchor.detail_string("text"),
                anchor.detail_string("word")
            ));
            if anchored_name_match(&sel[cut..], &own) {
                return true;
            }
        }
        false
    }

    /// Scrolls the page of the browser shown down (the wheel over the page
    /// area below the toolbar), so a link below the fold can be read. It
    /// reports whether the scroll was sent.
    pub(crate) fn scroll_page_down(&mut self, ctx: &Ctx, obs: &Observation) -> bool {
        if self.deps.actuator.is_none() {
            return false;
        }
        let wins = self.browser_windows(obs);
        let Some(first) = wins.first() else {
            return false;
        };
        let mut w = first;
        for ww in &wins[1..] {
            if ww.active {
                w = ww;
            }
        }
        let cx = w.x + w.width / 2;
        let cy = w.y + w.height * 3 / 4; // in the page area, below the toolbar
        // Scroll's amount is positive UP and negative DOWN (the wheel
        // convention the rest of the engine uses: act.scroll sends -3 for
        // "scroll down", the file manager -4 down and +8 back to the top):
        // +6 here scrolled a page already at the top further up — nothing
        // moved — so a link below the fold ("which-2.23.tar.gz" 13 rows down
        // ftp.gnu.org/gnu/which/) was never reached.
        if self.deps.actuator.is_none() {
            return false;
        }
        if self.act_scroll(ctx, cx, cy, -6).is_err() {
            return false;
        }
        self.event(
            "act",
            "web.page",
            "",
            &format!(
                "scrolled the page of {:?} down to look for the named link below the fold",
                w.title
            ),
        );
        true
    }

    /// Reports whether the action clicks (or double-clicks) an element of the
    /// web page the browser shows: a link, a button, a text block of it.
    pub(crate) fn page_click(&self, res: &Resolution, inst: Option<&Instance>) -> bool {
        if let Some(inst) = inst {
            if self.s.graph().is_a(&inst.concept_id, "web.page.element") {
                return true;
            }
        }
        let g = self.s.graph();
        g.is_a(&res.act_on, "web.page.element")
            || g.is_a(&res.concept_id, "web.page.element")
            || g.is_a(&res.act_on, "web.page")
            || g.is_a(&res.concept_id, "web.page")
    }

    /// Reports whether a click on the page is a download: an act.download of
    /// a page link, or a click on a page element whose label (the request's
    /// selector or the page's own reading of it) names a download or a file.
    /// A download does not change the page; the file lands in Downloads.
    pub(crate) fn is_page_download(&self, res: &Resolution, inst: Option<&Instance>) -> bool {
        if !self.page_click(res, inst) {
            return false;
        }
        if res.action_id == "act.download" {
            return true;
        }
        if res.action_id != "act.click" && res.action_id != "act.double-click" {
            return false;
        }
        let mut words = self.selector_words();
        if let Some(inst) = inst {
            if let Some(anchor) = inst.anchor.as_ref() {
                words.push(anchor.detail_string("text"));
                words.push(anchor.detail_string("word"));
                words.push(anchor.detail_string("line"));
                if anchor.detail_bool("file") {
                    return true;
                }
            }
        }
        for w in &words {
            for f in tokenize(&w.to_lowercase()) {
                match f.as_str() {
                    "download" | "downloads" | "downloading" | "fetch" => return true,
                    _ => {}
                }
            }
        }
        false
    }
}

/// Reports whether the link's own reading (its words, as the letter reader
/// read them) carries the name a versioned selector gives: every digit word
/// of the name is a whole word of the reading, in order, and at least one of
/// the name's own words (four letters or more) is among the reading's words —
/// the same word or one the reader got a letter or two wrong ("wmhich" for
/// "which"). Other versions ("which-2.25", "hello-2.12.3") carry other digits
/// and never match.
pub fn anchored_name_match(sel_rest: &[String], own: &str) -> bool {
    let words: Vec<&str> = own.split_whitespace().collect();
    if words.is_empty() {
        return false;
    }
    let mut digits = 0;
    let mut j = 0usize;
    for s in sel_rest {
        // A version's digits are the raw selector words ("12"): readerNorm
        // folds a 1 into an i ("i2"), and the reading's own words carry the
        // same fold, so the raw word says which tokens are digits and the
        // normalized one is what is compared.
        if !all_digits(s.trim()) {
            continue;
        }
        let w = reader_norm(s);
        digits += 1;
        let mut found = false;
        while j < words.len() {
            if words[j] == w {
                found = true;
                j += 1;
                break;
            }
            j += 1;
        }
        if !found {
            return false;
        }
    }
    if digits == 0 {
        return false;
    }
    for s in sel_rest {
        if all_digits(s.trim()) || action_words().contains(&s.to_lowercase()) {
            continue;
        }
        let w = reader_norm(s);
        if w.chars().count() < 4 {
            continue;
        }
        for h in &words {
            if *h == w || word_read_as(&w, h) {
                return true;
            }
        }
    }
    false
}

/// Returns the selector words matched by an anchor: a selector word with a
/// digit ("7", "sha512", "6.1.197") read reliably in the page's words — the
/// digits the reader got are the selector's digits in order, the word has
/// nearly its length — and the selector words on both sides of it found
/// beside it on the page by their length (a misread word keeps its length).
/// The words are indexes into `sel`.
pub fn anchored_tokens(sel: &[String], hw: &[String]) -> HashMap<i32, bool> {
    let mut out: HashMap<i32, bool> = HashMap::new();
    if hw.is_empty() {
        return out;
    }
    let nsw: Vec<String> = sel.iter().map(|w| reader_norm(w)).collect();
    // A word beside the anchor is looked for within two page words of it:
    // close enough that "tarball" six words further along a row is not the
    // word the prompt wrote beside the digit.
    let span: i32 = 2;
    let ver = requested_version(sel);
    for (ai, raw) in sel.iter().enumerate() {
        let sa = anchor_digits(raw);
        if sa.is_empty() {
            continue;
        }
        for (hi, h) in hw.iter().enumerate() {
            if !anchor_word_match(raw, h) {
                continue;
            }
            // A version's anchor carries its digits whole: the reader may
            // drop one ("197" read as "i97"), never most of it — the "7"
            // left of "(kgL7]" (6.18.71 garbled) is not 197. Other anchors
            // (a checksum's "sha512" read "shmi2") keep the looser match.
            if !ver.is_empty() && sa.len() as i32 - anchor_digits(h).len() as i32 > 1 {
                continue;
            }
            let mut found: HashMap<i32, bool> = HashMap::new();
            // The anchor's neighbours on each side: a selector word's length
            // beside the anchor on the page, close by (the page may hold a
            // word the prompt's tokens leave out — "for" in "Dismiss for 7
            // days"), each page word used once.
            let mut k = 1i32;
            while ai as i32 - k >= 0 {
                find_neighbour(
                    ai as i32 - k,
                    hi as i32 - 1,
                    (hi as i32 - span).max(0),
                    -1,
                    sel.len(),
                    hi,
                    hw,
                    &nsw,
                    &mut found,
                );
                k += 1;
            }
            let mut k = 1i32;
            while ai as i32 + k < sel.len() as i32 {
                find_neighbour(
                    ai as i32 + k,
                    hi as i32 + 1,
                    (hw.len() as i32 - 1).min(hi as i32 + span),
                    1,
                    sel.len(),
                    hi,
                    hw,
                    &nsw,
                    &mut found,
                );
                k += 1;
            }
            // A single digit ("7") is a short anchor: it counts only with a
            // word beside it of the prompt's length — a 7 in an unrelated row
            // is not the banner.
            if sa.chars().count() == 1 {
                let neighbours = found.keys().filter(|j| **j >= 0).count();
                if neighbours == 0 {
                    continue;
                }
            }
            out.insert(ai as i32, true);
            for j in found.keys() {
                if *j >= 0 {
                    out.insert(*j, true);
                }
            }
        }
    }
    out
}

/// Looks for a selector word's length beside the anchor on the page, close by,
/// each page word used once (the page-word keys of `found` are negative).
#[allow(clippy::too_many_arguments)]
fn find_neighbour(
    j: i32,
    from: i32,
    bound: i32,
    step: i32,
    sel_len: usize,
    hi: usize,
    hw: &[String],
    nsw: &[String],
    found: &mut HashMap<i32, bool>,
) {
    if j < 0 || j as usize >= sel_len || nsw[j as usize].chars().count() < 3 {
        return;
    }
    let mut i = from;
    while i >= 0 && (i as usize) < hw.len() {
        if (step < 0 && i < bound) || (step > 0 && i > bound) {
            break;
        }
        let key = -(i + 1);
        if found.contains_key(&key) || i as usize == hi {
            i += step;
            continue;
        }
        if nsw[j as usize].chars().count() == hw[i as usize].chars().count() {
            found.insert(j, true);
            found.insert(key, true);
            return;
        }
        i += step;
    }
}

/// Reports whether a page word (as the letter reader read it) is the selector
/// word that carries an anchor: the digits the reader got are the selector's
/// digits in order (the reader may drop one or read it wrong), the word has
/// nearly its length; a one-digit anchor is that digit exactly.
pub fn anchor_word_match(sel_raw: &str, hay_word: &str) -> bool {
    let sa = anchor_digits(sel_raw);
    if sa.is_empty() {
        return false;
    }
    let hd = anchor_digits(hay_word);
    if hd.is_empty() {
        return false;
    }
    if sa.len() == 1 {
        return hd == sa;
    }
    let hay_len = hay_word.chars().count() as i32;
    let sel_len = reader_norm(sel_raw).chars().count() as i32;
    if hay_len < 3 || abs64(hay_len - sel_len) > 2 {
        return false;
    }
    is_subsequence(&hd, &sa)
}

/// Reports whether every rune of `a` appears in `b` in order.
pub fn is_subsequence(a: &str, b: &str) -> bool {
    let ar: Vec<char> = a.chars().collect();
    let mut j = 0usize;
    for r in b.chars() {
        if j < ar.len() && r == ar[j] {
            j += 1;
        }
    }
    j == ar.len()
}

/// The digit run of a word ("sha512" → "512", "6.1.197" → "61197").
pub fn anchor_digits(s: &str) -> String {
    s.chars().filter(|r| r.is_ascii_digit()).collect()
}

/// Reads a word the way the letter reader may have written it: lower case,
/// its marks turned to spaces ("DocumentatI-on" is two words to compare), and
/// its classic misreads folded (l / I / 1 read as i, rn as m), so a request's
/// word and a page's reading can be compared.
pub fn reader_norm(s: &str) -> String {
    let mut b = String::new();
    for r in s.to_lowercase().chars() {
        if is_ascii_letter(r) || is_ascii_digit(r) {
            b.push(r);
        } else {
            b.push(' ');
        }
    }
    let s = b.replace("rn", "m");
    let s = s.replace('l', "i").replace('1', "i");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Reports whether a request's word (normalized) is among a page reading's
/// words: the same word, or one the letter reader got a letter or two wrong
/// ("abbut" for "about", "kemel" for "kernel"), or a prefix of a longer one.
pub fn word_read_as(w: &str, hay: &str) -> bool {
    if w.is_empty() || hay.is_empty() {
        return false;
    }
    if hay.contains(w) {
        return true;
    }
    // The reader may split a word in two ("Ab'but" → "ab but"): compare the
    // word against the hay with its spaces taken out.
    let hc = hay.replace(' ', "");
    if hc != hay && !hc.is_empty() {
        if hc.contains(w) {
            return true;
        }
        if w.len() >= 4
            && abs64(hc.len() as i32 - w.len() as i32) <= 1
            && edit_distance(&hc, w) <= 1
        {
            return true;
        }
    }
    for h in hay.split_whitespace() {
        if w.len() >= 5
            && abs64(h.len() as i32 - w.len() as i32) <= 2
            && edit_distance(h, w) <= 2.min(w.len() as i32 / 4)
        {
            return true;
        }
        if w.len() >= 4 && h.len() >= 3 && (h.starts_with(w) || w.starts_with(h)) {
            return true;
        }
    }
    false
}

// ---- A downloaded file -----------------------------------------------------------

/// The desktop user's download folder (~/Downloads, or the XDG download
/// folder xfce records in user-dirs.dirs).
pub fn downloads_dir() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    if home.is_empty() {
        return String::new();
    }
    let cfg = std::path::Path::new(&home)
        .join(".config")
        .join("user-dirs.dirs");
    if let Ok(b) = std::fs::read_to_string(&cfg) {
        for line in b.split('\n') {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("XDG_DOWNLOAD_DIR=") {
                let v = rest.trim_matches('"').replace("$HOME", &home);
                if std::path::Path::new(&v).is_dir() {
                    return v;
                }
            }
        }
    }
    let d = std::path::Path::new(&home).join("Downloads");
    if d.is_dir() {
        return d.to_string_lossy().to_string();
    }
    String::new()
}

/// Sizes and first-seen times of the files in the downloads folder, so a file
/// whose size has stopped growing is known for finished.
struct DownloadWatch {
    size: HashMap<String, u64>,
    since: HashMap<String, std::time::Instant>,
}

static DOWNLOAD_WATCH: LazyLock<Mutex<DownloadWatch>> = LazyLock::new(|| {
    Mutex::new(DownloadWatch {
        size: HashMap::new(),
        since: HashMap::new(),
    })
});

/// Reports a file in the downloads folder that appeared after `t` and whose
/// size has stopped growing: the browser writes a download as it comes, so a
/// size that holds for a moment is a finished file.
pub fn new_download_since(t: DateTime<Utc>) -> (String, bool) {
    let dir = downloads_dir();
    if dir.is_empty() {
        return (String::new(), false);
    }
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return (String::new(), false),
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    let mut watch = match DOWNLOAD_WATCH.lock() {
        Ok(w) => w,
        Err(p) => p.into_inner(),
    };
    let cutoff = t - chrono::Duration::seconds(2);
    for name in names {
        if name.starts_with('.') {
            continue;
        }
        let p = std::path::Path::new(&dir).join(&name);
        let md = match std::fs::metadata(&p) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if md.is_dir() {
            continue;
        }
        let size = md.len();
        if size == 0 {
            continue;
        }
        // A file that was already here before the click is not this download.
        if let Ok(mt) = md.modified() {
            if DateTime::<Utc>::from(mt) < cutoff {
                continue;
            }
        }
        let p = p.to_string_lossy().to_string();
        // The browser writes a download under a temporary name (.crdownload
        // in Chromium, .part elsewhere) while it comes: the download has
        // started and its file is landing there — the file the person asked
        // for is the name without that suffix. Chromium names a download it
        // has not settled yet "Unconfirmed NNNN": that is no file name — wait
        // for the real name.
        let low = name.to_lowercase();
        let mut base = name.clone();
        for suf in [".crdownload", ".part", ".download"] {
            if low.ends_with(suf) && base.len() > suf.len() {
                base = base[..base.len() - suf.len()].to_string();
                if base.to_lowercase().starts_with("unconfirmed") {
                    continue;
                }
                let landed = std::path::Path::new(&dir).join(&base);
                return (landed.to_string_lossy().to_string(), true);
            }
        }
        if watch.since.contains_key(&p) && watch.size.get(&p).copied() == Some(size) {
            if watch
                .since
                .get(&p)
                .map(|s| s.elapsed() >= std::time::Duration::from_millis(1500))
                .unwrap_or(false)
            {
                return (p, true);
            }
            continue;
        }
        watch.size.insert(p.clone(), size);
        watch.since.insert(p, std::time::Instant::now());
    }
    (String::new(), false)
}

/// Reports whether the site read off the browser's address bar is the site
/// that was asked for: the same host (a leading "www." is ignored),
/// tolerating the letter reader's confusions ("exampIe.com"). A site named by
/// an IP address or a local host ("127.0.0.1:8001", "localhost:8000",
/// "r4a.test:8001") is matched on its own host and port — the reader's
/// l→i/1→i rule would turn an IP address into nonsense.
pub fn site_shown_matches(shown: &str, want: &str) -> bool {
    let sa = site_host_of(shown);
    let sb = site_host_of(want);
    if !sa.is_empty() && !sb.is_empty() && (is_ip_or_local_site(&sa) || is_ip_or_local_site(&sb)) {
        return same_ip_host(&sa, &sb);
    }
    let host = |s: &str| -> String {
        let mut s = s.trim().to_lowercase();
        if let Some(i) = s.find("://") {
            s = s[i + 3..].to_string();
        }
        if let Some(i) = s.find(|c: char| c == '/' || c == '?' || c == '#') {
            s = s[..i].to_string();
        }
        let s = s.strip_prefix("www.").unwrap_or(&s).to_string();
        let s = s.replace("rn", "m");
        let s = s.replace('l', "i").replace('1', "i");
        s.trim_matches('.').to_string()
    };
    let a = host(shown);
    let b = host(want);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if same_site_host(&a, &b) {
        return true;
    }
    // A subdomain is still the site: the browser shows www.freebsd.org for
    // freebsd.org (and the reader misreads the leading "www." as "warw." and
    // the host as "warw.vikipedia.org"), and a site's download.* host is the
    // same site. The extra part must be the first label only: "notexample.com"
    // is not a subdomain of example.com. The rest of the host is read with the
    // same misread tolerance as a whole host — the reader's misreads do not
    // stop at the first dot.
    if let Some(i) = a.find('.') {
        if i > 0 && i <= 10 {
            let rest = &a[i + 1..];
            if !rest.is_empty() && same_site_host(rest, &b) {
                return true;
            }
        }
    }
    false
}

/// The host an address reading names: lower-cased, without scheme or path, a
/// leading "www." dropped and no trailing dot. A port stays
/// ("127.0.0.1:8001", "r4a.test:8001").
pub fn site_host_of(s: &str) -> String {
    let mut s = s.trim().to_lowercase();
    if let Some(i) = s.find("://") {
        s = s[i + 3..].to_string();
    }
    if let Some(i) = s.find(|c: char| c == '/' || c == '?' || c == '#') {
        s = s[..i].to_string();
    }
    let s = s.strip_prefix("www.").unwrap_or(&s).to_string();
    s.trim_matches('.').to_string()
}

/// Reports whether a host is an IP address, "localhost", or one of those
/// with a port: a site whose name is its host, not a domain name a person
/// spells ("127.0.0.1:8001", "192.168.1.10", "localhost:8000").
pub fn is_ip_or_local_site(host: &str) -> bool {
    let h = match host.rfind(':') {
        Some(i) => &host[..i],
        None => host,
    };
    is_ipv4_host(h) || h == "localhost"
}

/// Splits "host:port" (the port is "" when none is written).
pub fn split_host_port(host: &str) -> (String, String) {
    match host.rfind(':') {
        Some(i) => (host[..i].to_string(), host[i + 1..].to_string()),
        None => (host.to_string(), String::new()),
    }
}

/// Reports whether two IP/local hosts name the same site: the same host and,
/// when both name a port, the same port (the address bar shows
/// "127.0.0.1:8001" for http://127.0.0.1:8001/). An IP host is matched as a
/// whole — "192.168.1.1" is not "192.168.1.10" — with only the letter
/// reader's digit lookalikes folded.
pub fn same_ip_host(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (ha, pa) = split_host_port(a);
    let (hb, pb) = split_host_port(b);
    if site_digits(&ha) != site_digits(&hb) {
        return false;
    }
    // A port is part of the site: a host on another port is another server.
    if !pa.is_empty() && !pb.is_empty() && site_digits(&pa) != site_digits(&pb) {
        return false;
    }
    true
}

/// Folds the letters the letter reader mistakes for digits at the small size
/// of an address bar ("l"/"I" for "1", "O" for "0").
pub fn site_digits(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|r| match r {
            'o' => '0',
            'i' | 'l' => '1',
            'z' => '2',
            's' => '5',
            'b' => '8',
            'g' => '9',
            _ => r,
        })
        .collect()
}

/// Reports whether two host names (already lower-cased by siteShownMatches)
/// name the same site, allowing for the letter reader's misreads: one wrong
/// or missing letter on a short name ("vikipedia.org", "exampIe.com"), two on
/// a long one where the reader drops a letter too ("fmebsd.org" for
/// "freebsd.org"), and one wrong letter in a TLD nobody uses ("fmebsd.ofg").
/// Another site is never matched: "example.org" is 3 letters from
/// "example.com".
pub fn same_site_host(a: &str, b: &str) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let mut max_d = 1;
    if a.len() >= 6 && b.len() >= 6 {
        max_d = 2;
    }
    if abs64(a.len() as i32 - b.len() as i32) <= max_d && edit_distance(a, b) <= max_d {
        return true;
    }
    // The last label of an address is its shortest and least legible part
    // ("org" read "ofg" in a small address bar): one wrong letter there is
    // forgiven when what the reader made of it is no TLD anyone uses and the
    // rest of the host is the wanted one.
    if let (Some(ai), Some(bi)) = (a.rfind('.'), b.rfind('.')) {
        if ai > 0
            && bi > 0
            && known_tld(&b[bi + 1..])
            && !known_tld(&a[ai + 1..])
            && abs64(ai as i32 - bi as i32) <= max_d
            && edit_distance(&a[..ai], &b[..bi]) <= max_d
            && edit_distance(&a[ai + 1..], &b[bi + 1..]) == 1
        {
            return true;
        }
    }
    false
}

/// Reports whether `label` is a top-level domain a person names a site by; a
/// host whose last label is none of them was misread by the letter reader.
pub fn known_tld(label: &str) -> bool {
    static KNOWN_TLDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
        "com org net edu gov int mil io dev app co info biz me tv cc ws ai cloud xyz pro eu uk de fr jp au ca nl es it se no fi ch at be dk pl cz hu ru br in cn kr tw hk sg nz mx ar cl za us"
            .split_whitespace()
            .collect()
    });
    KNOWN_TLDS.contains(label)
}

/// The Levenshtein distance between two short strings.
pub fn edit_distance(a: &str, b: &str) -> i32 {
    let ar: Vec<char> = a.chars().collect();
    let br: Vec<char> = b.chars().collect();
    let mut prev: Vec<i32> = (0..=br.len() as i32).collect();
    let mut cur = vec![0i32; br.len() + 1];
    for i in 1..=ar.len() {
        cur[0] = i as i32;
        for j in 1..=br.len() {
            let cost = if ar[i - 1] == br[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[br.len()]
}

/// Reports whether two site names are the same site, allowing for the letter
/// reader's misreads of the address bar ("kernel.org" read as "kerneI.org").
pub fn same_site(a: &str, b: &str) -> bool {
    let label = |s: &str| -> String {
        let mut s = s.trim().to_lowercase();
        if let Some(i) = s.find(|c: char| c == '/' || c == '?' || c == '#') {
            s = s[..i].to_string();
        }
        s.split('.').next().unwrap_or("").to_string()
    };
    same_site_name(&label(a), &label(b))
}

/// The page area of the browser window that shows an evidence at r: the
/// window the evidence lies in, minus its chrome (the tabs and the toolbar at
/// the top). When no window manager lists the window the rectangle itself is
/// the page.
pub fn browser_page_area(obs: &Observation, r: Rect) -> Rect {
    let mut box_ = r;
    let (cx, cy) = r.center();
    for w in x11_windows_of(obs) {
        if !w.app() || w.minimized || w.override_redirect || w.width < 200 || w.height < 120 {
            continue;
        }
        if w.rect().contains_point(cx, cy) {
            box_ = w.rect();
            break;
        }
    }
    let box_ = box_.clamp(obs.w, obs.h);
    if box_.w() < 200 || box_.h() < 120 {
        return box_;
    }
    let chrome_h = 100.min(50.max(box_.h() / 6));
    Rect::new(box_.x0, box_.y0 + chrome_h, box_.x1, box_.y1).clamp(obs.w, obs.h)
}

/// Reports whether the page area changed since ref (the frame taken before
/// the action): the browser shows a new, loaded page rather than the one that
/// was there.
pub fn page_loaded_since(obs: &Observation, ref_: Option<&Observation>, page: Rect) -> bool {
    let Some(ref_) = ref_ else {
        return false;
    };
    if page.w() < 100 || page.h() < 60 {
        return false;
    }
    if changed_fraction(obs, Some(ref_), page, 3) >= 0.008 {
        return true;
    }
    let before = text_ink(ref_, page);
    let after = text_ink(obs, page);
    abs64((before * 1000.0) as i32 - (after * 1000.0) as i32) >= 10
}

/// Reports whether the page area stopped changing between two looks: nothing
/// is left to load (the loading indicator is gone).
pub fn page_settled(obs: &Observation, prev: Option<&Observation>, page: Rect) -> bool {
    let Some(prev) = prev else {
        return true;
    };
    if page.w() < 100 || page.h() < 60 {
        return true;
    }
    changed_fraction(obs, Some(prev), page, 3) <= 0.002
}

/// Trims a label rectangle to its text rows: against the label's dominant
/// colour, the rows whose ink covers a part of the width (glyphs: a few
/// percent to most of it) — a solid row (a tab's shaded edge) or an empty one
/// is not text. The trimmed rectangle keeps the label's columns.
pub fn text_rows(px: &Pixels, r: Rect) -> Rect {
    if r.w() < 8 || r.h() < 4 {
        return r;
    }
    let scan = PxScan::new(px);
    let mut samples: Vec<Rgb> = Vec::with_capacity(64);
    let step_y = (r.h() / 8).max(1);
    let step_x = (r.w() / 16).max(1);
    let mut y = r.y0;
    while y < r.y1 {
        let mut x = r.x0;
        while x < r.x1 {
            samples.push(scan.at(x, y));
            x += step_x;
        }
        y += step_y;
    }
    let mut bg = region_color(px, r);
    let cs = dominant_of(&samples, 24);
    if cs.share >= 0.3 {
        bg = cs.color;
    }
    let mut y0 = -1;
    let mut y1 = -1;
    for y in r.y0..r.y1 {
        let mut n = 0;
        for x in r.x0..r.x1 {
            if dist(scan.at(x, y), bg) > 40 {
                n += 1;
            }
        }
        let frac = n as f64 / r.w() as f64;
        if (0.02..=0.85).contains(&frac) {
            if y0 < 0 {
                y0 = y;
            }
            y1 = y;
        }
    }
    if y0 < 0 || y1 <= y0 {
        return r;
    }
    Rect::new(r.x0, r.y0.max(y0 - 1), r.x1, r.y1.min(y1 + 2))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame of `w`×`h` with the given solid rectangles painted on black.
    fn solid_frame(w: u32, h: u32, fills: &[(Rect, [u8; 4])]) -> Arc<Frame> {
        let mut f = Frame::new(w, h);
        for (r, c) in fills {
            for y in r.y0..r.y1 {
                for x in r.x0..r.x1 {
                    f.set(x, y, *c);
                }
            }
        }
        Arc::new(f)
    }

    #[test]
    fn site_shown_matches_the_address_bar() {
        for (shown, want, ok) in [
            ("example.com", "example.com", true),
            ("exampIe.com", "example.com", true),
            ("vikipedia.org", "wikipedia.org", true),
            ("www.wikipedia.org", "wikipedia.org", true),
            ("https://example.com/", "example.com", true),
            ("example.org", "example.com", false),
            ("example.com", "example.org", false),
            ("", "example.com", false),
            ("notexample.com", "example.com", false),
        ] {
            assert_eq!(
                site_shown_matches(shown, want),
                ok,
                "site_shown_matches({shown:?}, {want:?})"
            );
        }
    }

    #[test]
    fn site_shown_matches_ip_and_port() {
        for (shown, want, matched) in [
            ("127.0.0.1:8001", "127.0.0.1:8001", true),
            ("127.0.0.1", "127.0.0.1:8001", true), // the bar may show the host alone
            ("127.0.0.1:8001", "http://127.0.0.1:8001/", true),
            ("127.0.0.1:8001", "127.0.0.1", true),
            ("127.0.0.1:8002", "127.0.0.1:8001", false), // another port is another site
            ("192.168.1.1", "192.168.1.10", false),      // an IP is no fuzzy domain match
            ("127.0.0.i:8001", "127.0.0.1:8001", true),  // the reader's l/I for 1
            ("192.168.1.10:8080", "192.168.1.10:8080", true),
            ("localhost:8001", "localhost:8001", true),
            ("localhost:8002", "localhost:8001", false),
            ("r4a.test:8001", "r4a.test:8001", true),
            ("python.org", "python.org", true),
            ("example.org", "example.com", false),
        ] {
            assert_eq!(
                site_shown_matches(shown, want),
                matched,
                "site_shown_matches({shown:?}, {want:?})"
            );
        }
        // The address bar reads an IP host or a host:port as the site.
        for (text, want) in [
            ("127.0.0.1:8001", "127.0.0.1:8001"),
            ("127.0.0.1:8001/", "127.0.0.1:8001"),
            ("http://127.0.0.1:8001/", "127.0.0.1:8001"),
            ("http://192.168.1.10:8080/x", "192.168.1.10:8080"),
            ("localhost:8001", "localhost:8001"),
            ("127.0.0.1", "127.0.0.1"),
            ("kernel.org", "kernel.org"),
        ] {
            assert_eq!(host_in_reading(text), want, "host_in_reading({text:?})");
        }
    }

    #[test]
    fn site_shown_matches_subdomain() {
        for (shown, want, ok) in [
            ("warw.freebsd.org", "freebsd.org", true),
            ("www.freebsd.org", "freebsd.org", true),
            ("dovnload.freebsd.org", "download.freebsd.org", true),
            ("freebsd.org", "www.freebsd.org", true),
            ("notexample.com", "example.com", false),
            ("example.org", "example.com", false),
        ] {
            assert_eq!(
                site_shown_matches(shown, want),
                ok,
                "site_shown_matches({shown:?}, {want:?})"
            );
        }
    }

    #[test]
    fn browser_new_tab_wanted_only_for_a_new_tab_request() {
        for (text, want) in [
            ("open example.com in a new tab", true),
            ("open another tab", true),
            ("open a new browser tab", true),
            ("go to example.com", false),
            ("open example.com in the browser", false),
            ("open a browser and go to example.com", false),
        ] {
            assert_eq!(
                browser_new_tab_wanted(text),
                want,
                "browser_new_tab_wanted({text:?})"
            );
        }
    }

    #[test]
    fn host_in_reading_of_long_urls() {
        for (text, want) in [
            (
                "53 duckduckgo.com@q=what+is+vlc&ia=web |- 1:7",
                "duckduckgo.com",
            ),
            (
                "!t;; duckduckgo.corn/i!q=wrhat+is+vlci&ia=wreb",
                "duckduckgo.corn",
            ),
            ("kemeI.org", "kemei.org"),
            ("v,ikipedia.org", "vikipedia.org"),
            ("https://www.videolan.org/vlc/", "www.videolan.org"),
            ("hello world", ""),
            ("a normal sentence of text", ""),
        ] {
            assert_eq!(host_in_reading(text), want, "host_in_reading({text:?})");
        }
    }

    #[test]
    fn browser_changed_sees_chrome_and_page() {
        let base = solid_frame(
            1920,
            1080,
            &[
                (Rect::new(0, 27, 1920, 1080), [255, 255, 255, 255]),
                (Rect::new(0, 27, 1920, 60), [211, 227, 253, 255]),
                (Rect::new(72, 40, 140, 54), [40, 40, 40, 255]),
            ],
        );
        let obs0 = Observation::new_shared(0, Some(base.clone()), None);
        let obs_same = Observation::new_shared(0, Some(base.clone()), None);
        let (ok, why) = browser_changed(&obs_same, Some(&obs0), Rect::new(0, 27, 1920, 1080));
        assert!(!ok, "an unchanged frame was reported as a change: {why}");

        // A tab added to the strip: the strip redrawn (the new tab is the
        // active one, so the whole strip changes) — the chrome band, not the
        // page.
        let tab = solid_frame(
            1920,
            1080,
            &[
                (Rect::new(0, 27, 1920, 1080), [255, 255, 255, 255]),
                (Rect::new(0, 27, 1920, 60), [225, 235, 255, 255]),
                (Rect::new(200, 30, 420, 56), [255, 255, 255, 255]),
                (Rect::new(210, 40, 320, 54), [40, 40, 40, 255]),
            ],
        );
        let obs_tab = Observation::new_shared(0, Some(tab), None);
        let (ok, why) = browser_changed(&obs_tab, Some(&obs0), Rect::new(0, 27, 1920, 1080));
        assert!(ok, "a tab added to the strip was not seen as a change");
        assert!(why.contains("chrome"), "change reported as: {why}");

        // Another page shown (the page area only).
        let page = solid_frame(
            1920,
            1080,
            &[
                (Rect::new(0, 27, 1920, 1080), [255, 255, 255, 255]),
                (Rect::new(0, 27, 1920, 60), [211, 227, 253, 255]),
                (Rect::new(72, 40, 140, 54), [40, 40, 40, 255]),
                (Rect::new(200, 300, 1400, 800), [30, 30, 30, 255]),
            ],
        );
        let obs_page = Observation::new_shared(0, Some(page), None);
        let (ok, why) = browser_changed(&obs_page, Some(&obs0), Rect::new(0, 27, 1920, 1080));
        assert!(ok, "another page shown was not seen as a change");
        assert!(why.contains("page"), "change reported as: {why}");
    }

    #[test]
    fn plan_key_sequence_reads_the_keys_parameter() {
        let mut params: HashMap<String, Value> = HashMap::new();
        params.insert("keys".to_string(), json!(["ctrl+t", "ctrl+l"]));
        assert_eq!(
            plan_key_sequence(&params),
            vec!["ctrl+t".to_string(), "ctrl+l".to_string()]
        );
        params.insert("keys".to_string(), json!(["ctrl+t", " ", 3]));
        assert_eq!(plan_key_sequence(&params), vec!["ctrl+t".to_string()]);
        params.clear();
        assert!(plan_key_sequence(&params).is_empty());
    }
}

/// The browserchrome_test.go cases of `browser_chrome_rows`.
#[cfg(test)]
mod browserchrome_tests {
    use super::*;

    /// A text label box as the text prober reports it.
    fn label_ev(r: Rect, text: &str) -> Arc<Evidence> {
        let mut e = Evidence::new(C_LABEL, "pixel.text", 0.9, r);
        e.set_detail("text", text);
        Arc::new(e)
    }

    /// A Chromium-style browser window: the tab strip is at the very top of the
    /// window (there is no title bar of its own), a tab label may sit near the
    /// middle of the window, and the toolbar row below holds the address bar's
    /// text. Only the tab strip row is the tabs.
    ///
    /// Go: `TestBrowserChromeRowsReadsTheTabStripRowOnly` (browserchrome_test.go).
    #[test]
    fn browser_chrome_rows_reads_the_tab_strip_row_only() {
        let wr = Rect::new(0, 27, 1920, 1080);
        let labels = vec![
            label_ev(Rect::new(72, 41, 128, 53), "New Tab"),
            label_ev(Rect::new(228, 39, 398, 55), "x Example Domain"),
            label_ev(Rect::new(800, 41, 920, 53), "Wikipedia"), // near the centre: not a window title
            label_ev(Rect::new(940, 43, 948, 51), "x"),         // the tab's close mark
            label_ev(Rect::new(1000, 41, 1016, 55), "+"),       // the new-tab button
            label_ev(Rect::new(1831, 39, 1907, 55), ""), // the window's own buttons (right of +)
            label_ev(Rect::new(16, 82, 252, 98), "wikipedia.org"), // the address bar's text in the toolbar
            label_ev(Rect::new(870, 168, 1051, 204), "WIKIPEDIA"), // a page heading
            label_ev(Rect::new(0, 33, 1920, 55), "4-% (;!) New Tab"), // another window's row merged across the screen
        ];
        let headers = vec![Arc::new(Evidence::new(
            "desktop.window-header",
            "x11.windows",
            0.9,
            Rect::new(0, 27, 1920, 61),
        ))];
        let own = |r: Rect| -> bool { wr.contains_rect(&r) };
        let labels_for_read = labels.clone();
        let read_text = move |r: Rect| -> String {
            for l in &labels_for_read {
                if l.rect == r {
                    let s = l.detail_string("text");
                    if !s.is_empty() {
                        return s;
                    }
                }
            }
            String::new()
        };
        let (_, tabs, marks, new_tab) =
            browser_chrome_rows(&labels, &headers, wr, Some(&own), Some(&read_text));
        assert!(
            !new_tab.is_empty() && new_tab.x0 >= 900,
            "the new-tab button was not read: {}",
            fmt_rect(new_tab)
        );
        assert_eq!(
            tabs.len(),
            3,
            "tabs = {}, want 3 (the tab labels, without the toolbar, page heading or window controls)",
            tabs.len()
        );
        for tb in &tabs {
            assert_ne!(
                tb.rect,
                Rect::new(16, 82, 252, 98),
                "the address bar's text was counted as a tab"
            );
            assert_ne!(
                tb.rect,
                Rect::new(870, 168, 1051, 204),
                "a page heading was counted as a tab"
            );
            assert!(
                tb.rect.x0 < new_tab.x0,
                "the window's controls ({}) lie right of the new-tab + ({})",
                fmt_rect(tb.rect),
                fmt_rect(new_tab)
            );
        }
        assert!(
            !marks.is_empty(),
            "no small marks (a tab's close x, the new-tab +) were reported"
        );
    }

    /// A window with a title bar of its own (Firefox on a window manager): the
    /// centered title is the title and the tab strip sits under it.
    ///
    /// Go: `TestBrowserChromeRowsTitleBarAndTabs` (browserchrome_test.go).
    #[test]
    fn browser_chrome_rows_title_bar_and_tabs() {
        let wr = Rect::new(200, 100, 1700, 900);
        let labels = vec![
            label_ev(Rect::new(880, 105, 1020, 121), "Wikipedia - Falkon"),
            label_ev(Rect::new(224, 136, 340, 152), "Example Domain"),
            label_ev(Rect::new(400, 136, 510, 152), "Wikipedia"),
            label_ev(Rect::new(360, 140, 368, 148), "x"),
        ];
        let own = |r: Rect| -> bool { wr.contains_rect(&r) };
        let read_text = |_: Rect| -> String { String::new() };
        let (title_bottom, tabs, _, _) =
            browser_chrome_rows(&labels, &[], wr, Some(&own), Some(&read_text));
        assert!(
            (120..=130).contains(&title_bottom),
            "titleBottom = {title_bottom}, want the title bar's bottom (~125)"
        );
        assert_eq!(tabs.len(), 2, "tabs = {}, want 2", tabs.len());
    }

    /// A window title is a centered line alone in its row: in a browser whose
    /// tabs are drawn at the very top, the tab label that happens to be near the
    /// middle is a tab, not the window title.
    ///
    /// Go: `TestBrowserChromeRowsNoFalseTitleFromBaseTab` (browserchrome_test.go).
    #[test]
    fn browser_chrome_rows_no_false_title_from_base_tab() {
        let wr = Rect::new(0, 27, 1920, 1080);
        let labels = vec![
            label_ev(Rect::new(100, 41, 200, 53), "New Tab"),
            label_ev(Rect::new(860, 41, 980, 53), "Wikipedia"),
        ];
        let own = |r: Rect| -> bool { wr.contains_rect(&r) };
        let read_text = |_: Rect| -> String { String::new() };
        let (title_bottom, tabs, _, _) =
            browser_chrome_rows(&labels, &[], wr, Some(&own), Some(&read_text));
        assert_eq!(
            tabs.len(),
            2,
            "tabs = {}, want 2 (no label is a window title here)",
            tabs.len()
        );
        assert!(
            title_bottom <= wr.y0 + 30,
            "a title bar was invented (titleBottom={title_bottom}) from a tab label in the middle"
        );
    }
}

/// Go: `search_results_test.go` — picking the nth result in reading order,
/// the page's links read below the plain-text header, the focused address
/// pill, a program window on screen, the compound follow-up and the address
/// field with a covered edge.
#[cfg(test)]
mod search_results_tests {
    use super::*;
    use crate::test_support::{
        draw_page_text_embedded, draw_page_text_font, fill, new_synth_screen, new_test_space,
        probe, wide_page_font,
    };
    use serde_json::json;
    use std::sync::Arc;
    use std::time::Duration;

    fn browser_x11_json(id: u32, title: &str, class: &str, active: bool, w: Rect) -> String {
        format!(
            r#"{{"windows":[{{"id":{id},"title":{title:?},"class":{class:?},"instance":{class:?},"type":"normal","x":{},"y":{},"width":{},"height":{},"active":{active},"state":[]}}]}}"#,
            w.x0,
            w.y0,
            w.w(),
            w.h()
        )
    }

    /// `pick_nth_instance` picks the nth result of the page's links: the
    /// heading-sized titles in reading order (Go:
    /// `TestPickNthInstanceReadingOrder`).
    #[test]
    fn pick_nth_instance_reading_order() {
        let link = |x: i32, y: i32, line: &str, heading: bool| -> Arc<Instance> {
            let ev = Evidence {
                concept_id: "web.page.link".into(),
                details: std::collections::HashMap::from([
                    ("heading".to_string(), json!(heading)),
                    ("line".to_string(), json!(line)),
                ]),
                ..Default::default()
            };
            Arc::new(Instance {
                concept_id: "web.page.link".into(),
                identified: true,
                rect: Rect::new(x, y, x + 80, y + 16),
                anchor: Some(Arc::new(ev)),
                ..Default::default()
            })
        };
        let cands = vec![
            link(180, 190, "All Images Videos News", false), // the navigation row
            link(900, 940, "VLC media player - Wikipedia", true), // the second result's title
            link(170, 580, "VLC media player download", true), // the first result's title
            link(570, 500, "Read more on Wikipedia", false), // a small sidebar link
            link(280, 580, "VLC media player download", true), // another word of the first title
        ];
        let first = pick_nth_instance(&cands, 1).expect("first");
        assert!(
            first.rect.y0 == 580 && first.rect.x0 == 170,
            "first = {:?}, want the first result's title at (170,580)",
            first.rect
        );
        let second = pick_nth_instance(&cands, 2).expect("second");
        assert_eq!(
            second.rect.y0, 940,
            "second = {:?}, want the second result's title",
            second.rect
        );
        let last = pick_nth_instance(&cands, -1).expect("last");
        assert_eq!(
            last.rect.y0, 940,
            "last = {:?}, want the second result's title",
            last.rect
        );
        // No heading-sized link: the link rows in reading order.
        let plain = vec![
            link(300, 400, "about", false),
            link(100, 200, "contact", false),
        ];
        let got = pick_nth_instance(&plain, 1).expect("first plain link");
        assert_eq!(
            got.rect.y0, 200,
            "first plain link = {:?}, want the top one",
            got.rect
        );
        assert!(
            pick_nth_instance(&cands, 9).is_none(),
            "nth past the end = {:?}, want none",
            pick_nth_instance(&cands, 9).map(|i| i.rect)
        );
    }

    /// A page whose top is rows of plain text (a search box, tabs, a banner)
    /// and whose links (a result's title) lie below: the links are read beyond
    /// the plain text budget and the title link is marked heading-sized (Go:
    /// `TestPageLinksAreReadBelowThePlainTextHeader`).
    #[test]
    fn page_links_are_read_below_the_plain_text_header() {
        let mut img = new_synth_screen(1920, 1080).img;
        let raw = wide_page_font();
        let draw =
            |img: &mut Frame, text: &str, size: f32, color: [u8; 4], x: i32, y: i32| -> Rect {
                match &raw {
                    Some(r) => draw_page_text_font(img, r, text, size, color, x, y),
                    None => draw_page_text_embedded(img, text, size, color, x, y),
                }
            };
        fill(
            &mut img,
            Rect::new(0, 100, 1920, 1080),
            [255, 255, 255, 255],
        );
        // The header: more rows of plain text than the plain-row budget.
        for i in 0..PAGE_ROW_BUDGET + 4 {
            let _ = draw(
                &mut img,
                "search box tab banner",
                11.0,
                [32, 33, 36, 255],
                170,
                120 + i * 20,
            );
        }
        // Far below it, a result's title written in the link colour.
        let title_rect = draw(
            &mut img,
            "VLC media player",
            24.0,
            [26, 13, 171, 255],
            170,
            750,
        );
        // And a paragraph of body text below the title (not a link row).
        for i in 0..3 {
            let _ = draw(
                &mut img,
                "a paragraph of the page about the player",
                12.0,
                [60, 60, 60, 255],
                170,
                800 + i * 18,
            );
        }
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let page = Rect::new(0, 100, 1920, 1080);
        let scope = Scope {
            space: Some(s.clone()),
            rect: page,
            concept_id: "web.page.link".into(),
            ..Default::default()
        };
        let evs = probe(&PageTextProber, &obs, scope);
        let mut found = false;
        for e in &evs {
            if e.concept_id != "web.page.link" {
                continue;
            }
            if e.detail_string("line").to_lowercase().contains("vlc") {
                found = true;
                assert!(
                    e.detail_bool("heading"),
                    "the title link {:?} is not heading-sized: {:?}",
                    e.detail_string("word"),
                    e.rect
                );
                assert!(
                    abs64(e.rect.y0 - title_rect.y0) <= 12,
                    "link at {:?}, want it at the title {:?}",
                    e.rect,
                    title_rect
                );
            }
        }
        assert!(
            found,
            "no link read from the result title below the header ({} evidence)",
            evs.len()
        );
        // The paragraph below the title is not a link row.
        for e in &evs {
            if e.concept_id == "web.page.link" && e.rect.y0 > title_rect.y1 + 6 {
                panic!(
                    "a body-text row was read as a link: {:?} at {:?}",
                    e.detail_string("word"),
                    e.rect
                );
            }
        }
    }

    /// A focused address bar is a filled pill of its own colour on the
    /// toolbar: its URL is read from the pill's interior, so the site shown is
    /// known while the bar has the focus (Go: `TestFocusedAddressPillReadsTheSite`).
    #[test]
    fn focused_address_pill_reads_the_site() {
        let mut img = new_synth_screen(1920, 1080).img;
        let raw = wide_page_font();
        let draw =
            |img: &mut Frame, text: &str, size: f32, color: [u8; 4], x: i32, y: i32| -> Rect {
                match &raw {
                    Some(r) => draw_page_text_font(img, r, text, size, color, x, y),
                    None => draw_page_text_embedded(img, text, size, color, x, y),
                }
            };
        fill(&mut img, Rect::new(0, 0, 1920, 1080), [255, 255, 255, 255]);
        fill(&mut img, Rect::new(0, 27, 1920, 61), [211, 227, 253, 255]); // the tab strip
        let _ = draw(
            &mut img,
            "what is vlc at DuckDuckGo",
            12.0,
            [40, 40, 40, 255],
            72,
            39,
        );
        let _ = draw(&mut img, "New Tab", 12.0, [40, 40, 40, 255], 420, 39);
        fill(
            &mut img,
            Rect::new(135, 73, 1821, 108),
            [237, 242, 250, 255],
        ); // the focused pill
        let _ = draw(&mut img, "duckduckgo.com", 12.0, [32, 33, 36, 255], 170, 78);
        let s = new_test_space();
        let wr = Rect::new(0, 27, 1920, 1080);
        let wj = browser_x11_json(
            3,
            "what is vlc at DuckDuckGo - Chromium",
            "Chromium-browser",
            true,
            wr,
        );
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &wj,
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        let ctx = Ctx::background();
        s.ensure_evidence(&ctx, &obs, "web.site", 0)
            .expect("ensure web.site");
        let mut found = String::new();
        for e in obs.evidence("web.site") {
            if site_shown_matches(&e.detail_string("site"), "duckduckgo.com") {
                found = e.detail_string("site");
            }
        }
        assert!(
            !found.is_empty(),
            "site read from the focused address pill = {:?}, want duckduckgo.com",
            obs.evidence("web.site")
                .iter()
                .map(|e| format!("{} ({})", e.detail_string("site"), e.detail_string("url")))
                .collect::<Vec<_>>()
        );
        // The pill read on its own (the label a text prober gives for a focused
        // bar is the whole pill): its own fill is the paper, not the toolbar's.
        let px = Pixels::new(obs.clone(), "pixel.page-text");
        let txt = read_address_bar_text(&obs, &px, Rect::new(135, 73, 1821, 108), &s.words());
        let host = host_in_reading(&txt);
        assert!(
            site_shown_matches(&host, "duckduckgo.com"),
            "read_address_bar_text(pill) = {txt:?} (host {host:?}), want duckduckgo.com"
        );
    }

    /// BUG 7 (r6): a live run's focused omnibox is a pill filled
    /// [225,230,237] — 30 tones off the white toolbar — so the whole pill was
    /// one ink run 30 px tall and the address was read at 11 px ("53 fmebsd.om"
    /// for "freebsd.org"), and "go to freebsd.org" never confirmed. The
    /// address is the text band of the tall run, read at double size.
    #[test]
    fn focused_address_pill_in_live_focus_tone_reads_the_site() {
        let mut img = new_synth_screen(1920, 1080).img;
        let raw = wide_page_font();
        let draw =
            |img: &mut Frame, text: &str, size: f32, color: [u8; 4], x: i32, y: i32| -> Rect {
                match &raw {
                    Some(r) => draw_page_text_font(img, r, text, size, color, x, y),
                    None => draw_page_text_embedded(img, text, size, color, x, y),
                }
            };
        fill(&mut img, Rect::new(0, 0, 1920, 1080), [255, 255, 255, 255]);
        fill(&mut img, Rect::new(0, 27, 1920, 61), [211, 227, 253, 255]); // the tab strip
        let _ = draw(
            &mut img,
            "The FreeBSD Project",
            12.0,
            [40, 40, 40, 255],
            52,
            39,
        );
        // the focused omnibox pill: the live focus tone (30 tones off white),
        // the toolbar's white rows around it inside the bar's label
        fill(&mut img, Rect::new(134, 74, 1822, 107), [225, 230, 237, 255]);
        let _ = draw(&mut img, "freebsd.org", 12.0, [32, 33, 36, 255], 170, 82);
        let s = new_test_space();
        let wr = Rect::new(0, 27, 1920, 1080);
        let wj = browser_x11_json(
            3,
            "The FreeBSD Project - Chromium",
            "Chromium-browser",
            true,
            wr,
        );
        let obs = s.new_observation(
            Some(Arc::new(img)),
            &wj,
            Point::new(960, 540),
            true,
            Duration::ZERO,
        );
        let ctx = Ctx::background();
        s.ensure_evidence(&ctx, &obs, "web.site", 0)
            .expect("ensure web.site");
        let sites: Vec<String> = obs
            .evidence("web.site")
            .iter()
            .map(|e| format!("{} ({})", e.detail_string("site"), e.detail_string("url")))
            .collect();
        assert!(
            obs.evidence("web.site")
                .iter()
                .any(|e| site_shown_matches(&e.detail_string("site"), "freebsd.org")),
            "site read from the focused address pill = {sites:?}, want freebsd.org"
        );
        let px = Pixels::new(obs.clone(), "pixel.page-text");
        let bar = Rect::new(134, 73, 1822, 108);
        // the pill is one ink run 30+ px tall against the white toolbar; its
        // own fill is the paper, and its text band is the address line (a
        // small text, doubled when read)
        let bg = line_background(&px, bar);
        let ink = ink_run(&px, bar, bg);
        assert!(ink.h() > 16, "the focused pill's ink run = {ink:?}, want a tall run");
        let fill = field_fill(&px, bar).unwrap_or(bg);
        let band = address_text_band(&px, ink_run(&px, bar, fill), fill);
        assert!(
            band.h() <= 16,
            "address_text_band of the focused pill = {band:?} (ink {ink:?}), want one line of text"
        );
        let sub = scaled_observation(&obs, band.pad(3), 2).expect("scale the text band");
        let sp = Pixels::new(sub.clone(), "pixel.page-text");
        let read = read_line(&sp, Rect::new(0, 0, sub.w, sub.h), Some(&s.words())).text;
        let host = host_in_reading(&read);
        assert!(
            site_shown_matches(&host, "freebsd.org"),
            "the text band of the focused pill reads {read:?} (host {host:?}), want freebsd.org"
        );
        let txt = read_address_bar_text(&obs, &px, bar, &s.words());
        let host = host_in_reading(&txt);
        assert!(
            site_shown_matches(&host, "freebsd.org"),
            "read_address_bar_text(pill) = {txt:?} (host {host:?}), want freebsd.org"
        );
    }

    /// A program is on screen when its window is: a word of its name read in a
    /// web page's text is not the program (it is page content) (Go:
    /// `TestProgramWindowOnScreen`).
    #[test]
    fn program_window_on_screen_reads_windows_not_page_text() {
        let g = crate::seed_graph();
        let wj = browser_x11_json(
            5,
            "what is vlc at DuckDuckGo - Chromium",
            "Chromium-browser",
            true,
            Rect::new(0, 27, 1920, 1080),
        );
        let obs = Observation::new(1, None, None);
        obs.set_windows(&wj);
        assert!(
            program_window_on_screen(&g, &obs, "app.chromium"),
            "the Chromium window is not its program on screen"
        );
        assert!(
            program_window_on_screen(&g, &obs, "desktop.web-browser"),
            "the browser window is not a web browser on screen"
        );
        assert!(
            !program_window_on_screen(&g, &obs, "app.vlc"),
            "VLC reported on screen with no VLC window"
        );
        let empty = Observation::new(1, None, None);
        empty.set_windows(r#"{"windows":[]}"#);
        assert!(
            !program_window_on_screen(&g, &empty, "app.vlc"),
            "VLC reported on screen with no windows at all"
        );
    }

    /// A compound follow-up that names its own subject ("search what is gimp,
    /// open its official website" after another request) is self-contained:
    /// its "its" is GIMP, not the subject of the previous request (Go:
    /// `TestCompoundFollowupKeepsItsOwnSubject`).
    #[test]
    fn compound_followup_keeps_its_own_subject() {
        let g = crate::seed_graph();
        let prev = "search for linux kernel and open the official website";
        if let Some(eff) =
            complete_followup(&g, "search what is gimp, open its official website", prev)
        {
            panic!("compound follow-up completed as {eff:?}, want it kept as written");
        }
        // A bare follow-up still takes the previous request's subject.
        let eff = complete_followup(&g, "go to its official website", "search what is vlc");
        assert_eq!(
            eff.as_deref(),
            Some("go to VLC's official website"),
            "follow-up = {eff:?}, want go to VLC's official website"
        );
    }

    /// A bubble (Chromium's "Restore pages?") covering the right end of the
    /// address bar's edge leaves the field's bottom edge shorter than its top:
    /// the two edges are still one field (Go:
    /// `TestBrowserAddressFieldWithACoveredEdge`).
    #[test]
    fn browser_address_field_with_a_covered_edge() {
        let mut img = new_synth_screen(1920, 1080).img;
        fill(&mut img, Rect::new(0, 27, 1920, 1080), [255, 255, 255, 255]);
        fill(&mut img, Rect::new(0, 27, 1920, 61), [211, 227, 253, 255]);
        fill(
            &mut img,
            Rect::new(135, 73, 1821, 107),
            [237, 242, 250, 255],
        );
        fill(
            &mut img,
            Rect::new(1600, 100, 1915, 240),
            [255, 255, 255, 255],
        ); // the bubble
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let px = Pixels::new(obs.clone(), "debug");
        let got = browser_address_field(&px, Rect::new(0, 27, 1920, 1080), 61);
        assert!(
            !got.is_empty(),
            "the address field was not found with a bubble over one end of its edge"
        );
        assert!(
            abs64(got.x0 - 135) <= 16
                && abs64(got.x1 - 1821) <= 16
                && abs64(got.y0 - 73) <= 6
                && abs64(got.y1 - 107) <= 8,
            "field = {got:?}, want about {{135 73 1821 107}}"
        );
    }
}

#[cfg(test)]
mod site_match_fix_tests {
    use super::*;

    /// Go `TestSiteShownMatchesSubdomainMisread` (r3ak): the site read off a
    /// Firefox address bar when the browser shows a subdomain is still the
    /// site asked for, even when the reader misreads a letter after the
    /// subdomain label too.
    #[test]
    fn site_shown_matches_subdomain_misread() {
        let cases: &[(&str, &str, bool)] = &[
            ("warw.vikipedia.org", "wikipedia.org", true),
            ("warw.videolan.org", "videolan.org", true),
            ("w1arw.videolan.org", "videolan.org", true),
            ("warw.freebsd.org", "freebsd.org", true),
            ("warw.vikipedia.ofg", "wikipedia.org", true),
            // a subdomain of another site is never the site
            ("warw.videolan.org", "gimp.org", false),
            ("docs.example.org", "example.com", false),
            ("notexample.com", "example.com", false),
            ("example.org", "example.com", false),
            ("warw.vikipedia.com", "wikipedia.org", false),
            ("", "wikipedia.org", false),
        ];
        for (shown, want, ok) in cases {
            assert_eq!(
                site_shown_matches(shown, want),
                *ok,
                "siteShownMatches({shown:?}, {want:?})"
            );
        }
    }

    /// Go `TestSiteShownMatchesReaderLosses` (webpage_test.go): the words the
    /// letter reader gets wrong on a tiny address bar still name the site: a
    /// dropped letter on a long host is a misread, another site is not.
    #[test]
    fn site_shown_matches_reader_losses() {
        let cases: &[(&str, &str, bool)] = &[
            ("fmebsd.org", "freebsd.org", true),
            ("fmebsd.om", "freebsd.org", false),
            ("freebsd.com", "freebsd.org", false),
            ("example.org", "example.com", false),
            ("notexample.com", "example.com", false),
        ];
        for (shown, want, ok) in cases {
            assert_eq!(
                site_shown_matches(shown, want),
                *ok,
                "siteShownMatches({shown:?}, {want:?})"
            );
        }
    }

    /// Go `TestSiteShownForgivesAGarbledTLD` (webpage_test.go): an address
    /// bar read with one letter wrong in its TLD ("fmebsd.ofg") still names
    /// the site when what was read is no TLD anyone uses; another site is not
    /// matched.
    #[test]
    fn site_shown_forgives_a_garbled_tld() {
        let cases: &[(&str, &str, bool)] = &[
            ("fmebsd.ofg", "freebsd.org", true),
            ("exampie.orh", "example.org", true),
            ("example.com", "example.org", false),
            ("exampie.ofg", "example.com", false),
            ("gmail.ofg", "freebsd.org", false),
        ];
        for (shown, want, ok) in cases {
            assert_eq!(
                site_shown_matches(shown, want),
                *ok,
                "siteShownMatches({shown:?}, {want:?})"
            );
        }
    }

    /// Go `TestButtonAroundFindsAFilledButton` (webpage_test.go): a filled box
    /// of one colour with a word on it is a page button; the same word on the
    /// page's paper is not.
    #[test]
    fn button_around_finds_a_filled_button() {
        let mut img = Frame::filled(800, 600, [255, 255, 255, 255]);
        let fill = |img: &mut Frame, r: Rect, c: [u8; 3]| {
            for y in r.y0..r.y1 {
                for x in r.x0..r.x1 {
                    img.set(x, y, [c[0], c[1], c[2], 255]);
                }
            }
        };
        fill(&mut img, Rect::new(200, 200, 300, 230), [250, 204, 46]); // gold button
        fill(&mut img, Rect::new(220, 208, 280, 222), [160, 30, 30]); // its red label
        let obs = Observation::new_shared(0, Some(Arc::new(img)), None);
        let px = Pixels::new(obs, "test");
        let page = Rect::new(0, 0, 800, 600);
        let bg = Rgb::new(255, 255, 255);
        let Some((box_, _)) = button_around(&px, Rect::new(220, 208, 280, 222), bg, page) else {
            panic!("the filled box around the word was not recognized as a button");
        };
        assert!(
            (box_.x0 - 200).abs() <= 2
                && (box_.x1 - 300).abs() <= 2
                && (box_.y0 - 200).abs() <= 2
                && (box_.y1 - 230).abs() <= 2,
            "button box = {box_:?}, want about (200, 200, 300, 230)"
        );
        assert!(
            button_around(&px, Rect::new(100, 100, 160, 120), bg, page).is_none(),
            "a word on the page's paper was taken for a button"
        );
    }

    /// The page band scan reads the frame once and subtracts the rule columns
    /// from the row counts: it must find the very same bands as `text_bands`,
    /// which visits the sampled columns twice.
    #[test]
    fn page_text_bands_matches_text_bands() {
        fn lcg(state: &mut u64) -> u64 {
            *state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            *state >> 33
        }
        let sizes = [(320u32, 200u32), (97, 61), (640, 180), (199, 130), (41, 47)];
        let mut state = 0x1234_5678_9abc_def0u64;
        for case in 0..16u64 {
            let (w, h) = sizes[case as usize % sizes.len()];
            let mut img = Frame::filled(w, h, [255, 255, 255, 255]);
            // Scattered ink blobs, text-like rows, and a full-width bar.
            for _ in 0..60 {
                let x0 = (lcg(&mut state) % w as u64) as i32;
                let y0 = (lcg(&mut state) % h as u64) as i32;
                let rw = 1 + (lcg(&mut state) % 40) as i32;
                let rh = 1 + (lcg(&mut state) % 14) as i32;
                let c = [(0u8, 0u8, 0u8), (30, 60, 200), (200, 40, 40)]
                    [(lcg(&mut state) % 3) as usize];
                for y in y0..(y0 + rh).min(h as i32) {
                    for x in x0..(x0 + rw).min(w as i32) {
                        img.set(x, y, [c.0, c.1, c.2, 255]);
                    }
                }
            }
            if case % 3 == 0 {
                // A vertical rule (a table's border) across the page.
                let x = 10 + (case as i32 * 7) % (w as i32 - 30);
                for y in 0..h as i32 {
                    for d in 0..3 {
                        img.set(x + d, y, [60, 60, 60, 255]);
                    }
                }
            }
            if case % 4 == 1 {
                // A solid bar across the page.
                for y in 10..(10 + 16).min(h as i32) {
                    for x in 0..w as i32 {
                        img.set(x, y, [200, 200, 40, 255]);
                    }
                }
            }
            if case % 5 == 2 {
                // A wide full-height column (ink on every row, not narrow: an
                // inky border column excluded from the row counts).
                let x = 12 + (case as i32 * 5) % (w as i32 - 50);
                for y in 0..h as i32 {
                    for d in 0..24 {
                        img.set(x + d, y, [90, 90, 90, 255]);
                    }
                }
            }
            if case % 5 == 3 {
                // A row inked over ~90 % of the width and a row over 95 %.
                let y = 6 + (case as i32 * 3) % (h as i32 - 20);
                for x in 0..(w as i32 * 9 / 10) {
                    img.set(x, y, [20, 20, 20, 255]);
                }
                if y + 4 < h as i32 {
                    for x in 0..(w as i32 * 19 / 20) {
                        img.set(x, y + 4, [20, 20, 20, 255]);
                    }
                }
            }
            let obs = Observation::new_shared(0, Some(Arc::new(img)), None);
            let px = Pixels::new(obs, "test");
            let page = Rect::new(0, 0, w as i32, h as i32);
            let bg = Rgb::new(255, 255, 255);
            let want = text_bands(&px, page, bg);
            let got = page_text_bands(&px, page, bg);
            assert_eq!(
                got, want,
                "page_text_bands differs from text_bands on case {case} ({w}x{h})"
            );
        }
    }
}

/// Go: `r4g_fixes_test.go` — "open a new window" resolves to the browser's
/// own new window (never the file manager), the follow-up never appends the
/// file manager, a bare Enter after the address bar is already done, a
/// download link selects the named link, and the versioned link pick.
#[cfg(test)]
mod r4g_fixes_tests {
    use super::*;
    use crate::test_support::new_test_space;
    use serde_json::json;

    fn r4g_browser_on_screen() -> ResolveContext {
        ResolveContext {
            on_screen: Some(Arc::new(|id: &str| {
                matches!(
                    id,
                    "browser.tab"
                        | "browser.tab-bar"
                        | "browser.tab-new-button"
                        | "desktop.web-browser"
                        | "browser.window"
                        | "web.page"
                        | "web.site"
                        | "browser.url-bar"
                        | "browser.viewport"
                )
            })),
            ..Default::default()
        }
    }

    /// "open a new window" in the browser is the browser's own new window
    /// (act.open-in-new-window), never the file manager (Thunar) (Go:
    /// `TestR4gNewWindowResolvesToBrowser`).
    #[test]
    fn r4g_new_window_resolves_to_browser() {
        let g = crate::seed_graph();
        let with_thunar = ResolveContext {
            on_screen: Some(Arc::new(|id: &str| {
                matches!(
                    id,
                    "browser.tab"
                        | "browser.tab-bar"
                        | "desktop.web-browser"
                        | "browser.window"
                        | "web.page"
                        | "web.site"
                        | "desktop.file-manager"
                        | "fm.window"
                        | "desktop.window"
                        | "window"
                )
            })),
            ..Default::default()
        };
        let cases = [
            ResolveContext::default(),
            r4g_browser_on_screen(),
            with_thunar,
        ];
        for rc in &cases {
            for req in [
                "open a new window",
                "open new window",
                "open a new window in the browser",
            ] {
                let res = resolve_local_ctx(&g, req, rc);
                let Some(res) = res else {
                    panic!("{req:?} -> nil, want act.open-in-new-window");
                };
                assert_eq!(
                    res.action_id, "act.open-in-new-window",
                    "{req:?} -> {res:?}, want act.open-in-new-window"
                );
                assert!(
                    !g.is_a(&res.concept_id, "desktop.file-manager")
                        && !g.is_a(&res.act_on, "desktop.file-manager"),
                    "{req:?} -> target {} (the file manager), want the browser's window",
                    res.concept_id
                );
            }
        }
    }

    /// "open a new window" after the file manager was opened is still the
    /// browser's new window: the follow-up never appends the previous subject
    /// (Go: `TestR4gNewWindowIsNotTurnedIntoFileManagerFollowup`).
    #[test]
    fn r4g_new_window_is_not_turned_into_file_manager_followup() {
        let g = crate::seed_graph();
        for prev in [
            "open file manager",
            "show the Downloads folder",
            "go to example.org",
            "open a browser",
        ] {
            if let Some(eff) = complete_followup(&g, "open a new window", prev) {
                panic!(
                    "after {prev:?}: CompleteFollowup(\"open a new window\") = {eff:?} (ok), want the request unchanged"
                );
            }
        }
        if let Some(eff) = complete_followup(&g, "open a new tab", "open file manager") {
            panic!("open a new tab after the file manager was rewritten as {eff:?}");
        }
    }

    /// "type example.org in the address bar and press enter": the address-bar
    /// way already pressed Enter; the trailing "press enter" clause is
    /// reported done, never pressed again or reported broken (Go:
    /// `TestR4gBareEnterAfterAddressBarIsDone`).
    #[test]
    fn r4g_bare_enter_after_address_bar_is_done() {
        let g = crate::seed_graph();
        for c in ["press enter", "hit enter", "then press enter"] {
            assert!(
                clause_is_bare_enter(&g, c),
                "{c:?} is not read as a bare Enter press"
            );
        }
        for c in ["press escape", "type example.org", "click the link hello"] {
            assert!(
                !clause_is_bare_enter(&g, c),
                "{c:?} was read as a bare Enter press"
            );
        }
        let site = Resolution {
            action_id: "act.open".into(),
            concept_id: "web.site".into(),
            ..Default::default()
        };
        assert!(
            step_submitted_with_enter(&g, Some(&site)),
            "opening a site in the address bar did not press Enter"
        );
        for last in [
            Some(Resolution {
                action_id: "act.click".into(),
                concept_id: "web.page.link".into(),
                ..Default::default()
            }),
            Some(Resolution {
                action_id: "act.open".into(),
                concept_id: "desktop.file-manager".into(),
                ..Default::default()
            }),
            Some(Resolution {
                action_id: "act.key".into(),
                concept_id: "display".into(),
                ..Default::default()
            }),
            None,
        ] {
            assert!(
                !step_submitted_with_enter(&g, last.as_ref()),
                "{last:?} was taken as a step that already pressed Enter"
            );
        }
        // Every clause of the compound request still resolves on its own.
        let cl = clauses("type example.org in the address bar and press enter");
        assert_eq!(cl.len(), 2, "clauses = {cl:?}, want 2");
        let rc = r4g_browser_on_screen();
        let res = resolve_local_ctx(&g, &cl[0], &rc);
        match res {
            Some(r) if r.concept_id == "web.site" && r.action_id == "act.open" => {}
            other => panic!(
                "clause {:?} -> {other:?}, want the site opened in the browser",
                cl[0]
            ),
        }
        assert!(
            clause_is_bare_enter(&g, &cl[1]),
            "clause {:?} is not a bare Enter press",
            cl[1]
        );
    }

    /// "download the link X" on a page is the page's link named X — whether
    /// the site is known or not, whether X is written plain, quoted or after
    /// "named", and whether X is a file name like "download-me.txt" or an
    /// archive name carrying a program word ("tar") (Go:
    /// `TestR4gDownloadLinkSelectsTheNamedLink`).
    #[test]
    fn r4g_download_link_selects_the_named_link() {
        let g = crate::seed_graph();
        let cases = [
            (
                "download the link hello-2.12.tar.gz",
                "download hello 2 12 tar gz",
                "act.download",
                "ftp.gnu.org",
            ),
            (
                "download the link hello-2.12.tar.gz",
                "download hello 2 12 tar gz",
                "act.download",
                "",
            ),
            (
                "download link hello-2.12.tar.gz",
                "download hello 2 12 tar gz",
                "act.download",
                "",
            ),
            (
                "download the link named hello-2.12.tar.gz",
                "hello 2 12 tar gz",
                "act.download",
                "",
            ),
            (
                "download the link 'hello-2.12.tar.gz'",
                "hello 2 12 tar gz",
                "act.download",
                "",
            ),
            (
                "download the link `hello-2.12.tar.gz`",
                "download hello 2 12 tar gz",
                "act.download",
                "",
            ),
            (
                "download the hello-2.12.tar.gz link",
                "download hello 2 12 tar gz",
                "act.download",
                "ftp.gnu.org",
            ),
            (
                "click the link hello-2.12.tar.gz",
                "hello 2 12 tar gz",
                "act.click",
                "",
            ),
            (
                "download the link hello-2.12",
                "download hello 2 12",
                "act.download",
                "",
            ),
            (
                "download the link download-me.txt",
                "download me txt",
                "act.download",
                "ftp.gnu.org",
            ),
            (
                "download the link download-me.txt",
                "download me txt",
                "act.download",
                "",
            ),
        ];
        for (req, sel, act, site) in cases {
            let mut rc = r4g_browser_on_screen();
            rc.site = site.to_string();
            let Some(res) = resolve_local_ctx(&g, req, &rc) else {
                panic!("[{site:?}] {req:?} -> nil");
            };
            assert_eq!(
                res.action_id, act,
                "[{site:?}] {req:?} -> action {}",
                res.action_id
            );
            assert_eq!(
                res.concept_id, "web.page.link",
                "[{site:?}] {req:?} -> target {}, want the page link (not the connection/archive)",
                res.concept_id
            );
            let got = res
                .params
                .get("select")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            assert_eq!(got, sel, "[{site:?}] {req:?} -> select {got:?}");
        }
        // "download the link" with no name at all is still the page's link
        // when the page is shown.
        let mut rc = r4g_browser_on_screen();
        rc.site = "ftp.gnu.org".into();
        let res = resolve_local_ctx(&g, "download the link", &rc);
        match res {
            Some(r) if r.concept_id == "web.page.link" && r.action_id == "act.download" => {}
            other => panic!("download the link -> {other:?}, want act.download on the page link"),
        }
    }

    /// The named link's text selects the right one on a listing: the
    /// version's digits must match ("hello-2.12.tar.gz" is not
    /// "hello-2.10.tar.gz"), and the pick is the phrase match, so a visible
    /// other version never wins (Go: `TestR4gVersionedLinkPick`).
    #[test]
    fn r4g_versioned_link_pick() {
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let target = Resolution {
            concept_id: "web.page.link".into(),
            act_on: "web.page.link".into(),
            action_id: "act.download".into(),
            params: std::collections::HashMap::from([(
                "select".to_string(),
                json!("hello 2 12 tar gz"),
            )]),
            ..Default::default()
        };
        let mut ep = Episode::default();
        ep.target = Some(Box::new(target));
        r.ep = Some(ep);
        let link = |text: &str| -> Arc<Instance> {
            let ev = Evidence {
                details: std::collections::HashMap::from([
                    ("text".to_string(), json!(text)),
                    ("word".to_string(), json!(text)),
                    ("line".to_string(), json!(text)),
                    ("file".to_string(), json!(true)),
                ]),
                ..Default::default()
            };
            Arc::new(Instance {
                concept_id: "web.page.link".into(),
                identified: true,
                anchor: Some(Arc::new(ev)),
                ..Default::default()
            })
        };
        let want = link("hello-2.12.tar.gz");
        let other = link("hello-2.10.tar.gz");
        // A selector that keeps the request's verb word ("download hello 2
        // 12 tar gz") still finds its link by the phrase after the verb.
        if let Some(t) = r.ep.as_mut().and_then(|e| e.target.as_mut()) {
            t.params
                .insert("select".to_string(), json!("download hello 2 12 tar gz"));
        }
        assert!(
            r.phrase_match(&want) && !r.phrase_match(&other),
            "verb-worded selector: phrase_match(want)={} phrase_match(other)={}",
            r.phrase_match(&want),
            r.phrase_match(&other)
        );
        if let Some(t) = r.ep.as_mut().and_then(|e| e.target.as_mut()) {
            t.params
                .insert("select".to_string(), json!("hello 2 12 tar gz"));
        }
        assert!(
            r.phrase_match(&want),
            "the named link hello-2.12.tar.gz is not a phrase match"
        );
        assert!(
            !r.phrase_match(&other),
            "hello-2.10.tar.gz was taken for the named hello-2.12.tar.gz"
        );
        let sw = r.instance_text_match(&want);
        let so = r.instance_text_match(&other);
        assert!(
            sw > so,
            "instanceTextMatch: named {sw}, other version {so} — the named link must win"
        );
        // A selector without a version still matches by its words.
        if let Some(t) = r.ep.as_mut().and_then(|e| e.target.as_mut()) {
            t.params.insert("select".to_string(), json!("hello tar gz"));
        }
        assert_ne!(
            r.instance_text_match(&other),
            0,
            "hello-2.10.tar.gz does not match the words hello tar gz"
        );
        // A version the page does not have is an anchor: another version is
        // not clicked in its place.
        let fields: Vec<String> = "hello 2 12 tar gz"
            .split_whitespace()
            .map(str::to_string)
            .collect();
        assert!(
            contains_page_anchor(&fields),
            "a versioned selector is not recognized as anchored"
        );
    }
}

#[cfg(test)]
mod r4a_browser_tests {
    use super::*;
    use crate::test_support::*;

    /// The resolution context of a browser page on screen at the given site
    /// (Go: `r4aBrowserCtx`).
    fn r4a_browser_ctx(site: &str) -> ResolveContext {
        ResolveContext {
            site: site.to_string(),
            on_screen: Some(Arc::new(|id: &str| {
                id == "desktop.web-browser"
                    || id == "web.page"
                    || id == "browser.viewport"
                    || id == "browser.tab"
            })),
            ..Default::default()
        }
    }

    fn details(pairs: &[(&str, Value)]) -> HashMap<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect()
    }

    /// A page has its own Download button and Downloads link beside the
    /// browser's own downloads button: what the request says is clicked on
    /// the page is the page's element, and "download(s)" is its label —
    /// act.click with the label as the selector, never the browser's download
    /// action.
    ///
    /// Go: `TestR4aPageDownloadElementIsClicked` (r4a_fixes_test.go).
    #[test]
    fn test_r4a_page_download_element_is_clicked() {
        let g = seed_graph();
        let cases: &[(&str, &str, &str, &str, &str)] = &[
            (
                "python.org",
                "click on downloads button",
                "web.page.button",
                "act.click",
                "download",
            ),
            (
                "python.org",
                "click on the download button",
                "web.page.button",
                "act.click",
                "download",
            ),
            (
                "python.org",
                "open the download page",
                "web.page.link",
                "act.click",
                "download",
            ),
            (
                "python.org",
                "open download page",
                "web.page.link",
                "act.click",
                "download",
            ),
            (
                "python.org",
                "open downloads",
                "web.page.link",
                "act.click",
                "download",
            ),
            (
                "python.org",
                "open the docs page",
                "web.page.link",
                "act.click",
                "doc",
            ),
            (
                "download.freebsd.org",
                "click on checksum link, sha512 one",
                "web.page.link",
                "act.click",
                "checksum sha512",
            ),
            (
                "download.freebsd.org",
                "open download page",
                "web.page.link",
                "act.click",
                "download",
            ),
            (
                "kernel.org",
                "download version 6.1.197",
                "web.page.link",
                "act.download",
                "version 6 1 197",
            ),
            (
                "kernel.org",
                "download the link hello-2.12.1.tar.gz",
                "web.page.link",
                "act.download",
                "download hello 2 12 1 tar gz",
            ),
            (
                "python.org",
                "click the sha512 link",
                "web.page.link",
                "act.click",
                "sha512",
            ),
            (
                "python.org",
                "checksum sha512 link",
                "web.page.link",
                "act.click",
                "checksum sha512",
            ),
        ];
        let mut errors: Vec<String> = Vec::new();
        for (site, text, concept, action, sel) in cases {
            let ctx = r4a_browser_ctx(site);
            let Some(res) = resolve_local_ctx(&g, text, &ctx) else {
                errors.push(format!("{text:?} ({site}) resolved to nothing"));
                continue;
            };
            if res.concept_id != *concept || res.action_id != *action {
                errors.push(format!(
                    "{text:?} -> {}/{}, want {concept}/{action}",
                    res.concept_id, res.action_id
                ));
                continue;
            }
            let got = param_str(&res, "select");
            if got != *sel {
                errors.push(format!("{text:?} select = {got:?}, want {sel:?}"));
            }
        }
        // The browser's own interface and other programs are not page elements.
        for req in [
            "click the address bar",
            "click the browser's menu button",
            "open terminal",
        ] {
            let ctx = r4a_browser_ctx("python.org");
            if let Some(res) = resolve_local_ctx(&g, req, &ctx) {
                if res.concept_id == "web.page.element" {
                    errors.push(format!("{req:?} resolved to a page element ({res:?})"));
                }
            }
        }
        // A site address stays a site even with a browser page open.
        let ctx = r4a_browser_ctx("example.com");
        match resolve_local_ctx(&g, "open python.org", &ctx) {
            Some(res) if res.concept_id == "web.site" => {}
            other => errors.push(format!("open python.org -> {other:?}, want web.site")),
        }
        assert!(errors.is_empty(), "{}", errors.join("\n"));
    }

    /// "click 'Dismiss for 7 days'" finds the banner button on the page quoted
    /// or unquoted: the quoted phrase (or the words after the verb) is the
    /// selector and the element is a page element whose own reading names it.
    ///
    /// Go: `TestR4aQuotedAndUnquotedBannerText` (r4a_fixes_test.go).
    #[test]
    fn test_r4a_quoted_and_unquoted_banner_text() {
        let g = seed_graph();
        for text in [
            "click 'Dismiss for 7 days'",
            r#"click "Dismiss for 7 days""#,
            "click Dismiss for 7 days",
        ] {
            let ctx = r4a_browser_ctx("python.org");
            let Some(res) = resolve_local_ctx(&g, text, &ctx) else {
                panic!("{text:?} -> nil, want web.page.element/act.click");
            };
            assert!(
                res.concept_id == "web.page.element" && res.action_id == "act.click",
                "{text:?} -> {res:?}, want web.page.element/act.click"
            );
            let sel = param_str(&res, "select");
            assert!(
                sel.contains("dismiss") && sel.contains("7"),
                "{text:?} select = {sel:?}, want the banner's words (dismiss … 7)"
            );
        }
    }

    /// The anchored match: a digit is read reliably where letters may be
    /// misread, and the prompt's words keep their lengths on both sides of it.
    ///
    /// Go: `TestR4aAnchoredMatch` (r4a_fixes_test.go).
    #[test]
    fn test_r4a_anchored_match() {
        let mine = |sel: &[&str], hay: &str| -> usize {
            let sel: Vec<String> = sel.iter().map(|s| s.to_string()).collect();
            let hw: Vec<String> = reader_norm(hay)
                .split_whitespace()
                .map(|s| s.to_string())
                .collect();
            anchored_tokens(&sel, &hw).len()
        };
        for (sel, hay, min) in [
            (&["dismiss", "7", "days"][..], "Dismiss for 7 days", 3usize),
            // the letter reader misread "Dismiss" (7 letters, same length): the
            // anchor 7 and the word lengths (7, 3, 4) still find the row.
            (&["dismiss", "7", "days"][..], "Dlsniss for 7 days", 3),
            (
                &["checksum", "sha512"][..],
                "CHECKSUM.SHA512-FreeBSD-15.2-RELEASE-amd64",
                2,
            ),
            (
                &["checksum", "sha512"][..],
                "CHECKSUM.SHA256-FreeBSD-15.2-RELEASE-amd64",
                0,
            ),
            (&["version", "6", "1", "197"][..], "6.1.197", 1),
            (&["version", "6", "1", "197"][..], "6.6.100", 0),
        ] {
            let got = mine(sel, hay);
            assert!(
                got >= min,
                "anchoredTokens({sel:?}, {hay:?}) = {got}, want >= {min}"
            );
        }
        // The anchored match never matches a row without the anchor: the sha256
        // row (read right or with the document's font misreads) is not sha512.
        for hay in [
            "CHECKSUM.SHA256-FreeBSD-15.2-RELEASE-amd64",
            "CwHECKsuM.sHm56-Freel] ]:wsD-15.2-RELEAsE-amd6/:",
        ] {
            let got = mine(&["checksum", "sha512"], hay);
            assert_eq!(got, 0, "sha512 matched the sha256 row {hay:?}");
        }
        // The misread sha512 row ("SHA512" read as "sHm12") is still chosen: its
        // digits 12 are the selector's 512 in order, and its word has its length.
        let got = mine(
            &["checksum", "sha512"],
            "CwHECKsuM.sHm12-Freel] ]:wsD-15.2-RELEAsE-amd6/:",
        );
        assert!(got >= 1, "the misread sha512 row was not matched ({got})");
    }

    /// "add to favorite" is the browser's bookmark (Ctrl+D); "open devtools"
    /// is the browser's developer tools (Ctrl+Shift+I). Both are the browser
    /// open now, never the GNOME dash or a generic open.
    ///
    /// Go: `TestR4aBookmarkAndDevtools` (r4a_fixes_test.go).
    #[test]
    fn test_r4a_bookmark_and_devtools() {
        let g = seed_graph();
        let sp = new_test_space();
        let ctx = r4a_browser_ctx("python.org");
        for (text, act, prim, key) in [
            ("add to favorite", "act.bookmark", "act.key", "ctrl+d"),
            ("add to favourites", "act.bookmark", "act.key", "ctrl+d"),
            ("bookmark this page", "act.bookmark", "act.key", "ctrl+d"),
            ("open devtools", "act.devtools", "act.key", "ctrl+shift+i"),
            (
                "open developer tools",
                "act.devtools",
                "act.key",
                "ctrl+shift+i",
            ),
        ] {
            let Some(res) = resolve_local_ctx(&g, text, &ctx) else {
                panic!("{text:?} resolved to nothing");
            };
            assert!(
                res.action_id == act && res.concept_id == "desktop.web-browser",
                "{text:?} -> {}/{}, want desktop.web-browser/{act}",
                res.concept_id,
                res.action_id
            );
            let plans = sp.plans(&res.action_id, &res.act_on);
            assert!(
                !plans.is_empty() && plans[0].primitive == prim,
                "{text:?} plans = {plans:?}, want {prim}"
            );
            let got = plan_param(&plans[0], "key");
            assert_eq!(got, key, "{text:?} plan key = {got:?}, want {key:?}");
        }
    }

    /// A click on a page element that starts a download expects the file in
    /// Downloads (and the page loading as the other outcome) — not a page
    /// content change that never comes.
    ///
    /// Go: `TestR4aDownloadClickExpectation` (r4a_fixes_test.go).
    #[test]
    fn test_r4a_download_click_expectation() {
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        // A page Download button picked by its label.
        let res = Resolution {
            act_on: "web.page.button".to_string(),
            concept_id: "web.page.button".to_string(),
            action_id: "act.click".to_string(),
            params: details(&[("select", json!("download"))]),
            ..Default::default()
        };
        r.ep = Some(Episode {
            target: Some(Box::new(res.clone())),
            ..Default::default()
        });
        let inst = Arc::new(Instance {
            concept_id: "web.page.button".to_string(),
            anchor: Some(Arc::new(Evidence {
                details: details(&[
                    ("text", json!("Download")),
                    ("word", json!("Download")),
                    ("line", json!("Download")),
                ]),
                ..Default::default()
            })),
            ..Default::default()
        });
        assert!(
            r.is_page_download(&res, Some(&inst)),
            "click on the page's Download button is not recognized as a download"
        );
        let exps = r.expectations(
            &res,
            &Plan {
                goal: "act.click".to_string(),
                primitive: "act.click".to_string(),
                ..Default::default()
            },
            &inst,
        );
        let has_downloaded = exps.iter().any(|e| e.relation == "downloaded");
        let has_page = exps.iter().any(|e| e.relation == "content-changed");
        assert!(
            has_downloaded && has_page,
            "download click expectations = {exps:?}, want the downloaded file (and the page load)"
        );
        // A file link (detail "file") on the page is a download too.
        let res = Resolution {
            act_on: "web.page.link".to_string(),
            concept_id: "web.page.link".to_string(),
            action_id: "act.click".to_string(),
            params: details(&[("select", json!("hello"))]),
            ..Default::default()
        };
        r.ep = Some(Episode {
            target: Some(Box::new(res.clone())),
            ..Default::default()
        });
        let file_inst = Instance {
            concept_id: "web.page.link".to_string(),
            anchor: Some(Arc::new(Evidence {
                details: details(&[
                    ("word", json!("hello-2.12.1.tar.gz")),
                    ("file", json!(true)),
                ]),
                ..Default::default()
            })),
            ..Default::default()
        };
        assert!(
            r.is_page_download(&res, Some(&file_inst)),
            "click on a file link is not recognized as a download"
        );
        // A plain page link that changes the page is not a download.
        let res = Resolution {
            act_on: "web.page.link".to_string(),
            concept_id: "web.page.link".to_string(),
            action_id: "act.click".to_string(),
            params: details(&[("select", json!("docs"))]),
            ..Default::default()
        };
        r.ep = Some(Episode {
            target: Some(Box::new(res.clone())),
            ..Default::default()
        });
        let plain = Instance {
            concept_id: "web.page.link".to_string(),
            anchor: Some(Arc::new(Evidence {
                details: details(&[("text", json!("Docs")), ("line", json!("Docs"))]),
                ..Default::default()
            })),
            ..Default::default()
        };
        assert!(
            !r.is_page_download(&res, Some(&plain)),
            "a plain page link was taken for a download"
        );
    }

    /// newDownloadSince reports a browser download the moment it starts under
    /// its temporary name, as the finished file name.
    ///
    /// Go: `TestR4aNewDownloadDuringTransfer` (r4a_fixes_test.go).
    #[test]
    fn test_r4a_new_download_during_transfer() {
        let dir = TempDir::new("r4a-dl");
        let old_home = std::env::var_os("HOME");
        // SAFETY: only this test sets HOME, and it restores it below.
        unsafe { std::env::set_var("HOME", dir.str()) };
        std::fs::create_dir_all(dir.join("Downloads")).expect("create Downloads");
        std::fs::write(
            dir.join("Downloads/hello-2.12.1.tar.gz.crdownload"),
            vec![b'x'; 1024],
        )
        .expect("write .crdownload");
        {
            let mut w = DOWNLOAD_WATCH.lock().unwrap_or_else(|e| e.into_inner());
            w.size.clear();
            w.since.clear();
        }
        let (p, ok) = new_download_since(chrono::Utc::now() - chrono::Duration::seconds(5));
        match old_home {
            Some(v) => unsafe { std::env::set_var("HOME", v) },
            None => unsafe { std::env::remove_var("HOME") },
        }
        assert!(
            ok,
            "a .crdownload file landing in Downloads was not reported"
        );
        let want = format!("{}/Downloads/hello-2.12.1.tar.gz", dir.str());
        assert_eq!(p, want, "newDownloadSince = {p:?}, want {want:?}");
    }
}

/// Go: `page_buttons_test.go` — a browser page on screen is the context of a
/// request about the page's elements even when the site is not known; the
/// named button is picked by its words, never the first one; and a described
/// look takes the colour family before its flavours.
#[cfg(test)]
mod page_buttons_tests {
    use super::*;
    use crate::test_support::FrameSource;
    use crate::test_support::{
        FakeActuator, FakeReporter, draw_page_text_embedded, draw_page_text_font, fill,
        frame_capture, new_synth_screen, new_test_space, probe, wide_page_font,
    };
    use std::time::Duration;

    fn browser_x11_json(id: u32, title: &str, class: &str, active: bool, w: Rect) -> String {
        format!(
            r#"{{"windows":[{{"id":{id},"title":{title:?},"class":{class:?},"instance":{class:?},"type":"normal","x":{},"y":{},"width":{},"height":{},"active":{active},"state":[]}}]}}"#,
            w.x0,
            w.y0,
            w.w(),
            w.h()
        )
    }

    /// Draws a browser window with a tab strip of real-text tab labels and an
    /// address bar (Go: `paintBrowserScreen`).
    fn paint_browser_screen(tabs: &[&str], title: &str, url: &str) -> Frame {
        // Go draws the page with `widePageFont` (a regular sans font); the
        // embedded JetBrains Mono is the fallback when none is installed.
        let raw = wide_page_font();
        let draw =
            |img: &mut Frame, text: &str, size: f32, color: [u8; 4], x: i32, y: i32| -> Rect {
                match &raw {
                    Some(r) => draw_page_text_font(img, r, text, size, color, x, y),
                    None => draw_page_text_embedded(img, text, size, color, x, y),
                }
            };
        let mut img = new_synth_screen(1920, 1080).img;
        let win = Rect::new(200, 100, 1700, 900);
        fill(&mut img, win, [0xf2, 0xf2, 0xf2, 255]);
        fill(
            &mut img,
            Rect::new(win.x0, win.y0, win.x1, win.y0 + 28),
            [0xc8, 0xc8, 0xc8, 255],
        );
        let _ = draw_page_text_embedded(
            &mut img,
            title,
            16.0,
            [20, 20, 20, 255],
            win.x0 + win.w() / 2 - 60,
            win.y0 + 5,
        );
        let mut x = win.x0 + 24;
        for name in tabs {
            let r = draw(&mut img, name, 16.0, [20, 20, 20, 255], x, win.y0 + 36);
            x = r.x1 + 70;
            let _ = draw(&mut img, "x", 12.0, [20, 20, 20, 255], x, win.y0 + 40);
            x += 90;
        }
        let _ = draw_page_text_embedded(
            &mut img,
            url,
            14.0,
            [20, 20, 20, 255],
            win.x0 + 400,
            win.y0 + 72,
        );
        fill(
            &mut img,
            Rect::new(win.x0 + 10, win.y0 + 100, win.x1 - 10, win.y1 - 10),
            [0xfa, 0xfa, 0xfa, 255],
        );
        img
    }

    /// Paints a browser window whose page shows a row of three gold buttons
    /// with red labels, as freebsd.org does, and returns the image and the
    /// buttons' boxes (Go: `goldButtonPage`).
    fn gold_button_page() -> (Frame, Vec<Rect>) {
        let mut img = paint_browser_screen(
            &["The FreeBSD Project"],
            "The FreeBSD Project - Chromium",
            "download.freebsd.org/releases/arm64/aarch64/ISO-IMAGES/15.2/",
        );
        let gold = [250, 204, 46, 255];
        let label = [153, 0, 0, 255];
        let mut boxes: Vec<Rect> = Vec::new();
        let mut x = 480;
        for (text, w) in [("amd64", 62), ("aarch64", 74), ("other", 56)] {
            fill(&mut img, Rect::new(x, 420, x + w, 446), gold);
            match wide_page_font() {
                Some(r) => {
                    let _ = draw_page_text_font(&mut img, &r, text, 14.0, label, x + 8, 424);
                }
                None => {
                    let _ = draw_page_text_embedded(&mut img, text, 14.0, label, x + 8, 424);
                }
            }
            boxes.push(Rect::new(x, 420, x + w, 446));
            x += w + 6;
        }
        (img, boxes)
    }

    fn page_button_runner(s: &Arc<Space>, img: Frame, request: &str) -> Runner {
        let src = FrameSource::new(vec![Arc::new(img)]);
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "amd64".into(),
            request: request.to_string(),
            reporter: Some(rep),
            actuator: Some(act),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(Arc::new(|_ctx: &Ctx| {
                Ok(browser_x11_json(
                    7,
                    "The FreeBSD Project - Chromium",
                    "Chromium-browser",
                    true,
                    Rect::new(200, 100, 1700, 900),
                ))
            })),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        })
    }

    /// A browser page on screen is the context of a request about the page's
    /// elements even when the site is not known (Go:
    /// `TestPageElementResolutionWithABrowserOnly`).
    #[test]
    fn page_element_resolution_with_a_browser_only() {
        let g = crate::seed_graph();
        let rc = ResolveContext {
            on_screen: Some(Arc::new(|id: &str| {
                matches!(
                    id,
                    "desktop.web-browser" | "web.page" | "browser.viewport" | "app.chromium"
                )
            })),
            ..Default::default()
        };
        for (text, concept, sel) in [
            ("click on the button amd64", "web.page.button", "amd64"),
            (
                "press on the orange button amd64",
                "web.page.button",
                "amd64",
            ),
            ("click the link amd64", "web.page.link", "amd64"),
        ] {
            let Some(res) = resolve_local_ctx(&g, text, &rc) else {
                panic!("{text:?} resolved to nothing");
            };
            assert_eq!(
                (res.concept_id.as_str(), res.action_id.as_str()),
                (concept, "act.click"),
                "{text:?} -> {}/{}, want {concept}/act.click",
                res.concept_id,
                res.action_id
            );
            let got = res
                .params
                .get("select")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            assert_eq!(got, sel, "{text:?} select = {got:?}");
        }
        // The browser's own interface, or another program's, is not a page element.
        for req in [
            "click the browser's menu button",
            "click the button in the terminal",
            "press the calculator's button",
        ] {
            if let Some(res) = resolve_local_ctx(&g, req, &rc) {
                assert_ne!(
                    res.concept_id, "web.page.button",
                    "{req:?} resolved to a page button ({res:?})"
                );
            }
        }
        // Without a browser on screen the words are the desktop's button.
        let res = resolve_local(&g, "click on the button amd64").unwrap_or_else(|| {
            panic!("no browser: click on the button amd64 -> nil, want desktop.button")
        });
        assert_eq!(res.concept_id, "desktop.button");
    }

    /// The words of the request pick the page button whose label reads as they
    /// do: "the button amd64" is the amd64 button, never the first button of
    /// the row (Go: `TestRecognizePicksTheNamedPageButton`).
    #[test]
    fn recognize_picks_the_named_page_button() {
        let (img, boxes) = gold_button_page();
        let s = new_test_space();
        let mut r = page_button_runner(&s, img, "click on the button amd64");
        let res = resolve_local_ctx(
            &s.graph().clone(),
            "click on the button amd64",
            &ResolveContext {
                on_screen: Some(Arc::new(|id: &str| {
                    id == "desktop.web-browser" || id == "web.page"
                })),
                ..Default::default()
            },
        );
        let res = res.unwrap_or_else(|| panic!("resolution = nil, want web.page.button"));
        assert_eq!(res.concept_id, "web.page.button");
        if let Some(ep) = r.ep.as_mut() {
            ep.target = Some(Box::new(res));
        }
        let inst = r
            .recognize(&Ctx::background(), "web.page.button")
            .unwrap_or_else(|| panic!("no page button recognized"));
        let (cx, cy) = inst.rect.center();
        assert!(
            boxes[0].pad(2).contains_point(cx, cy),
            "the click would land at ({cx},{cy}), want the amd64 button {:?} (read {:?})",
            boxes[0],
            inst.anchor
                .as_ref()
                .map(|a| a.detail_string("text"))
                .unwrap_or_default()
        );
        let got = inst
            .anchor
            .as_ref()
            .map(|a| a.detail_string("text"))
            .unwrap_or_default();
        assert!(
            got.to_lowercase().contains("amd64"),
            "button label = {got:?}, want amd64"
        );
    }

    /// When the page has buttons and none of them is the one named, the engine
    /// says so — it does not click another button (Go:
    /// `TestRecognizeSaysWhenNoPageButtonMatches`).
    #[test]
    fn recognize_says_when_no_page_button_matches() {
        let (img, _) = gold_button_page();
        let s = new_test_space();
        let mut r = page_button_runner(&s, img, "click on the button arm");
        let target = Resolution {
            concept_id: "web.page.button".into(),
            concept_name: "page button".into(),
            action_id: "act.click".into(),
            act_on: "web.page.button".into(),
            params: std::collections::HashMap::from([(
                "select".to_string(),
                serde_json::json!("arm"),
            )]),
            ..Default::default()
        };
        if let Some(ep) = r.ep.as_mut() {
            ep.target = Some(Box::new(target));
        }
        if let Some(inst) = r.recognize(&Ctx::background(), "web.page.button") {
            panic!(
                "recognized {:?} ({:?}) for the selector 'arm', want nothing",
                inst.rect,
                inst.anchor
                    .as_ref()
                    .map(|a| a.detail_string("text"))
                    .unwrap_or_default()
            );
        }
        assert!(
            r.selector_miss
                .contains("no button matching \"arm\" on the page"),
            "selector_miss = {:?}, want the honest answer",
            r.selector_miss
        );
        assert!(
            r.selector_miss.contains("3 buttons"),
            "selector_miss = {:?}, want the count of the buttons seen",
            r.selector_miss
        );
    }

    /// A described look finds the things of its own colour family first: on a
    /// page with gold buttons under a dark red bar, "the orange button" is a
    /// gold one and never a piece of the bar; the bar's red is taken only when
    /// nothing orange is there (Go: `TestLookTakesTheFamilyBeforeItsFlavours`).
    #[test]
    fn look_takes_the_family_before_its_flavours() {
        let (mut img, boxes) = gold_button_page();
        // A dark red bar across the page, above the buttons (the site's nav bar).
        fill(&mut img, Rect::new(210, 200, 1690, 250), [171, 43, 40, 255]);
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        s.set_visual_hints(parse_visual_hints("press on the orange button amd64"));
        let page = Rect::new(210, 200, 1690, 890);
        let scope = Scope {
            space: Some(s.clone()),
            rect: page,
            concept_id: "web.page.button".into(),
            ..Default::default()
        };
        let evs = probe(&LookProber, &obs, scope);
        assert_eq!(
            evs.len(),
            3,
            "the orange look found {} things ({:?}), want the 3 gold buttons",
            evs.len(),
            evs.iter().map(|e| e.rect).collect::<Vec<_>>()
        );
        // Each gold button is found, and each is labelled by its own text read
        // against its fill (the best-fitting first, so not left to right).
        let mut labels: std::collections::HashSet<String> = std::collections::HashSet::new();
        for e in &evs {
            let hit = boxes.iter().any(|b| {
                let inter = e.rect.intersection(b);
                b.pad(2).contains_rect(&inter) && inter.area() * 100 >= b.area() * 80
            });
            assert!(
                hit,
                "look at {:?} is not one of the gold buttons {boxes:?}",
                e.rect
            );
            labels.insert(e.detail_string("text"));
        }
        for want in ["amd64", "aarch64", "other"] {
            assert!(
                labels.contains(want),
                "the button labels are {labels:?}, want {want:?} among them"
            );
        }
        // Only a red button on the page: the orange look takes red as its last
        // resort (a site's "orange" button may be painted a red-orange).
        let (mut img2, _) = gold_button_page();
        fill(
            &mut img2,
            Rect::new(210, 200, 1690, 250),
            [171, 43, 40, 255],
        );
        fill(
            &mut img2,
            Rect::new(470, 410, 720, 456),
            [250, 250, 250, 255],
        ); // the gold row away
        fill(&mut img2, Rect::new(560, 420, 660, 450), [200, 60, 40, 255]); // a red-orange button
        let obs2 = s.new_observation(
            Some(Arc::new(img2)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let scope2 = Scope {
            space: Some(s.clone()),
            rect: page,
            concept_id: "web.page.button".into(),
            ..Default::default()
        };
        let evs2 = probe(&LookProber, &obs2, scope2);
        let found = evs2.iter().any(|e| e.rect.contains_point(610, 435));
        assert!(
            found,
            "with nothing orange, the red bar was not taken as a last resort: {:?}",
            evs2.iter().map(|e| e.rect).collect::<Vec<_>>()
        );
    }

    /// A described look ("the orange button amd64") finds the gold buttons on
    /// the page: the words of the request still pick which of them is acted
    /// on (Go: `TestRecognizeLookPicksTheNamedGoldButton`).
    #[test]
    fn recognize_look_picks_the_named_gold_button() {
        let (img, boxes) = gold_button_page();
        let req = "press on the orange button amd64";
        let s = new_test_space();
        let mut r = page_button_runner(&s, img, req);
        s.set_visual_hints(parse_visual_hints(req));
        s.set_look_target("web.page.button");
        let target = Resolution {
            concept_id: "web.page.button".into(),
            concept_name: "page button".into(),
            action_id: "act.click".into(),
            act_on: "web.page.button".into(),
            params: std::collections::HashMap::from([
                ("select".to_string(), serde_json::json!("amd64")),
                ("site".to_string(), serde_json::json!("")),
            ]),
            ..Default::default()
        };
        if let Some(ep) = r.ep.as_mut() {
            ep.target = Some(Box::new(target));
        }
        let inst = r
            .recognize(&Ctx::background(), "web.page.button")
            .unwrap_or_else(|| {
                panic!(
                    "no page button recognized (selector_miss={:?})",
                    r.selector_miss
                )
            });
        let (cx, cy) = inst.rect.center();
        assert!(
            boxes[0].pad(2).contains_point(cx, cy),
            "the click would land at ({cx},{cy}), want the amd64 button {:?} (label {:?})",
            boxes[0],
            inst.anchor
                .as_ref()
                .map(|a| a.detail_string("text"))
                .unwrap_or_default()
        );
    }
}

/// Go: `browserchrome_test.go` (the address-field shapes) and
/// `browserui_test.go` (`sameSite`, `wordNamesFile`).
#[cfg(test)]
mod browserchrome_misc_tests {
    use super::*;
    use crate::test_support::{fill, new_synth_screen, new_test_space};
    use std::time::Duration;

    /// An empty address bar drawn as an outline (a 2 px coloured border) is
    /// found as the field (Go: `TestBrowserAddressFieldFromOutline`).
    #[test]
    fn browser_address_field_from_outline() {
        let mut img = new_synth_screen(1920, 1080).img;
        fill(&mut img, Rect::new(0, 27, 1920, 1080), [255, 255, 255, 255]);
        fill(&mut img, Rect::new(0, 27, 1920, 61), [211, 227, 253, 255]); // the tab strip
        // The field outline: x 132..1824, y 72..107 (a 2 px blue border).
        let blue = [21, 94, 210, 255];
        fill(&mut img, Rect::new(132, 72, 1824, 74), blue);
        fill(&mut img, Rect::new(132, 105, 1824, 107), blue);
        fill(&mut img, Rect::new(132, 72, 134, 107), blue);
        fill(&mut img, Rect::new(1822, 72, 1824, 107), blue);
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let px = Pixels::new(obs.clone(), "debug");
        let got = browser_address_field(&px, Rect::new(0, 27, 1920, 1080), 61);
        assert!(
            !got.is_empty(),
            "the empty address bar was not found from its outline"
        );
        assert!(
            abs64(got.x0 - 132) <= 12
                && abs64(got.x1 - 1824) <= 12
                && abs64(got.y0 - 72) <= 6
                && abs64(got.y1 - 107) <= 6,
            "field = {got:?}, want about {{132 72 1824 107}}"
        );
    }

    /// A field drawn as a filled band of its own colour on the toolbar
    /// (Firefox) is read as well (Go: `TestBrowserAddressFieldFromFilledBand`).
    #[test]
    fn browser_address_field_from_filled_band() {
        let mut img = new_synth_screen(1920, 1080).img;
        fill(&mut img, Rect::new(0, 27, 1920, 1080), [240, 241, 244, 255]); // the toolbar's grey
        fill(
            &mut img,
            Rect::new(200, 80, 1700, 112),
            [255, 255, 255, 255],
        ); // the white field
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let px = Pixels::new(obs.clone(), "debug");
        let got = browser_address_field(&px, Rect::new(0, 27, 1920, 1080), 61);
        assert!(!got.is_empty(), "the filled address bar was not found");
        assert!(
            abs64(got.x0 - 200) <= 16
                && abs64(got.x1 - 1700) <= 16
                && abs64(got.y0 - 80) <= 6
                && abs64(got.y1 - 112) <= 6,
            "field = {got:?}, want about {{200 80 1700 112}}"
        );
    }

    /// A site name read off the address bar ("kernel.org" read as
    /// "kerneI.org", "kernel.or") is the same site as the one the request
    /// names (Go: `TestSameSiteName`).
    #[test]
    fn same_site_name_matches_misread_hosts() {
        for (a, b, want) in [
            ("kernel.org", "kernel", true),
            ("kerneI.org", "kernel", true),
            ("kernel.or", "kernel", true),
            ("github.com", "kernel", false),
            ("example", "", false),
        ] {
            assert_eq!(same_site(a, b), want, "same_site({a:?}, {b:?})");
        }
    }

    /// The page's links and rows: a word that names a file is a download
    /// link (Go: `TestWordNamesFile`).
    #[test]
    fn word_names_file_reads_the_archive_words() {
        let g = crate::seed_graph();
        for w in ["tarball", "tarba[(l", "tar.xz", "zip"] {
            assert!(word_names_file(Some(&g), w), "{w:?} should name a file");
        }
        for w in ["pgp", "patch", "browse"] {
            assert!(
                !word_names_file(Some(&g), w),
                "{w:?} should not name a file"
            );
        }
        let aliases = g
            .get("file.archive")
            .map(|c| c.aliases.join(","))
            .unwrap_or_default();
        assert!(
            aliases.contains("tarball"),
            "file.archive has no tarball alias: {aliases:?}"
        );
    }
}

#[cfg(test)]
mod browserui_suite_tests {
    use super::*;
    use crate::test_support::*;

    /// Go: `TestSameSiteName` (browserui_test.go).
    #[test]
    fn test_same_site_name() {
        for (a, b, want) in [
            ("kernel.org", "kernel", true),
            ("kerneI.org", "kernel", true),
            ("kernel.or", "kernel", true),
            ("github.com", "kernel", false),
            ("example", "", false),
        ] {
            let got = same_site_name(a, b);
            assert_eq!(got, want, "sameSite({a:?}, {b:?}) = {got}, want {want}");
        }
    }

    /// The version of a downloaded file picks its row on the page even when a
    /// digit is misread: "7.3.11" read as "7.3.)1" still starts with 731.
    ///
    /// Go: `TestVersionInLine` (browserui_test.go).
    #[test]
    fn test_version_in_line() {
        let line = "stable 7.3.)1 2()26--12-23 [tarba[(l pgp patch [inc. patchl [vievV diff browse [changelog]";
        assert!(
            version_in_line(line, "7.3.11"),
            "the stable row must match 7.3.11"
        );
        assert!(
            !version_in_line(
                "rnainl.ine-. 7.4 2()2%12-2() [tarball] [pgp] patch",
                "7.3.11"
            ),
            "the mainline row must not match 7.3.11"
        );
        let got = version_in("linux-7.3.11.tar.xz");
        assert_eq!(got, "7.3.11", "versionIn = {got:?}");
    }

    /// The signature is looked for next to the archive: a ".tar.sign" signs
    /// the uncompressed tar of "linux-7.3.11.tar.xz".
    ///
    /// Go: `TestFindSignatureFor` (browserui_test.go).
    #[test]
    fn test_find_signature_for() {
        let dir = TempDir::new("sig");
        let archive = dir.join("linux-7.3.11.tar.xz");
        std::fs::write(&archive, b"x").expect("write archive");
        let sig = find_signature_for(&archive);
        assert_eq!(sig, "", "no signature was written yet, found {sig:?}");
        let sig_path = dir.join("linux-7.3.11.tar.sign");
        std::fs::write(&sig_path, b"sig").expect("write sig");
        let sig = find_signature_for(&archive);
        assert_eq!(
            sig, sig_path,
            "findSignatureFor = {sig:?}, want {sig_path:?}"
        );
        let cmd = unpack_command("linux-7.3.11.tar.xz");
        assert_eq!(
            cmd, "tar -xf 'linux-7.3.11.tar.xz'",
            "unpackCommand = {cmd:?}"
        );
        let cmd = unpack_command("notes.txt");
        assert_eq!(cmd, "", "a text file is not an archive: {cmd:?}");
    }

    /// The page's links and rows: a link read from the page carries its row's
    /// text; a word that names a file is a download link.
    ///
    /// Go: `TestWordNamesFile` (browserui_test.go).
    #[test]
    fn test_word_names_file() {
        let g = seed_graph();
        for w in ["tarball", "tarba[(l", "tar.xz", "zip"] {
            assert!(word_names_file(Some(&g), w), "{w:?} should name a file");
        }
        for w in ["pgp", "patch", "browse"] {
            assert!(
                !word_names_file(Some(&g), w),
                "{w:?} should not name a file"
            );
        }
        let aliases = g
            .get("file.archive")
            .map(|c| c.aliases.join(","))
            .unwrap_or_default();
        assert!(
            aliases.contains("tarball"),
            "file.archive has no tarball alias: {aliases:?}"
        );
    }
}

/// Go: `r5c_fixes_test.go` — IP hosts and `host:port` as sites, a hero band's
/// button, the cookie banner of a page vs the dialog guard, and the parked
/// cursor never resting on the browser chrome.
#[cfg(test)]
mod r5c_fixes_tests {
    use super::*;
    use crate::test_support::{
        FakeActuator, FakeReporter, FrameSource, draw_page_text_embedded, draw_page_text_font,
        fill, frame_capture, new_synth_screen, new_test_space, wide_page_font,
    };
    use std::sync::Arc;
    use std::time::Duration;

    fn browser_x11_json(id: u32, title: &str, class: &str, active: bool, w: Rect) -> String {
        format!(
            r#"{{"windows":[{{"id":{id},"title":{title:?},"class":{class:?},"instance":{class:?},"type":"normal","x":{},"y":{},"width":{},"height":{},"active":{active},"state":[]}}]}}"#,
            w.x0,
            w.y0,
            w.w(),
            w.h()
        )
    }

    fn draw<'a>(
        raw: &'a Option<Vec<u8>>,
    ) -> impl Fn(&mut Frame, &str, f32, [u8; 4], i32, i32) -> Rect + 'a {
        move |img, text, size, color, x, y| match raw {
            Some(r) => draw_page_text_font(img, r, text, size, color, x, y),
            None => draw_page_text_embedded(img, text, size, color, x, y),
        }
    }

    /// An address whose host is an IP address or that carries a port is a
    /// website address: "http://127.0.0.1:8001/" is the site 127.0.0.1:8001
    /// opened in the browser, never the localhost concept (Go:
    /// `TestR5cSiteDomainIPAndHostPort`).
    #[test]
    fn r5c_site_domain_ip_and_host_port() {
        for (text, domain, url, ok) in [
            (
                "go to http://127.0.0.1:8001/",
                "127.0.0.1:8001",
                "http://127.0.0.1:8001/",
                true,
            ),
            (
                "go to http://192.168.1.10:8080/x",
                "192.168.1.10:8080",
                "http://192.168.1.10:8080/x",
                true,
            ),
            (
                "open http://127.0.0.1:8001/page.html",
                "127.0.0.1:8001",
                "http://127.0.0.1:8001/page.html",
                true,
            ),
            (
                "go to 127.0.0.1:8001",
                "127.0.0.1:8001",
                "127.0.0.1:8001",
                true,
            ),
            ("go to 192.168.1.10", "192.168.1.10", "192.168.1.10", true),
            (
                "go to localhost:8001",
                "localhost:8001",
                "localhost:8001",
                true,
            ),
            (
                "go to example.com:8080/x",
                "example.com:8080",
                "example.com:8080/x",
                true,
            ),
            (
                "go to http://r4a.test:8001/",
                "r4a.test:8001",
                "http://r4a.test:8001/",
                true,
            ),
            ("go to kernel.org", "kernel.org", "kernel.org", true),
            // Not addresses: a time, a version, a file name, a three-part
            // version.
            ("meet at 10:30", "", "", false),
            ("version 6.1.197", "", "", false),
            ("version 1.2.3", "", "", false),
            ("save notes.md", "", "", false),
        ] {
            let got = site_domain_in(text);
            let (d, u) = match &got {
                Some((d, u)) => (d.as_str(), u.as_str()),
                None => ("", ""),
            };
            assert!(
                (got.is_some()) == ok && d == domain && u == url,
                "{text:?} -> ({d:?}, {u:?}, {}), want ({domain:?}, {url:?}, {ok})",
                got.is_some()
            );
        }
        let g = crate::seed_graph();
        let res = resolve_local(&g, "go to http://127.0.0.1:8001/").expect("resolves");
        assert_eq!(
            (
                res.concept_id.as_str(),
                res.action_id.as_str(),
                res.act_on.as_str()
            ),
            ("web.site", "act.open", "web.site"),
            "\"go to http://127.0.0.1:8001/\" -> {res:?}, want web.site / act.open"
        );
        let domain = res
            .params
            .get("domain")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let url = res.params.get("url").and_then(|v| v.as_str()).unwrap_or("");
        assert!(
            domain == "127.0.0.1:8001" && url == "http://127.0.0.1:8001/",
            "params = {:?}, want domain 127.0.0.1:8001 and the address as written",
            res.params
        );
        assert_ne!(
            res.concept_id, "net.localhost",
            "the address was read as the localhost concept"
        );
        let res = resolve_local(&g, "go to http://192.168.1.10:8080/x").expect("resolves");
        assert_eq!(res.concept_id, "web.site");
        assert_eq!(
            res.params.get("domain").and_then(|v| v.as_str()),
            Some("192.168.1.10:8080")
        );
        let res = resolve_local(&g, "go to localhost:8001").expect("resolves");
        assert_eq!(res.concept_id, "web.site");
        assert_eq!(
            res.params.get("domain").and_then(|v| v.as_str()),
            Some("localhost:8001")
        );
        // The semantic frame carries the IP/port host as the domain role, and
        // the address is one token of its own (its numbers are no words).
        let f = parse_semantics(&g, "go to http://127.0.0.1:8001/");
        assert_eq!(f.roles.domain, "127.0.0.1:8001", "roles.domain");
        let mut found = String::new();
        for tok in sem_tokens(&g, "go to http://127.0.0.1:8001/") {
            if tok.kind == TOK_DOMAIN {
                found = tok.text.clone();
            }
            assert_ne!(
                tok.text, "8001",
                "the address was split into words: {tok:?}"
            );
        }
        assert!(
            !found.is_empty() && found.contains("127.0.0.1:8001"),
            "no domain token for the IP address (got {found:?})"
        );
        // A local page or a host with a port is opened over plain HTTP (a
        // bare host:port is no TLS site); a domain without a port stays HTTPS.
        for (u, http) in [
            ("127.0.0.1:8001", true),
            ("192.168.1.10", true),
            ("localhost:8001", true),
            ("example.com:8080/x", true),
            ("localhost", true),
            ("kernel.org", false),
            ("https://kernel.org", false),
        ] {
            assert_eq!(
                site_is_local_or_port(u),
                http,
                "site_is_local_or_port({u:?})"
            );
        }
        let s = new_test_space();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            ..Default::default()
        });
        let res = resolve_local(&g, "go to 127.0.0.1:8001")
            .unwrap_or_else(|| panic!("\"go to 127.0.0.1:8001\" -> nil, want web.site"));
        assert_eq!(res.concept_id, "web.site");
        let cmd = r.fill_command(&res, "{url}").expect("fill_command");
        assert_eq!(
            cmd, "http://127.0.0.1:8001",
            "a bare host:port opened as {cmd:?}"
        );
    }

    /// Paints a browser window whose page opens with a big blue hero band
    /// (taller than a navigation bar) holding a heading, a yellow "Download
    /// Python 3.15.3" button, a short paragraph and a picture beside them
    /// (Go: `heroPageScreen`).
    fn hero_page_screen() -> (Frame, Rect) {
        let raw = wide_page_font();
        let draw = draw(&raw);
        let mut img = new_synth_screen(1920, 1080).with_panel().img;
        fill(&mut img, Rect::new(0, 27, 1920, 1080), [255, 255, 255, 255]);
        // The browser's chrome: tab strip and toolbar with the address.
        fill(&mut img, Rect::new(0, 27, 1920, 61), [211, 227, 253, 255]);
        fill(&mut img, Rect::new(0, 61, 1920, 105), [240, 240, 240, 255]);
        fill(&mut img, Rect::new(100, 70, 1400, 98), [255, 255, 255, 255]);
        let _ = draw(
            &mut img,
            "Download Python | Python.org",
            12.0,
            [40, 40, 40, 255],
            72,
            36,
        );
        let _ = draw(
            &mut img,
            "python.org/downloads/",
            12.0,
            [40, 40, 40, 255],
            150,
            78,
        );
        // The hero band: a big blue block, 400 px tall.
        let blue = [28, 66, 98, 255];
        fill(&mut img, Rect::new(0, 110, 1920, 510), blue);
        // A picture beside the text: several coloured blocks (a photo).
        fill(
            &mut img,
            Rect::new(1150, 150, 1650, 470),
            [240, 200, 60, 255],
        );
        fill(
            &mut img,
            Rect::new(1200, 180, 1500, 300),
            [180, 190, 200, 255],
        );
        fill(
            &mut img,
            Rect::new(1300, 260, 1620, 440),
            [90, 130, 70, 255],
        );
        // The heading, the prominent button, the paragraph.
        let yellow = [255, 220, 100, 255];
        let _ = draw(
            &mut img,
            "Download the latest source release",
            22.0,
            yellow,
            490,
            180,
        );
        let btn = Rect::new(490, 240, 690, 284);
        fill(&mut img, btn, yellow);
        let _ = draw(
            &mut img,
            "Download Python 3.15.3",
            14.0,
            [25, 30, 40, 255],
            500,
            249,
        );
        let _ = draw(
            &mut img,
            "Looking for Python with a different OS? Python for",
            14.0,
            [235, 240, 245, 255],
            490,
            310,
        );
        let _ = draw(
            &mut img,
            "Windows, Linux/Unix, macOS, Android, iOS",
            14.0,
            yellow,
            490,
            336,
        );
        // The white page under the hero.
        let _ = draw(
            &mut img,
            "Active Python releases",
            14.0,
            [34, 34, 34, 255],
            490,
            560,
        );
        (img, btn)
    }

    /// The hero band is read by the page text prober: the button drawn inside
    /// it is a page button whose label is read against the button's own fill,
    /// and "click the Download Python button" clicks it (Go:
    /// `TestR5cHeroBandButtonReadAndPickedByWords`).
    #[test]
    fn r5c_hero_band_button_read_and_picked_by_words() {
        let (img, btn) = hero_page_screen();
        let s = new_test_space();
        let act = FakeActuator::new();
        let rep = FakeReporter::new();
        let src = FrameSource::new(vec![Arc::new(img)]);
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "hero".into(),
            request: "click the Download Python button".into(),
            reporter: Some(rep),
            actuator: Some(act),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(Arc::new(|_ctx: &Ctx| {
                Ok(browser_x11_json(
                    7,
                    "Download Python | Python.org - Chromium",
                    "Chromium-browser",
                    true,
                    Rect::new(0, 27, 1920, 1080),
                ))
            })),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        let ctx = Ctx::background();
        let obs = r.observe(&ctx, true).expect("no observation");
        let mut found: Option<Arc<Evidence>> = None;
        for e in obs.evidence("web.page.button") {
            if e.detail_string("text")
                .to_lowercase()
                .contains("download python")
            {
                found = Some(e);
            }
        }
        let Some(found) = found else {
            let labels: Vec<String> = obs
                .evidence("web.page.button")
                .iter()
                .map(|e| e.detail_string("text"))
                .collect();
            panic!("the hero's Download Python button was not read (page buttons: {labels:?})");
        };
        let (cx, cy) = found.rect.center();
        assert!(
            btn.pad(3).contains_point(cx, cy),
            "the read button is {:?} (center {cx},{cy}), want the painted button {btn:?}",
            found.rect
        );
        // The request picks it by its words: the page button named "Download
        // Python", clicked at the button's own box.
        let res = resolve_local_ctx(
            &s.graph().clone(),
            "click the Download Python button",
            &ResolveContext {
                site: "python.org".into(),
                on_screen: Some(Arc::new(|id: &str| {
                    matches!(id, "desktop.web-browser" | "web.page" | "browser.viewport")
                })),
                ..Default::default()
            },
        );
        let res =
            res.unwrap_or_else(|| panic!("resolution = nil, want web.page.button / act.click"));
        assert_eq!(res.concept_id, "web.page.button");
        assert_eq!(res.action_id, "act.click");
        assert_eq!(
            res.params.get("select").and_then(|v| v.as_str()),
            Some("download python"),
            "select"
        );
        if let Some(ep) = r.ep.as_mut() {
            ep.target = Some(Box::new(res));
        }
        let inst = r.recognize(&ctx, "web.page.button").unwrap_or_else(|| {
            panic!("no page button recognized for click the Download Python button")
        });
        let (x, y) = inst.rect.center();
        assert!(
            btn.pad(4).contains_point(x, y),
            "the click would land at ({x},{y}), want the hero button {btn:?} (read {:?})",
            inst.anchor
                .as_ref()
                .map(|a| a.detail_string("text"))
                .unwrap_or_default()
        );
        let got = inst
            .anchor
            .as_ref()
            .map(|a| a.detail_string("text"))
            .unwrap_or_default();
        assert!(
            got.to_lowercase().contains("download python"),
            "button label = {got:?}, want Download Python 3.15.3"
        );
    }

    /// Paints a browser window showing a page with (or without) a cookie
    /// consent banner inside its page area: a panel with a notice and a
    /// "Reject all" and "Accept all" button (Go: `cookieBannerScreen`).
    fn cookie_banner_screen(with_banner: bool) -> (Frame, Rect, Rect, Rect) {
        let raw = wide_page_font();
        let draw = draw(&raw);
        let mut img = new_synth_screen(1920, 1080).with_panel().img;
        fill(&mut img, Rect::new(0, 27, 1920, 1080), [255, 255, 255, 255]);
        fill(&mut img, Rect::new(0, 27, 1920, 61), [211, 227, 253, 255]);
        fill(&mut img, Rect::new(0, 61, 1920, 105), [240, 240, 240, 255]);
        fill(&mut img, Rect::new(100, 70, 1400, 98), [255, 255, 255, 255]);
        let _ = draw(
            &mut img,
            "Welcome to Python.org",
            12.0,
            [40, 40, 40, 255],
            72,
            36,
        );
        let _ = draw(&mut img, "python.org", 12.0, [40, 40, 40, 255], 150, 78);
        let _ = draw(
            &mut img,
            "Python is a programming language",
            16.0,
            [34, 34, 34, 255],
            300,
            160,
        );
        if !with_banner {
            return (img, Rect::default(), Rect::default(), Rect::default());
        }
        let panel = Rect::new(480, 760, 1440, 920);
        fill(&mut img, panel, [48, 52, 60, 255]);
        let _ = draw(
            &mut img,
            "We use cookies to improve your experience on this site.",
            14.0,
            [240, 240, 240, 255],
            510,
            790,
        );
        let reject = Rect::new(700, 850, 860, 894);
        fill(&mut img, reject, [225, 225, 225, 255]);
        let _ = draw(&mut img, "Reject all", 14.0, [30, 30, 30, 255], 720, 859);
        let accept = Rect::new(900, 850, 1060, 894);
        fill(&mut img, accept, [40, 110, 200, 255]);
        let _ = draw(&mut img, "Accept all", 14.0, [255, 255, 255, 255], 920, 859);
        (img, reject, accept, panel)
    }

    fn cookie_guard_runner(s: &Arc<Space>, img: Frame) -> (Runner, Arc<FakeActuator>) {
        let act = FakeActuator::new();
        let src = FrameSource::new(vec![Arc::new(img)]);
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "cookie".into(),
            request: "click the Download Python button".into(),
            reporter: Some(FakeReporter::new()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(Arc::new(|_ctx: &Ctx| {
                Ok(browser_x11_json(
                    7,
                    "Welcome to Python.org - Chromium",
                    "Chromium-browser",
                    true,
                    Rect::new(0, 27, 1920, 1080),
                ))
            })),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            ..Default::default()
        });
        r.ctx = Some(Ctx::background());
        r.last_action_at = chrono::Utc::now() - chrono::Duration::seconds(10);
        (r, act)
    }

    /// The cookie banner a site shows on first load is part of the page: the
    /// dialog guard clicks its own Reject button ("Reject all") instead of
    /// pressing Escape and stopping the task (Go:
    /// `TestR5cCookieBannerIsNotADialogGuardFailure`).
    #[test]
    fn r5c_cookie_banner_is_not_a_dialog_guard_failure() {
        let (clean, _, _, _) = cookie_banner_screen(false);
        let (banner, reject, _, _) = cookie_banner_screen(true);
        let s = new_test_space();
        let wj = browser_x11_json(
            7,
            "Welcome to Python.org - Chromium",
            "Chromium-browser",
            true,
            Rect::new(0, 27, 1920, 1080),
        );
        s.new_observation(
            Some(Arc::new(clean.clone())),
            &wj,
            Point::default(),
            false,
            Duration::ZERO,
        );
        let (mut r, act) = cookie_guard_runner(&s, banner);
        if let Err(e) = r.guard_dialog() {
            panic!("the cookie banner of the page was judged a dialog: {e}");
        }
        let clicks = act.clicks();
        assert_eq!(
            clicks.len(),
            1,
            "clicks = {clicks:?} (keys {:?}), want one click on the banner's Reject all button",
            act.keys()
        );
        let (cx, cy) = clicks[0];
        assert!(
            reject.pad(4).contains_point(cx, cy),
            "the banner click was at ({cx},{cy}), want the Reject all button {reject:?}"
        );
        for k in act.keys() {
            assert_ne!(
                k, "esc",
                "the guard pressed Escape on the page's cookie banner"
            );
        }
        // The banner is recognised on the changed box of its own: the notice
        // mentions cookies and the rejecting button is picked over the
        // accepting one.
        let ctx = r.ctx.clone().unwrap_or_else(Ctx::background);
        let obs = r.observe(&ctx, false).expect("observation");
        let (btn, ok) = r.cookie_banner_at(&ctx, &obs, Rect::new(480, 720, 1440, 960));
        let Some(btn) = btn.filter(|_| ok) else {
            panic!("cookie_banner_at = (None, {ok}), want the Reject all button");
        };
        let text = btn.detail_string("text").to_lowercase();
        assert!(
            text.contains("reject"),
            "picked {text:?}, want the Reject all button"
        );
        let (bx, by) = btn.rect.center();
        assert!(
            reject.pad(4).contains_point(bx, by),
            "picked button at ({bx},{by}), want {reject:?}"
        );
        // A change on the page that says nothing of cookies is still a
        // stranger to the guard: it presses Escape and does not click anything.
        let s2 = new_test_space();
        s2.new_observation(
            Some(Arc::new(clean.clone())),
            &wj,
            Point::default(),
            false,
            Duration::ZERO,
        );
        let (mut img2, _, _, _) = cookie_banner_screen(false);
        let raw = wide_page_font();
        let draw2 = draw(&raw);
        fill(
            &mut img2,
            Rect::new(500, 700, 1100, 850),
            [210, 210, 210, 255],
        );
        let _ = draw2(
            &mut img2,
            "A stranger appeared here",
            14.0,
            [30, 30, 30, 255],
            540,
            760,
        );
        let (mut r2, act2) = cookie_guard_runner(&s2, img2);
        let _ = r2.guard_dialog();
        assert!(
            act2.clicks().is_empty(),
            "a non-cookie page change was clicked: {:?}",
            act2.clicks()
        );
        assert!(
            !act2.keys().is_empty(),
            "a non-cookie page change did not go through the guard's Escape"
        );
    }

    /// The pointer parked between actions never rests on the browser's own
    /// toolbar or tab strip (Go: `TestR5cParkCursorNeverOnBrowserChrome`).
    #[test]
    fn r5c_park_cursor_never_on_browser_chrome() {
        let raw = wide_page_font();
        let draw = draw(&raw);
        let mut img = new_synth_screen(1920, 1080).with_panel().img;
        fill(&mut img, Rect::new(0, 27, 1920, 1080), [255, 255, 255, 255]);
        // The browser's chrome: a uniform tab strip and toolbar with the icons.
        fill(&mut img, Rect::new(0, 27, 1920, 61), [211, 227, 253, 255]);
        fill(&mut img, Rect::new(0, 61, 1920, 107), [240, 240, 240, 255]);
        fill(&mut img, Rect::new(100, 70, 1400, 98), [255, 255, 255, 255]);
        // The Lens icon in the toolbar, a bare circle: tempting for a quiet
        // spot.
        fill(
            &mut img,
            Rect::new(1814, 74, 1844, 102),
            [120, 120, 120, 255],
        );
        let _ = draw(&mut img, "python.org", 12.0, [40, 40, 40, 255], 150, 78);
        // The page: a uniform blue band (the quietest thing on screen).
        fill(&mut img, Rect::new(0, 107, 1920, 400), [28, 66, 98, 255]);
        let s = new_test_space();
        let wj = browser_x11_json(
            7,
            "Python.org - Chromium",
            "Chromium-browser",
            true,
            Rect::new(0, 27, 1920, 1080),
        );
        let obs = s.new_observation(
            Some(Arc::new(img.clone())),
            &wj,
            Point::default(),
            false,
            Duration::ZERO,
        );
        let src = FrameSource::new(vec![Arc::new(img)]);
        let wj_w = wj.clone();
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            reporter: Some(FakeReporter::new()),
            actuator: Some(FakeActuator::new()),
            capture: Some(frame_capture(&src)),
            windows: Some(Arc::new(move |_ctx: &Ctx| Ok(wj_w.clone()))),
            ..Default::default()
        });
        let chrome = browser_chrome_areas(&obs, s.graph());
        assert!(!chrome.is_empty(), "no browser chrome found on the screen");
        // A link near the top of the page: the nearest quiet spot would be on
        // the toolbar, which must not be chosen.
        let link = Rect::new(640, 130, 740, 150);
        if let Some((x, y)) = r.quiet_spot_near(link, 24, 24) {
            assert!(
                y >= 140,
                "quiet_spot_near parked the pointer at ({x},{y}), inside the browser chrome {chrome:?}"
            );
        }
        // The desktop-wide quiet spot: every cell that overlaps the chrome is
        // costly, so the pointer is not parked there either.
        let (x, y) = r.quiet_spot(24, 24);
        let spot = Rect::new(x, y, x + 24, y + 24);
        for c in &chrome {
            assert!(
                !c.overlaps(&spot),
                "quiet_spot chose ({x},{y}), inside the browser chrome {chrome:?}"
            );
        }
        // The chrome areas cover the tab strip and toolbar, not the page.
        let chrome_box = chrome[0];
        assert!(
            chrome_box.y0 <= 30 && chrome_box.y1 >= 105,
            "chrome area {chrome_box:?}, want the tab strip and toolbar (y 27..107)"
        );
        assert!(
            chrome_box.y1 <= 200,
            "chrome area {chrome_box:?} reaches into the page"
        );
    }
}

/// Go: `webpage_test.go` — the colour staircase and look area on a browser
/// page, and `siteShownMatches` forgiving a garbled TLD.
#[cfg(test)]
mod webpage_tests {
    use super::*;
    use crate::test_support::{fill, new_synth_screen, new_test_space};
    use crate::visual_hints::VisualColorHint;
    use std::time::Duration;

    /// The colour staircase finds the small buttons of a described colour
    /// family (orange takes yellow and gold) with sparse probes; a colour
    /// outside the family is not found, and the area is the limit (Go:
    /// `TestColourStaircaseFindsOrangeButtons`).
    #[test]
    fn colour_staircase_finds_orange_buttons() {
        let mut img = new_synth_screen(1200, 800).img;
        fill(&mut img, Rect::new(0, 0, 1200, 800), [255, 255, 255, 255]);
        let gold = [250, 204, 46, 255];
        let orange = [240, 150, 30, 255];
        let yellow = [245, 220, 60, 255];
        fill(&mut img, Rect::new(300, 300, 360, 322), gold);
        fill(&mut img, Rect::new(380, 300, 440, 322), orange);
        fill(&mut img, Rect::new(460, 300, 520, 322), yellow);
        fill(&mut img, Rect::new(300, 500, 360, 522), [60, 180, 70, 255]); // green
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let px = Pixels::new(obs.clone(), "test");
        let hint = VisualColorHint {
            family: "orange".into(),
            word: "orange".into(),
            approx: true,
            ..Default::default()
        };
        let boxes = colour_staircase(
            &Ctx::background(),
            &px,
            Rect::new(0, 100, 1200, 800),
            &hint,
            None,
        );
        assert_eq!(
            boxes.len(),
            3,
            "found {} boxes ({:?}), want the 3 buttons",
            boxes.len(),
            boxes
        );
        let mut found_xs: Vec<i32> = Vec::new();
        for b in &boxes {
            found_xs.push(b.x0);
            assert!(
                b.h() >= 18 && b.h() <= 26,
                "box {b:?} is not a button of the row"
            );
        }
        for x in [300, 380, 460] {
            assert!(
                found_xs.contains(&x),
                "button at x={x} was not found (boxes {boxes:?})"
            );
        }
        // The area bounds the look: a slice of the page without the buttons.
        let got = colour_staircase(
            &Ctx::background(),
            &px,
            Rect::new(0, 560, 1200, 800),
            &hint,
            None,
        );
        assert!(got.is_empty(), "the look left its area: {got:?}");
        // Another family does not find them (a blue look sees no orange button).
        let blue = VisualColorHint {
            family: "blue".into(),
            word: "blue".into(),
            approx: true,
            ..Default::default()
        };
        let got = colour_staircase(
            &Ctx::background(),
            &px,
            Rect::new(0, 100, 1200, 800),
            &blue,
            None,
        );
        assert!(got.is_empty(), "blue look = {got:?}, want nothing");
    }

    /// A described look on a browser page is looked for on the page's content
    /// only, never over the whole screen (Go:
    /// `TestLookAreaIsThePageWhenABrowserPageIsShown`).
    #[test]
    fn look_area_is_the_page_when_a_browser_page_is_shown() {
        let s = new_test_space();
        let img = new_synth_screen(1920, 1080).img;
        let obs = s.new_observation(
            Some(Arc::new(img.clone())),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let page = Rect::new(100, 200, 900, 1000);
        obs.add(Evidence::new("web.page", "pixel.browser", 0.75, page));
        let got = look_area(
            &Ctx::background(),
            &obs,
            Scope {
                space: Some(s.clone()),
                ..Default::default()
            },
        );
        assert!(
            abs64(got.x0 - page.x0) <= 4
                && abs64(got.x1 - page.x1) <= 4
                && abs64(got.y0 - page.y0) <= 4
                && abs64(got.y1 - page.y1) <= 4,
            "look area = {got:?}, want the page {page:?}"
        );
        // No page on screen: the whole screen is looked at.
        let s2 = new_test_space();
        let obs2 = s2.new_observation(
            Some(Arc::new(img)),
            "",
            Point::default(),
            false,
            Duration::ZERO,
        );
        let got = look_area(
            &Ctx::background(),
            &obs2,
            Scope {
                space: Some(s2.clone()),
                ..Default::default()
            },
        );
        assert!(
            got.w() == 1920 && got.h() == 1080,
            "look area without a page = {got:?}, want the screen"
        );
    }

    /// An address bar read with one letter wrong in its TLD ("fmebsd.ofg")
    /// still names the site when what was read is no TLD anyone uses; another
    /// site is not matched (Go: `TestSiteShownForgivesAGarbledTLD`).
    #[test]
    fn site_shown_forgives_a_garbled_tld() {
        for (shown, want, ok) in [
            ("fmebsd.ofg", "freebsd.org", true),
            ("exampie.orh", "example.org", true),
            ("example.com", "example.org", false),
            ("exampie.ofg", "example.com", false),
            ("gmail.ofg", "freebsd.org", false),
        ] {
            assert_eq!(
                site_shown_matches(shown, want),
                ok,
                "site_shown_matches({shown:?}, {want:?})"
            );
        }
    }
}

/// Go: `r3ai_tab_fixes_test.go` — a domain in a tab request names the tab, a
/// page link never takes a tab request, a merged tab-row label does not
/// swallow the titles, and the tab menu entry is named and matched.
#[cfg(test)]
mod r3ai_tab_tests {
    use super::*;
    use crate::test_support::new_test_space;
    use serde_json::json;
    use std::collections::HashMap;

    fn tab_rc() -> ResolveContext {
        ResolveContext {
            site: "example.org".into(),
            on_screen: Some(Arc::new(|id: &str| {
                matches!(id, "browser.tab" | "web.page" | "desktop.web-browser")
            })),
            ..Default::default()
        }
    }

    /// A website address in a request about a tab ("right click on the tab
    /// with example.com", "switch to the tab with python.org", "close the tab
    /// with kernel.org") names that tab (Go: `TestTabRequestWithDomainNamesTheTab`).
    #[test]
    fn tab_request_with_domain_names_the_tab() {
        let s = new_test_space();
        let g = s.graph().clone();
        let rc = tab_rc();
        for (text, action, sel) in [
            (
                "right click on the tab with example.com",
                "act.right-click",
                "example.com",
            ),
            (
                "right click on the tab with wikipedia",
                "act.right-click",
                "wikipedia",
            ),
            (
                "switch to the tab with python.org",
                "act.click",
                "python.org",
            ),
            (
                "close the tab with kernel.org",
                "act.close-tab",
                "kernel.org",
            ),
            (
                "close the tab with example.com",
                "act.close-tab",
                "example.com",
            ),
        ] {
            let res = resolve_local_ctx(&g, text, &rc)
                .unwrap_or_else(|| panic!("{text:?} resolved to nil"));
            assert_eq!(
                res.concept_id, "browser.tab",
                "{text:?} -> concept {}",
                res.concept_id
            );
            assert_eq!(
                res.action_id, action,
                "{text:?} -> action {}",
                res.action_id
            );
            assert_eq!(
                res.params.get("select").and_then(|v| v.as_str()),
                Some(sel),
                "{text:?} -> select"
            );
        }
        // Navigation to a site is still navigation.
        for text in [
            "go to example.com",
            "open a new tab and go to example.com",
            "open example.com in a new tab",
        ] {
            let res = resolve_local_ctx(&g, text, &rc)
                .unwrap_or_else(|| panic!("{text:?} -> nil, want the site to open"));
            assert_eq!(res.concept_id, "web.site", "{text:?} -> {:?}", res);
            assert_eq!(
                res.params.get("domain").and_then(|v| v.as_str()),
                Some("example.com"),
                "{text:?} -> {:?}",
                res.params
            );
        }
    }

    /// A page link that happens to share a tab's name is not what "click on
    /// the tab with wikipedia" wants: the words name a tab of the strip (Go:
    /// `TestPageLinkNeverTakesATabRequest`).
    #[test]
    fn page_link_never_takes_a_tab_request() {
        let s = new_test_space();
        let g = s.graph().clone();
        let rc = ResolveContext {
            site: "en.wikipedia.org".into(),
            on_screen: Some(Arc::new(|_| true)),
            ..Default::default()
        };
        let res = resolve_local_ctx(&g, "click on the tab with wikipedia", &rc)
            .unwrap_or_else(|| panic!("click on the tab with wikipedia -> nil, want browser.tab"));
        assert_eq!(res.concept_id, "browser.tab");
    }

    fn label_ev(r: Rect, text: &str) -> Arc<Evidence> {
        Arc::new(Evidence {
            concept_id: "desktop.label".into(),
            prober_id: "pixel.text".into(),
            conf: 0.7,
            rect: r,
            details: HashMap::from([("text".to_string(), json!(text))]),
            ..Default::default()
        })
    }

    /// A tab-row label read whole (it swallowed two tab titles and ends a
    /// pixel above them) is not a tab of its own — the titles it swallowed
    /// are the tabs, so a strip of three tabs reads as three (Go:
    /// `TestMergedTabRowLabelDoesNotSwallowTheTitles`).
    #[test]
    fn merged_tab_row_label_does_not_swallow_the_titles() {
        let labels = vec![
            label_ev(Rect::new(72, 41, 137, 56), "wikipedia"),
            label_ev(Rect::new(144, 41, 231, 56), "the free encyclopedia"),
            label_ev(Rect::new(310, 41, 422, 56), "Example Domain"),
            label_ev(Rect::new(550, 42, 716, 51), "The Linux Kernel Archives"),
            // the whole row read as one label, one pixel shorter than the
            // titles
            label_ev(
                Rect::new(11, 39, 422, 55),
                "wikipedia. the free ency x ( Example Domain",
            ),
        ];
        let read_text = |r: Rect| -> String {
            for l in &labels {
                if l.rect == r {
                    return l.detail_string("text");
                }
            }
            String::new()
        };
        let (_title_bottom, tabs, _links, _new_tab) = browser_chrome_rows(
            &labels,
            &[],
            Rect::new(0, 27, 1920, 1080),
            None,
            Some(&read_text),
        );
        // "wikipedia" and "the free encyclopedia" sit next to each other and
        // are one tab's title read in two: three tabs, none of them the whole
        // row.
        assert_eq!(
            tabs.len(),
            3,
            "tabs = {} ({:?}), want 3",
            tabs.len(),
            tabs.iter()
                .map(|t| t.detail_string("text"))
                .collect::<Vec<_>>()
        );
        for tb in &tabs {
            assert!(
                tb.rect.w() <= 200,
                "a merged label stayed a tab: {:?} {:?}",
                tb.rect,
                tb.detail_string("text")
            );
        }
    }

    /// "click on Close other tabs" with the tab's menu open names that menu's
    /// entry; the entry's line is matched even when the letter reader dropped
    /// the spaces or misread a letter (Go: `TestTabMenuEntryNamedAndMatched`).
    #[test]
    fn tab_menu_entry_named_and_matched() {
        for (text, want) in [
            ("click on Close other tabs", "close-others"),
            ("click on Close", "close"),
            ("click on Reopen closed tab", "reopen"),
            ("click on Close tabs to right", "close-right"),
            ("close the tab with kernel", ""),
            ("what tabs are open?", ""),
        ] {
            assert_eq!(
                tab_menu_entry_kind(&tokenize(text)),
                want,
                "tab_menu_entry_kind({text:?})"
            );
        }
        for (txt, want) in [
            ("close other tabs", "close-others"),
            ("closeothertabs", "close-others"),
            ("Close other tabs", "close-others"),
            ("close tabs to the right", "close-right"),
            ("close tabs to the r1ght", "close-right"),
            ("Close", "close"),
            ("clos", "close"),
            ("Reopen closed tab", "reopen"),
        ] {
            assert!(
                tab_menu_line_match(txt, want),
                "tab_menu_line_match({txt:?}, {want})"
            );
        }
        assert!(
            !tab_menu_line_match("New tab to the right", "close"),
            "new tab to the right matched the close entry"
        );
    }
}

/// Go: `r3ac_firefox_test.go` — a Firefox window on the default Xfce desktop:
/// the title bar, the tab strip under it, the page's boxed table with its
/// red (#a33) links, the desktop icons and a covered desktop icon.
#[cfg(test)]
mod r3ac_firefox_tests {
    use super::*;
    use crate::test_support::{
        FakeActuator, FakeReporter, FrameSource, draw_page_text_font, fill, frame_capture,
        new_synth_screen, new_test_space, wide_page_font,
    };
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    fn browser_x11_json(id: u32, title: &str, class: &str, active: bool, w: Rect) -> String {
        format!(
            r#"{{"windows":[{{"id":{id},"title":{title:?},"class":{class:?},"instance":{class:?},"type":"normal","x":{},"y":{},"width":{},"height":{},"active":{active},"state":[]}}]}}"#,
            w.x0,
            w.y0,
            w.w(),
            w.h()
        )
    }

    /// Paints the default Xfce desktop with a maximised Firefox window showing
    /// the FreeBSD download page (Go: `firefoxPageScreen`).
    fn firefox_page_screen(tabs: &[&str], title: &str, url: &str) -> Frame {
        let raw = wide_page_font();
        let mut img = new_synth_screen(1920, 1080).with_panel().img;
        let draw =
            |img: &mut Frame, text: &str, size: f32, color: [u8; 4], x: i32, y: i32| -> Rect {
                match &raw {
                    Some(r) => draw_page_text_font(img, r, text, size, color, x, y),
                    None => Rect::default(),
                }
            };
        // The window: 1920x1080 under the panel.
        fill(&mut img, Rect::new(0, 27, 1920, 1080), [255, 255, 255, 255]);
        // The title bar the window manager draws: the window's own icon at the
        // left, the centred title, the window's buttons at the right.
        fill(
            &mut img,
            Rect::new(0, 27, 1920, 57),
            [0xcf, 0xcc, 0xc8, 255],
        );
        fill(&mut img, Rect::new(4, 33, 24, 49), [0x30, 0x90, 0xd8, 255]);
        fill(&mut img, Rect::new(8, 37, 20, 41), [0xff, 0xc0, 0x40, 255]);
        let _ = draw(&mut img, title, 14.0, [0x22, 0x22, 0x22, 255], 720, 31);
        for (i, bx) in [1835, 1875, 1910].iter().enumerate() {
            fill(
                &mut img,
                Rect::new(*bx, 36, bx + 16, 48),
                [0x22, 0x22, 0x22, 255],
            );
            if i == 0 {
                fill(
                    &mut img,
                    Rect::new(bx + 4, 44, bx + 12, 46),
                    [0xcf, 0xcc, 0xc8, 255],
                );
            }
        }
        // Firefox's tab strip under the title bar.
        fill(
            &mut img,
            Rect::new(0, 57, 1920, 93),
            [0xf6, 0xf5, 0xf4, 255],
        );
        let n = tabs.len().max(1) as i32;
        let tab_w = (1900 - 12) / n;
        for (i, name) in tabs.iter().enumerate() {
            let i = i as i32;
            let x0 = 12 + i * tab_w;
            let active = i == tabs.len() as i32 - 1;
            if active {
                fill(
                    &mut img,
                    Rect::new(x0 - 2, 60, x0 + tab_w - 6, 90),
                    [255, 255, 255, 255],
                );
            }
            fill(
                &mut img,
                Rect::new(x0 + 6, 65, x0 + 22, 81),
                [0xd8, 0x3a, 0x2e, 255],
            ); // favicon
            let _ = draw(&mut img, name, 13.0, [0x15, 0x14, 0x1a, 255], x0 + 28, 66);
            // the tab's close mark at its right end
            let cx = x0 + tab_w - 22;
            fill(
                &mut img,
                Rect::new(cx, 69, cx + 8, 71),
                [0x60, 0x60, 0x60, 255],
            );
            fill(
                &mut img,
                Rect::new(cx, 75, cx + 8, 77),
                [0x60, 0x60, 0x60, 255],
            );
        }
        // The new-tab "+" at the right end of the strip.
        let plus_x = 12 + n * tab_w + 8;
        fill(
            &mut img,
            Rect::new(plus_x + 5, 65, plus_x + 7, 81),
            [0x30, 0x30, 0x30, 255],
        );
        fill(
            &mut img,
            Rect::new(plus_x, 72, plus_x + 12, 74),
            [0x30, 0x30, 0x30, 255],
        );
        // The toolbar: the back/forward marks and the rounded address field.
        fill(
            &mut img,
            Rect::new(0, 93, 1920, 137),
            [0xf9, 0xf9, 0xfb, 255],
        );
        fill(
            &mut img,
            Rect::new(10, 108, 20, 124),
            [0x50, 0x50, 0x50, 255],
        );
        fill(
            &mut img,
            Rect::new(44, 108, 54, 124),
            [0x50, 0x50, 0x50, 255],
        );
        fill(
            &mut img,
            Rect::new(266, 100, 1726, 132),
            [0xee, 0xee, 0xf2, 255],
        );
        fill(
            &mut img,
            Rect::new(268, 102, 1724, 130),
            [0xff, 0xff, 0xff, 255],
        );
        let _ = draw(&mut img, url, 16.0, [0x15, 0x14, 0x1a, 255], 282, 105);
        // The page: its heading, then a boxed table of links drawn in #a33.
        fill(
            &mut img,
            Rect::new(0, 137, 1920, 1080),
            [255, 255, 255, 255],
        );
        let _ = draw(
            &mut img,
            "Index of /releases/amd64/amd64/ISO-IMAGES/15.2/",
            20.0,
            [0x10, 0x10, 0x10, 255],
            10,
            158,
        );
        let link = [170, 51, 51, 255]; // #a33, the site's own link colour
        let ink = [0x22, 0x22, 0x22, 255];
        // The table's frame: its border is a thin vertical rule running through
        // every row of the table (and a horizontal rule at its top and bottom).
        let edge = [0xaa, 0xaa, 0xaa, 255];
        let (top, bottom) = (218i32, 398i32);
        fill(&mut img, Rect::new(8, top, 10, bottom), edge);
        fill(&mut img, Rect::new(1910, top, 1912, bottom), edge);
        fill(&mut img, Rect::new(8, top, 1912, top + 2), edge);
        fill(&mut img, Rect::new(8, bottom - 2, 1912, bottom), edge);
        fill(
            &mut img,
            Rect::new(10, top + 2, 1910, top + 24),
            [0xee, 0xee, 0xee, 255],
        );
        let _ = draw(&mut img, "File Name", 13.0, link, 14, 222);
        let _ = draw(&mut img, "File Size", 13.0, ink, 1060, 222);
        let _ = draw(&mut img, "Date", 13.0, ink, 1440, 222);
        let rows = [
            ("Parent directory/", "-", "-"),
            (
                "CHECKSUM.SHA256-FreeBSD-15.2-RELEASE-amd64",
                "1171",
                "2026-Dec-11 14:51",
            ),
            (
                "CHECKSUM.SHA512-FreeBSD-15.2-RELEASE-amd64",
                "1811",
                "2026-Dec-11 14:50",
            ),
            (
                "FreeBSD-15.2-RELEASE-amd64-bootonly.iso",
                "551546880",
                "2026-Dec-11 10:29",
            ),
            (
                "FreeBSD-15.2-RELEASE-amd64-bootonly.iso.xz",
                "117621720",
                "2026-Dec-11 10:29",
            ),
        ];
        for (i, (name, size, date)) in rows.iter().enumerate() {
            let y = 248 + i as i32 * 27;
            if i % 2 == 1 {
                fill(
                    &mut img,
                    Rect::new(10, y - 3, 1910, y + 22),
                    [0xf4, 0xf4, 0xf4, 255],
                );
            }
            let _ = draw(&mut img, name, 13.0, link, 14, y);
            let _ = draw(&mut img, size, 13.0, ink, 1060, y);
            let _ = draw(&mut img, date, 13.0, ink, 1440, y);
        }
        img
    }

    fn label_ev(r: Rect, text: &str) -> Arc<Evidence> {
        Arc::new(Evidence {
            concept_id: "desktop.label".into(),
            prober_id: "pixel.text".into(),
            conf: 0.7,
            rect: r,
            details: HashMap::from([("text".to_string(), json!(text))]),
            ..Default::default()
        })
    }

    /// A Firefox window on the default Xfce desktop is read the way Chromium's
    /// is: the window manager's title bar is the header, the tab strip is the
    /// row under it, the address bar's site matches freebsd.org, and the
    /// page's boxed table rows and its red (#a33) links are read (Go:
    /// `TestFirefoxPageReadFromPixels`).
    #[test]
    fn firefox_page_read_from_pixels() {
        let tabs = [
            "The FreeBSD P",
            "Example Domain",
            "New Tab",
            "New Tab",
            "New Tab",
            "New Tab",
        ];
        let title = "Index of /releases/amd64/amd64/ISO-IMAGES/15.2/ — Mozilla Firefox";
        let img = firefox_page_screen(&tabs, title, "www.freebsd.org");
        let s = new_test_space();
        let src = FrameSource::new(vec![Arc::new(img)]);
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "fx-page".into(),
            request: "show me where you see freeBSD text on the screen".into(),
            reporter: Some(FakeReporter::new()),
            actuator: Some(FakeActuator::new()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(Arc::new(move |_ctx: &Ctx| {
                Ok(browser_x11_json(
                    7,
                    title,
                    "firefox",
                    true,
                    Rect::new(0, 27, 1920, 1080),
                ))
            })),
            ..Default::default()
        });
        let ctx = Ctx::background();
        let obs = r.observe(&ctx, true).expect("no observation");
        // The tab strip: one tab per tab, not the title bar's own row. The
        // strip's tabs are the browser chrome prober's (the same filter the
        // strip code uses, `tab_labels`): the letter reader can also name a
        // stray label that falls inside a tab as a `browser.tab` when it runs
        // while the chrome prober is still measuring the window (its nested
        // ensure chain reads the labels before its evidence is on record).
        let tab_xs: Vec<i32> = obs
            .evidence("browser.tab")
            .iter()
            .filter(|e| e.prober_id == "pixel.browser")
            .map(|e| e.rect.x0)
            .collect();
        assert_eq!(
            tab_xs.len(),
            tabs.len(),
            "tabs read = {} ({tab_xs:?}), want {} (the strip under the title bar)",
            tab_xs.len(),
            tabs.len()
        );
        assert!(
            !obs.evidence("browser.tab-new-button").is_empty(),
            "the new-tab button at the end of the strip was not read"
        );
        // The address bar's site: www.freebsd.org (or the reader's
        // "warw.freebsd.org") is freebsd.org.
        let mut sites: Vec<String> = Vec::new();
        let mut ok_site = false;
        for e in obs.evidence("web.site") {
            let site = e.detail_string("site");
            sites.push(site.clone());
            if site_shown_matches(&site, "freebsd.org") {
                ok_site = true;
            }
        }
        assert!(
            ok_site,
            "the address bar's site {sites:?} does not confirm freebsd.org"
        );
        // The page: its rows are read (the boxed table did not swallow them)
        // and its links are found in the site's red.
        let mut blocks: Vec<String> = Vec::new();
        let mut links: Vec<String> = Vec::new();
        for e in obs.evidence("web.page.text-block") {
            blocks.push(e.detail_string("text").to_lowercase());
        }
        for e in obs.evidence("web.page.link") {
            links.push(e.detail_string("text").to_lowercase());
        }
        let names_freebsd = blocks.iter().any(|b| {
            split_words(b)
                .iter()
                .any(|w| text_word_matches(w, "freebsd"))
        });
        assert!(
            names_freebsd,
            "the page's rows were not read (blocks: {blocks:?})"
        );
        assert!(
            !links.is_empty(),
            "no link was found on the page (the site draws its links #a33)"
        );
        // "show me where you see freeBSD text on the screen": the word is
        // found on the page without the letter reader.
        let (box_, _) = r.find_text_on_screen(&ctx, &obs, "freebsd");
        assert!(
            !box_.is_empty(),
            "find_text_on_screen(freebsd) found nothing (text blocks: {blocks:?}, links: {links:?})"
        );
    }

    /// Firefox's tab strip under a window manager's title bar: the title bar's
    /// own labels are not tabs, and a crowded strip of narrow tabs is one tab
    /// per label (Go: `TestFirefoxTabStripUnderTitleBar`).
    #[test]
    fn firefox_tab_strip_under_title_bar() {
        let wr = Rect::new(0, 27, 1920, 1080);
        let labels = vec![
            label_ev(Rect::new(0, 29, 40, 47), ""), // the window's own icon
            label_ev(Rect::new(720, 31, 1200, 48), "FreeBSD — Firefox"), // the centred window title
            label_ev(Rect::new(1835, 38, 1915, 47), ""), // the window's buttons
            label_ev(Rect::new(9, 65, 167, 81), "The FreeBSD Project"), // tab 1
            label_ev(Rect::new(234, 65, 392, 81), "The FreeBSD Project"), // tab 2
            label_ev(Rect::new(459, 65, 617, 81), "The FreeBSD Project"), // tab 3
            label_ev(Rect::new(684, 65, 842, 81), "Example Domain"), // tab 4
            label_ev(Rect::new(909, 65, 1067, 81), "New Tab"), // tab 5
            label_ev(Rect::new(1545, 66, 1565, 80), "+"), // the new-tab button
            label_ev(Rect::new(300, 108, 520, 124), "www.freebsd.org"), // the address bar's text
        ];
        let headers = vec![Arc::new(Evidence {
            concept_id: "desktop.window-header".into(),
            prober_id: "x11.windows".into(),
            conf: 0.85,
            rect: Rect::new(0, 27, 1920, 61),
            ..Default::default()
        })];
        let own = |r: Rect| -> bool { wr.contains_rect(&r) };
        let read_text = |r: Rect| -> String {
            for l in &labels {
                if l.rect == r {
                    let s = l.detail_string("text");
                    if !s.is_empty() {
                        return s;
                    }
                }
            }
            String::new()
        };
        let (title_bottom, tabs, _links, new_tab) =
            browser_chrome_rows(&labels, &headers, wr, Some(&own), Some(&read_text));
        assert_eq!(
            tabs.len(),
            5,
            "tabs = {} ({:?}), want the 5 tabs of the strip under the title bar",
            tabs.len(),
            tabs.iter().map(|t| t.rect).collect::<Vec<_>>()
        );
        for tb in &tabs {
            assert!(
                tb.rect.y0 >= 60,
                "a label of the title bar ({:?}) was taken for a tab",
                tb.rect
            );
        }
        assert!(
            !new_tab.is_empty() && new_tab.x0 >= 1500,
            "the new-tab + was not read: {new_tab:?}"
        );
        assert!(
            (48..=61).contains(&title_bottom),
            "title_bottom = {title_bottom}, want the bottom of the title bar (~61)"
        );
    }

    /// Paints the default desktop with the Home icon at (hx, hy) (Go:
    /// `desktopWithHomeAt`).
    fn desktop_with_home_at(hx: i32, hy: i32) -> Frame {
        let raw = wide_page_font();
        let mut img = new_synth_screen(1920, 1080).with_panel().img;
        let draw = |img: &mut Frame, text: &str, size: f32, color: [u8; 4], x: i32, y: i32| {
            if let Some(r) = &raw {
                let _ = draw_page_text_font(img, r, text, size, color, x, y);
            }
        };
        // Home: a blue folder with a picture on it.
        fill(
            &mut img,
            Rect::new(hx, hy, hx + 40, hy + 40),
            [0x35, 0x8a, 0xd8, 255],
        );
        fill(
            &mut img,
            Rect::new(hx + 6, hy + 6, hx + 34, hy + 14),
            [0x2a, 0x6f, 0xb0, 255],
        );
        fill(
            &mut img,
            Rect::new(hx + 10, hy + 18, hx + 30, hy + 34),
            [0xc8, 0xdc, 0xf0, 255],
        );
        draw(
            &mut img,
            "Home",
            13.0,
            [0xf0, 0xf0, 0xf0, 255],
            hx + 2,
            hy + 46,
        );
        // File System: a white/grey drive.
        fill(
            &mut img,
            Rect::new(44, 146, 84, 186),
            [0xe0, 0xe0, 0xe0, 255],
        );
        fill(
            &mut img,
            Rect::new(48, 150, 80, 170),
            [0xf8, 0xf8, 0xf8, 255],
        );
        fill(
            &mut img,
            Rect::new(48, 174, 80, 182),
            [0xa8, 0xa8, 0xa8, 255],
        );
        draw(
            &mut img,
            "File System",
            13.0,
            [0xf0, 0xf0, 0xf0, 255],
            14,
            192,
        );
        img
    }

    /// On the default Xfce desktop the icons are recognised and their names
    /// read (Go: `TestDesktopIconsOnDefaultXfceDesktop`).
    #[test]
    fn desktop_icons_on_default_xfce_desktop() {
        let img = desktop_with_home_at(44, 44);
        let s = new_test_space();
        let src = FrameSource::new(vec![Arc::new(img)]);
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "icons".into(),
            request: "drag Home icon to the center of the screen".into(),
            reporter: Some(FakeReporter::new()),
            actuator: Some(FakeActuator::new()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(Arc::new(|_ctx: &Ctx| Ok(r#"{"windows":[]}"#.to_string()))),
            ..Default::default()
        });
        let obs = r.observe(&Ctx::background(), true).expect("no observation");
        let icons = obs.evidence("desktop.icon");
        assert!(
            icons.len() >= 2,
            "desktop icons found = {}, want 2 (Home and File System)",
            icons.len()
        );
        for cid in ["desktop.home-icon", "desktop.fs-icon"] {
            let ev = obs.evidence(cid);
            assert!(
                !ev.is_empty(),
                "no {cid} on screen: the icon's name was not read under it"
            );
            assert!(
                ev[0].rect.h() <= 160 && ev[0].rect.w() <= 160,
                "{cid} box = {:?}: not an icon's box",
                ev[0].rect
            );
        }
    }

    /// A desktop icon hidden behind the windows on the workspace is still
    /// asked for: the desktop is shown (the covering window minimized) and the
    /// icon is dragged (Go: `TestCoveredDesktopIconIsUncovered`).
    #[test]
    fn covered_desktop_icon_is_uncovered() {
        let desktop = desktop_with_home_at(44, 44);
        let moved = desktop_with_home_at(880, 464);
        let mut covered = new_synth_screen(1920, 1080).with_panel().img;
        fill(
            &mut covered,
            Rect::new(0, 27, 1920, 1080),
            [0x30, 0x30, 0x34, 255],
        );
        fill(
            &mut covered,
            Rect::new(0, 27, 1920, 56),
            [0xcf, 0xcc, 0xc8, 255],
        );
        let cover_json = r#"{"windows":[{"id":9,"title":"Terminal - root@box: /app","class":"xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":true,"state":[]}]}"#;
        let min_json = r#"{"windows":[{"id":9,"title":"Terminal - root@box: /app","class":"xfce4-terminal","instance":"xfce4-terminal","type":"normal","x":0,"y":27,"width":1920,"height":1053,"active":false,"state":["_NET_WM_STATE_HIDDEN"]}]}"#;
        let minimized = Arc::new(AtomicBool::new(false));
        let src = FrameSource::new(vec![Arc::new(covered), Arc::new(desktop), Arc::new(moved)]);
        let act = FakeActuator::new();
        let src_adv = src.clone();
        let act_c = act.clone();
        let minimized_adv = minimized.clone();
        act.set_advance(move || {
            let cmds = act_c.commands();
            if let Some(last) = cmds.last()
                && last.contains("windowminimize")
            {
                minimized_adv.store(true, Ordering::SeqCst);
            }
            src_adv.advance();
        });
        let minimized_w = minimized.clone();
        let s = new_test_space();
        let rep = FakeReporter::new();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "icon-cover".into(),
            request: "drag Home icon to the center of the screen".into(),
            reporter: Some(rep.clone()),
            actuator: Some(act.clone()),
            no_sentinel: true,
            capture: Some(frame_capture(&src)),
            windows: Some(Arc::new(move |_ctx: &Ctx| {
                if minimized_w.load(Ordering::SeqCst) {
                    Ok(min_json.to_string())
                } else {
                    Ok(cover_json.to_string())
                }
            })),
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(4),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(30),
            ..Default::default()
        });
        r.run(&Ctx::background())
            .expect("drag Home icon with the desktop covered");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?}), want completed",
            rep.status(),
            rep.detail()
        );
        let commands = act.commands();
        assert!(
            commands.iter().any(|c| c.contains("windowminimize")),
            "the covering window was not minimized to reveal the desktop (commands: {commands:?})"
        );
        assert!(
            !act.drags().is_empty(),
            "the Home icon was not dragged after the desktop was shown (drags: {:?})",
            act.drags()
        );
    }
}

/// Go: `r5a_fixes_test.go` (`TestR5aKernelVersionRowPick`) and
/// `r3q_fixes_test.go` (`TestAddressBarReadingKeepsIconOutOfTheURL`).
#[cfg(test)]
mod r5a_r3q_browser_tests {
    use super::*;
    use crate::test_support::*;

    use std::sync::Arc;
    use std::time::Duration;

    /// The address bar of a browser carries its own small glyphs beside the
    /// address (the tune icon, "Not secure"): the address is read alone
    /// (Go: `TestAddressBarReadingKeepsIconOutOfTheURL`).
    #[test]
    fn address_bar_reading_keeps_icon_out_of_the_url() {
        let Some(raw) = wide_page_font() else {
            return; // no sans font to render the address
        };
        let mut sc = new_synth_screen(1920, 1080);
        fill(&mut sc.img, Rect::new(0, 0, 1920, 1080), [255, 255, 255, 255]);
        let field = Rect::new(144, 73, 1814, 108);
        fill(&mut sc.img, field, [232, 234, 237, 255]);
        // The tune icon at the left of the field.
        fill(&mut sc.img, Rect::new(158, 83, 172, 97), [95, 99, 104, 255]);
        draw_page_text(&mut sc.img, &raw, 12, [32, 33, 36, 255], "freebsd.org", 200, 82);
        let s = new_test_space();
        let obs = s.new_observation(Some(Arc::new(sc.img)), "", Point::new(0, 0), false, Duration::ZERO);
        let px = Pixels::new(obs.clone(), "pixel.browser");
        let txt = read_address_bar_text(&obs, &px, field, &s.words());
        assert!(
            site_shown_matches(&txt, "freebsd.org"),
            "address bar read {txt:?} (host {:?}), want the site freebsd.org",
            host_in_reading(&txt)
        );
        assert!(
            !txt.to_lowercase().contains("o ts"),
            "the icon merged into the address reading: {txt:?}"
        );
    }
}

/// Phase-A port (g-rust-2 — CLAIM: r5a_fixes_test.go KernelVersionRowPick on this test block).
#[cfg(test)]
mod r5a_row_pick_tests {
    use super::*;

    /// The readings of kernel.org's releases table: the 6.1.197 row's tarball
    /// matches the named version, another version's row never does, and the
    /// tarball beats the row's other links.
    ///
    /// Go: `TestR5aKernelVersionRowPick` (r5a_fixes_test.go).
    #[test]
    fn test_r5a_kernel_version_row_pick() {
        let s = Space::new_space_with(None, "", Config::default(), false).expect("seeded space");
        let mut r = Runner::new(RunnerDeps { space: Some(s), no_sentinel: true, ..Default::default() });
        r.ep_mut().target = Some(Box::new(Resolution {
            concept_id: "web.page.link".into(),
            act_on: "web.page.link".into(),
            action_id: "act.download".into(),
            params: std::collections::HashMap::from([(
                "select".to_string(),
                serde_json::json!("version 6 1 197"),
            )]),
            ..Default::default()
        }));
        let link = |line: &str, word: &str, file: bool| -> Arc<Instance> {
            let mut ev = Evidence::new("web.page.link", "pixel.page-text", 0.85, Rect::default());
            ev.set_detail("text", word);
            ev.set_detail("word", word);
            ev.set_detail("line", line);
            ev.set_detail("file", file);
            Arc::new(Instance {
                concept_id: "web.page.link".into(),
                identified: true,
                anchor: Some(Arc::new(ev)),
                ..Default::default()
            })
        };
        let exact = link("[Cmgtemn-. 6.1.197 2()2@]2-3() [tarba[t] [pgp] [patch]", "tarba[t", true);
        let other = link("[Cmgtemn-. (k18.71 2()2@]2-23 [tarba[t] [pgp] [patch]", "tarba[t", true);
        let other2 = link("[Cmgtemn-. 6.(k167 2()2@]2-3() [tarba[t] [pgp] [patch]", "tarba[t", true);
        assert_ne!(r.instance_text_match(&exact), 0, "the 6.1.197 row's tarball does not match the named version");
        assert_eq!(r.instance_text_match(&other), 0, "the 6.18.71 row's tarball matched the named 6.1.197");
        assert_eq!(r.instance_text_match(&other2), 0, "the 6.6.167 row's tarball matched the named 6.1.197");
        assert!(r.phrase_match(&exact), "the 6.1.197 row is not a phrase match for the named version");
        assert!(!r.phrase_match(&other) && !r.phrase_match(&other2), "another version's row was taken for the named version");
        // The tarball (a link that names a file) beats the other links on the row.
        let pgp = link("[Cmgtemn-. 6.1.197 2()2@]2-3() [tarba[t] [pgp] [patch]", "pgp", false);
        assert!(
            r.instance_text_match(&exact) > r.instance_text_match(&pgp),
            "the tarball link on the 6.1.197 row does not beat its pgp link"
        );
        // A row with no version reading at all is not taken for the named version either.
        let merged = link("[Cmgtemn-. (k1.m 2()2@]2-3() [tarba[t] [pgp]", "tarba[t", true);
        assert_eq!(r.instance_text_match(&merged), 0, "a row whose version reads (k1.m matched 6.1.197");
    }
}

/// Go: `wide_page_test.go` — a wide page (1920 px) is read row by row: its
/// buttons as buttons, its text rows on their own ground, and a line of words
/// cut into word-sized rows. (The fourth test of that file,
/// `TestStackedWindowEvidenceBelongsToTheTopWindow`, is in `probe/layers.rs`.)
#[cfg(test)]
mod wide_page_tests {
    use super::*;
    use crate::test_support::*;
    use std::time::Duration;

    /// A row of a maximised page (1920 wide) is cut into its pieces: each
    /// filled button of the row is its own page button with the label read
    /// against the button's own fill colour, and the page's text is read row by
    /// row — the white text of a coloured navigation bar against the bar's
    /// colour, the columns of a paragraph each on their own — never as one
    /// screen-wide band.
    ///
    /// Go: `TestWidePageRowsReadButtonsAndText` (wide_page_test.go).
    #[test]
    fn test_wide_page_rows_read_buttons_and_text() {
        let Some((img, boxes)) = wide_page_screen() else {
            return; // no sans font installed: nothing to render
        };
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        let page = Rect::new(0, 100, 1920, 1080);
        let evs = probe(
            &PageTextProber,
            &obs,
            Scope {
                space: Some(s.clone()),
                rect: page,
                concept_id: "web.page.button".into(),
                ..Default::default()
            },
        );
        let mut buttons: HashMap<String, Rect> = HashMap::new();
        let mut blocks: Vec<String> = Vec::new();
        for e in &evs {
            match e.concept_id.as_str() {
                "web.page.button" => {
                    buttons.insert(e.detail_string("text").to_lowercase(), e.rect);
                }
                "web.page.text-block" => {
                    blocks.push(e.detail_string("text").to_lowercase());
                }
                _ => {}
            }
        }
        for (i, want) in ["amd64", "aarch64", "other"].iter().enumerate() {
            let Some(r) = buttons.get(*want) else {
                panic!("no page button {want:?} (buttons: {buttons:?})");
            };
            assert!(
                (r.x0 - boxes[i].x0).abs() <= 4
                    && (r.x1 - boxes[i].x1).abs() <= 4
                    && (r.y0 - boxes[i].y0).abs() <= 4,
                "button {want:?} rect = {r:?}, want about {:?}",
                boxes[i]
            );
        }
        let all = blocks.join(" | ");
        assert!(
            all.contains("freebsd") && all.contains("download"),
            "the heading on the page was not read: {all:?}"
        );
        assert!(
            all.contains("documentation"),
            "the white text on the coloured navigation bar was not read: {all:?}"
        );
        assert!(
            all.contains("hypervisor") && all.contains("filesystem"),
            "the columns of the paragraph were not read: {all:?}"
        );
    }

    /// A single line of text across a wide window is cut at its word gaps into
    /// word-sized rows: no row is wider than a small multiple of its text
    /// height.
    ///
    /// Go: `TestWidePageLineIsCutIntoWordSizedRows` (wide_page_test.go).
    #[test]
    fn test_wide_page_line_is_cut_into_word_sized_rows() {
        let Some(raw) = crash_page_test_font() else {
            return; // no font to render the line
        };
        let mut img = new_synth_screen(1920, 1080).img;
        fill(&mut img, Rect::new(0, 0, 1920, 1080), [255, 255, 255, 255]);
        let line = "the quick brown fox jumps over the lazy dog and runs away into the woods";
        draw_page_text(&mut img, &raw, 14, [34, 34, 34, 255], line, 100, 400);
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        let px = Pixels::new(obs.clone(), "pixel.page-text");
        let page = Rect::new(0, 380, 1920, 440);
        let bg = region_color(&px, page);
        let bands = text_bands(&px, page, bg);
        assert!(!bands.is_empty(), "no text band found");
        let vocab = s.words();
        let rows = page_band_rows(&px, bands[0], bg, &vocab);
        assert!(
            rows.len() >= 2,
            "a screen-wide line became {} row(s): {rows:?}",
            rows.len()
        );
        let mut parts: Vec<String> = Vec::new();
        for r in &rows {
            assert!(!r.box_, "a word of a text line became a button: {r:?}");
            assert!(
                !(r.rect.w() > 14 * r.rect.h() && r.rect.w() > 200),
                "row {:?} is wider than the cap for its line height",
                r.rect
            );
            let text = read_line_text(&px, r.rect, Some(vocab.as_ref()));
            parts.push(text.trim().to_lowercase());
        }
        let got = parts.join(" ");
        for w in ["quick", "fox", "lazy", "dog", "runs", "woods"] {
            assert!(
                got.contains(w),
                "the line was not read across its chunks: {got:?} (missing {w:?})"
            );
        }
    }

    /// A label of a wide page row spans a line of several words: reading it
    /// trims to its ink run without cutting the line at its word spaces.
    ///
    /// Go: `TestInkSpansReadAWholeLineOfWords` (wide_page_test.go).
    #[test]
    fn test_ink_spans_read_a_whole_line_of_words() {
        let Some(raw) = wide_page_font() else {
            return; // no sans font installed
        };
        let mut img = new_synth_screen(1920, 1080).img;
        fill(&mut img, Rect::new(0, 0, 1920, 1080), [255, 255, 255, 255]);
        draw_page_text(
            &mut img,
            &raw,
            14,
            [34, 34, 34, 255],
            "Download FreeBSD 15.2",
            860,
            500,
        );
        let s = new_test_space();
        let obs = s.new_observation(
            Some(Arc::new(img)),
            "",
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        let px = Pixels::new(obs.clone(), "qa");
        // The label as a text prober hands it over: the whole row band.
        let label = Rect::new(852, 496, 1070, 522);
        let vocab = s.words();
        let spans = read_ink_spans(&obs, &px, label, &vocab);
        let words: Vec<String> = spans.iter().map(|sp| sp.text.clone()).collect();
        let joined = words.join(" ").to_lowercase();
        assert!(
            joined.contains("freebsd"),
            "the wide label was read as {words:?}, want a word FreeBSD in it"
        );
    }
}

/// Go: `page_observation_test.go` — a browser page's text is read once by the
/// page text prober and never a second time by the letter reader; no window is
/// placed inside the page's body; a dialog over the page is still a window;
/// and "show me where you see <word>" finds the page's words without the
/// letter reader reading the page.
#[cfg(test)]
mod page_observation_tests {
    use super::*;
    use crate::test_support::*;
    use std::time::{Duration, Instant};

    /// A browser page's text is read by the page text prober, not a second
    /// time by the letter reader: reading every line of a text-heavy page as a
    /// desktop label took tens of seconds on a maximised page. The page's own
    /// evidence — its buttons, its links and its text rows — is still read,
    /// once.
    ///
    /// Go: `TestPageTextIsReadOnceAndNotByTheLetterReader`
    /// (page_observation_test.go).
    #[test]
    fn test_page_text_is_read_once_and_not_by_the_letter_reader() {
        let Some((img, boxes)) = max_browser_page_screen() else {
            return; // no sans font installed
        };
        let s = new_test_space();
        let wj = browser_x11_json(
            7,
            "The FreeBSD Project - Chromium",
            "Chromium-browser",
            true,
            Rect::new(0, 27, 1920, 1080),
        );
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "page".into(),
            request: "show me where you see FreeBSD text".into(),
            reporter: Some(FakeReporter::new()),
            actuator: Some(FakeActuator::new()),
            no_sentinel: true,
            capture: Some(still_capture(Arc::new(img))),
            windows: Some(Arc::new(move |_ctx: &Ctx| Ok(wj.clone()))),
            ..Default::default()
        });
        let started = Instant::now();
        let obs = r.observe(&Ctx::background(), true).expect("no observation");
        let elapsed = started.elapsed();
        eprintln!("full observation of the maximised page: {elapsed:?}");
        // Generous (the box is shared by other agents' containers): a return to
        // reading every paragraph line with the letter reader took tens of
        // seconds on a maximised page.
        assert!(
            elapsed <= Duration::from_secs(60),
            "a full observation of the page took {elapsed:?}"
        );

        // The page is known (the browser chrome prober found it), and its text
        // was read by the page text prober.
        let pages = obs.evidence("web.page");
        assert!(
            !pages.is_empty(),
            "no web.page evidence: the page was not found"
        );
        let page = pages[0].rect;
        let buttons: Vec<String> = obs
            .evidence("web.page.button")
            .iter()
            .map(|e| e.detail_string("text").to_lowercase())
            .collect();
        let links: Vec<String> = obs
            .evidence("web.page.link")
            .iter()
            .map(|e| e.detail_string("text").to_lowercase())
            .collect();
        let blocks: Vec<String> = obs
            .evidence("web.page.text-block")
            .iter()
            .map(|e| e.detail_string("text").to_lowercase())
            .collect();
        let joined = buttons.join(" ");
        for want in ["amd64", "aarch64", "other"] {
            assert!(
                joined.contains(want),
                "page button {want:?} not read (buttons: {buttons:?})"
            );
        }
        assert!(
            links.join(" ").contains("documentation"),
            "the nav bar link was not read (links: {links:?})"
        );
        assert!(
            blocks.join(" ").contains("freebsd"),
            "the page's text was not read (blocks: {blocks:?})"
        );
        // The button boxes are the buttons the page draws.
        let mut hit: usize = 0;
        for e in obs.evidence("web.page.button") {
            for b in &boxes {
                let inter = e.rect.intersection(b);
                if b.pad(2).contains_rect(&inter) && inter.area() * 100 >= b.area() * 80 {
                    hit += 1;
                }
            }
        }
        assert_eq!(
            hit,
            boxes.len(),
            "{hit} of {} gold buttons were found on the page",
            boxes.len()
        );

        // The page's labels were left to the page text prober: the letter
        // reader did not run on a single page text line, and none of them was
        // given a reading by it. (A coarse "icon name" label the sampled
        // desktop-icon prober lays over a grid cell of the page — a label
        // whose role is `icon-name`, not a line the text prober found — is
        // not a page text line: the letter reader reaches it while the
        // browser chrome prober is still measuring the page, before
        // `web.page` is on the observation.)
        let page_label = |e: &Evidence| -> bool {
            rect_in_areas(e.rect, &[page])
                && e.prober_id != "pixel.desktop-icon"
                && e.detail_string("role") != "icon-name"
        };
        let mut label_ids: HashMap<String, bool> = HashMap::new();
        for e in obs.evidence("desktop.label") {
            if !page_label(&e) {
                continue;
            }
            label_ids.insert(e.id.clone(), true);
            let txt = e.detail_string("text");
            assert!(
                txt.is_empty(),
                "a page label was read by the letter reader: {:?} {txt:?}",
                e.rect
            );
        }
        let mut page_label_runs = 0;
        for run in obs.runs() {
            if run.prober_id != "pixel.letters"
                || !label_ids.get(&run.scope).copied().unwrap_or(false)
            {
                continue;
            }
            page_label_runs += 1;
        }
        assert_eq!(
            page_label_runs, 0,
            "the letter reader ran on {page_label_runs} page label(s); the page text prober reads them"
        );
        // The browser's own chrome (its tab label) is still read as a label.
        let mut tab_read = false;
        for e in obs.evidence("desktop.label") {
            if !rect_in_areas(e.rect, &[page]) && !e.detail_string("text").trim().is_empty() {
                tab_read = true;
            }
        }
        assert!(
            tab_read,
            "the browser's tab label was not read by the letter reader"
        );
    }

    /// A box in the body of a browser page — a site's picture (the FreeBSD
    /// daemon logo was taken for one) or a paragraph — is not a window: neither
    /// the titlebar prober nor the header prober places a window there.
    ///
    /// Go: `TestNoWindowIsPlacedInsideTheBrowserPage` (page_observation_test.go).
    #[test]
    fn test_no_window_is_placed_inside_the_browser_page() {
        let Some((img, _)) = max_browser_page_screen() else {
            return; // no sans font installed
        };
        let s = new_test_space();
        let wj = browser_x11_json(
            7,
            "The FreeBSD Project - Chromium",
            "Chromium-browser",
            true,
            Rect::new(0, 27, 1920, 1080),
        );
        let obs = s.new_observation(
            Some(Arc::new(img.clone())),
            &wj,
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        obs.set_host_x11(true);
        // The picture on the page, proposed as a covered patch by another
        // prober.
        let picture = Rect::new(696, 236, 826, 407);
        obs.add(Evidence::new(C_WINDOW, "pixel.cover", 0.7, picture));
        let _ = probe(
            &TitlebarProber,
            &obs,
            Scope {
                space: Some(s.clone()),
                concept_id: C_WINDOW.into(),
                ..Default::default()
            },
        );
        for e in obs.all_evidence() {
            if e.prober_id == "pixel.cover" && e.concept_id == C_WINDOW {
                panic!("the page picture stayed a window candidate: {:?}", e.rect);
            }
            if e.prober_id == "pixel.titlebar" && e.concept_id == C_WINDOW {
                panic!(
                    "the titlebar prober placed a window at {:?} inside the browser page",
                    e.rect
                );
            }
            if e.prober_id == "pixel.titlebar" && e.concept_id == "desktop.window-header" {
                panic!(
                    "the titlebar prober placed a window header at {:?} inside the browser page",
                    e.rect
                );
            }
        }
        // The header prober does not make a header of the picture either.
        let obs2 = s.new_observation(
            Some(Arc::new(img)),
            &wj,
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        obs2.set_host_x11(true);
        let hevs = probe(
            &HeaderProber,
            &obs2,
            Scope {
                space: Some(s.clone()),
                rect: picture,
                concept_id: "desktop.window-header".into(),
                ..Default::default()
            },
        );
        assert!(
            hevs.is_empty(),
            "the header prober found a window header in the page: {:?}",
            hevs.iter().map(|e| e.rect).collect::<Vec<_>>()
        );
    }

    /// A dialog the window manager lists, shown over the page, is still a
    /// window: the page check rejects only boxes that are not windows of their
    /// own.
    ///
    /// Go: `TestAWindowOverThePageIsStillAWindow` (page_observation_test.go).
    #[test]
    fn test_a_window_over_the_page_is_still_a_window() {
        let Some((img, _)) = max_browser_page_screen() else {
            return; // no sans font installed
        };
        let s = new_test_space();
        // The browser window and a dialog over its page.
        let wj = r#"{"windows":[
            {"id":7,"title":"The FreeBSD Project - Chromium","class":"Chromium-browser","instance":"Chromium-browser","type":"normal","x":0,"y":27,"width":1920,"height":1080,"active":false,"state":[]},
            {"id":9,"title":"Confirm","class":"Xfce4-terminal","instance":"xfce4-terminal","type":"dialog","x":700,"y":300,"width":400,"height":200,"active":true,"state":[]}]}"#;
        let obs = s.new_observation(
            Some(Arc::new(img)),
            wj,
            Point::new(0, 0),
            false,
            Duration::ZERO,
        );
        obs.set_host_x11(true);
        let dialog = Rect::new(700, 300, 1100, 500);
        assert!(
            listed_window(&obs, dialog),
            "a dialog the window manager lists was taken for page content"
        );
        assert!(
            !page_body_box(&obs, Some(s.graph()), dialog),
            "the dialog window was rejected as lying in the browser page"
        );
    }

    /// "Show me where you see <word>" still works on a browser page without
    /// the letter reader reading the page on every look: the page text
    /// prober's rows supply the words (a navigation item, a paragraph line).
    ///
    /// Go: `TestShowMeFindsTextOnThePageWithoutTheLetterReader`
    /// (page_observation_test.go).
    #[test]
    fn test_show_me_finds_text_on_the_page_without_the_letter_reader() {
        let Some((img, _)) = max_browser_page_screen() else {
            return; // no sans font installed
        };
        let s = new_test_space();
        let wj = browser_x11_json(
            7,
            "The FreeBSD Project - Chromium",
            "Chromium-browser",
            true,
            Rect::new(0, 27, 1920, 1080),
        );
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "show".into(),
            request: "show me where you see FreeBSD text on the screen".into(),
            reporter: Some(FakeReporter::new()),
            actuator: Some(FakeActuator::new()),
            no_sentinel: true,
            capture: Some(still_capture(Arc::new(img))),
            windows: Some(Arc::new(move |_ctx: &Ctx| Ok(wj.clone()))),
            ..Default::default()
        });
        let obs = r.observe(&Ctx::background(), true).expect("no observation");
        // A word of the navigation bar (read on the bar's own colour).
        let (box_, read) = r.find_text_on_screen(&Ctx::background(), &obs, "documentation");
        assert!(
            !box_.is_empty(),
            "show me did not find the nav-bar word on the page"
        );
        assert!(
            box_.y1 <= 200 && box_.x0 >= 250 && box_.x1 <= 700,
            "show me boxed {box_:?} ({read:?}), want the Documentation link in the nav bar"
        );
        // A word of the paragraph on the page's paper.
        let (box2, read2) = r.find_text_on_screen(&Ctx::background(), &obs, "hypervisor");
        assert!(
            !box2.is_empty(),
            "show me did not find the paragraph word on the page"
        );
        assert!(
            box2.y0 >= 480 && box2.y1 <= 640,
            "show me boxed {box2:?} ({read2:?}), want the hypervisor paragraph line"
        );
    }
}
