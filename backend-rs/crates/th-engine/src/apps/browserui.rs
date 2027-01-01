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
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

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
    let window_icon = |r: Rect| -> bool {
        in_header(r) && r.x0 <= wr.x0 + 48 && r.w() <= 64
    };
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
            out[out.len() - 1] = Arc::new(e);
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
        let _ = self.s.ensure_evidence(ctx, &obs, "browser.tab-new-button", 0);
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
    let chrome = Rect::new(r.x0, r.y0, r.x1, r.y0 + 100.min(50.max(r.h() / 6)))
        .clamp(obs.w, obs.h);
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
        read_line(px, r.pad(2), Some(&vocab)).text.trim().to_string()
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
                e.details
                    .insert("contentRect".to_string(), rect_details(r));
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
        let (tb, tl, _, nm) = browser_chrome_rows(&labels, &headers, wr, Some(own), Some(&read_text));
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
    let mut rows: Vec<(i32, i32, i32)> = Vec::new();
    for y in y0..y1 {
        let mut best0 = -1;
        let mut best1 = -1;
        let mut start = -1;
        for x in x0..=x1 {
            let changed = x < x1 && dist(px.at(x, y), px.at(x, y - 1)) > 12;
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
            if !((r >= 'a' && r <= 'z')
                || (r >= '0' && r <= '9')
                || r == '-'
                || r == '_')
            {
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
        "txt" | "md" | "json" | "xml" | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "log"
            | "html" | "htm" | "css" | "js" | "ts" | "jsx" | "tsx" | "go" | "py" | "rb" | "rs"
            | "c" | "h" | "cpp" | "hpp" | "java" | "php" | "sh" | "bash" | "zsh"
            | "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "bmp" | "ico"
            | "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp"
            | "csv"
            | "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" | "iso" | "deb" | "rpm" | "apk"
            | "dmg" | "exe" | "msi"
            | "mp3" | "wav" | "ogg" | "flac" | "mp4" | "mkv" | "avi" | "mov" | "webm"
    )
}

/// The colour an address field is filled with: the commonest tone of the
/// field's own interior (the pills a focused omnibox is drawn as). None when
/// the interior is not one tone (a white field on a white toolbar: the
/// toolbar's paper already is the background).
pub fn field_fill(px: &Pixels, r: Rect) -> Option<Rgb> {
    let inset = 2.max(r.h() / 6);
    let inner = Rect::new(r.x0 + r.w() / 8, r.y0 + inset, r.x1 - r.w() / 8, r.y1 - inset)
        .clamp(px.obs().w, px.obs().h);
    if inner.w() < 4 || inner.h() < 4 {
        return None;
    }
    let mut counts: std::collections::HashMap<u32, i32> = std::collections::HashMap::new();
    let mut total = 0;
    for j in 0..6 {
        let y = inner.y0 + (2 * j + 1) * inner.h() / 12;
        for i in 0..24 {
            let x = inner.x0 + (2 * i + 1) * inner.w() / 48;
            let c = px.at(x, y);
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
            let c = px.at(x, y);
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
    let read_ink = |ink: Rect| -> String {
        if ink.w() < 8 || ink.h() < 4 {
            return String::new();
        }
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
        read_line(px, ink.pad(2), Some(vocab)).text.trim().to_string()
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
    if !host_in_reading(&read_ink(ink_t)).is_empty() {
        return read_ink(ink_t);
    }
    let t = read_ink(ink);
    if !t.is_empty() {
        return t;
    }
    let t = read_ink(ink_run(px, r, bg));
    if !t.is_empty() {
        return t;
    }
    read_line(px, r.pad(2), Some(vocab)).text.trim().to_string()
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
        } else if r == ' '
            || r == '-'
            || r == '.'
            || r == ':'
            || r == '/'
            || is_ascii_digit(r)
        {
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
    let mut ground: Vec<Rgb> = vec![Rgb::default(); rows.len()];
    let mut prev = region_color(px, band);
    let step = 2.max(band.w() / 64);
    for (i, y) in rows.iter().enumerate() {
        let mut samples: Vec<Rgb> = Vec::with_capacity(64);
        let mut x = band.x0 + 2;
        while x < band.x1 - 2 {
            samples.push(px.at(x, *y));
            x += step;
        }
        let cs = dominant_of(&samples, 24);
        if cs.share >= 0.35 {
            prev = cs.color;
        }
        ground[i] = prev;
    }
    // The ink columns: pixels off their row's ground on enough rows.
    let mut cols: Vec<(i32, i32, i32)> = vec![(0, -1, 0); band.w() as usize];
    for j in 0..band.w() {
        let x = band.x0 + j;
        for (i, y) in rows.iter().enumerate() {
            if dist(px.at(x, *y), ground[i]) <= 40 {
                continue;
            }
            let c = &mut cols[j as usize];
            c.0 += 1;
            if c.1 < 0 || *y < c.1 {
                c.1 = *y;
            }
            if *y > c.2 {
                c.2 = *y;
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
        let mut s = (band.x0 + j as i32, band.x0 + j as i32, cols[j].1, cols[j].2, cols[j].0);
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
    let mut flush = |glyphs: &mut Vec<(i32, i32, i32, i32, i32)>, out: &mut Vec<Rect>| {
        // Glyphs close together are one label: a tab's favicon and title, an
        // address; a lone glyph wide enough is one too (the new-tab "+").
        let mut group: Vec<(i32, i32, i32, i32, i32)> = Vec::new();
        let mut emit = |group: &mut Vec<(i32, i32, i32, i32, i32)>, out: &mut Vec<Rect>| {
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
    let bg = line_background(px, r);
    let mut ink = ink_run(px, r, bg);
    if ink.w() < 8 || ink.h() < 4 {
        ink = r;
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
            r = Rect::new(
                r.x0 + off_x,
                r.y0 + off_y,
                r.x1 + off_x,
                r.y1 + off_y,
            );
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
    let mut col_ink = vec![false; r.w() as usize];
    for x in r.x0..r.x1 {
        for y in r.y0..r.y1 {
            if dist(px.at(x, y), bg) > 24 {
                col_ink[(x - r.x0) as usize] = true;
                break;
            }
        }
    }
    let mut best = Rect::default();
    let mut best_w = 0;
    let mut start = -1;
    let mut last = -1;
    let mut close_run = |start: &mut i32, last: &mut i32, best: &mut Rect, best_w: &mut i32| {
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
            if dist(px.at(x, y), bg) > 24 {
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
    let same = |x: i32, y: i32| -> bool {
        if x < wr.x0 || x >= wr.x1 || y < wr.y0 || y >= wr.y1 {
            return false;
        }
        dist(px.at(x, y), bg) <= 12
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
    if n < 12 {
        return false;
    }
    let (r_avg, g_avg, b_avg) = (rs / n, gs / n, bs / n);
    // Blue/violet link ink, or the site's own accent colour (freebsd.org's
    // links are a saturated red): a row that carries either holds links.
    if b_avg >= g_avg + 10 && (b_avg >= r_avg + 14 || (r_avg >= g_avg + 12 && b_avg >= r_avg - 12)) {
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
        // is ink, and its gaps read as letters).
        let bars = color_bars(px, page, bg);
        let in_bar = |b: Rect| -> bool {
            bars.iter().any(|bar| {
                let is = b.intersection(bar);
                is.area() * 2 >= b.area()
            })
        };
        let mut bands = text_bands(px, page, bg);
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
            read_band_rows(ctx, obs, px, page, *band, bg, false, &vocab, &mut bud, &mut out)?;
        }
        // The page's hero bands — a large coloured block (a hero banner: a big
        // coloured section with the page's heading, a paragraph and its
        // prominent button inside it, often beside a picture) are read the way
        // the page's own rows are, against the block's fill: the button drawn
        // inside it is a page button named by the words written on it.
        for hb in hero_blocks(px, page, bg) {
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
                (
                    "note".to_string(),
                    json!("a row of text on the page"),
                ),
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
        let isfile = word_names_file(graph, &word);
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
    for band in text_bands(px, hb.rect, hb.fill) {
        if ctx.is_done() || std::time::Instant::now() > bud.deadline {
            return;
        }
        if band.h() < 6 {
            continue;
        }
        if read_band_rows(
            ctx,
            obs,
            px,
            page,
            band,
            hb.fill,
            true,
            vocab,
            &mut bud,
            out,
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
    for j in 0..w {
        let x = band.x0 + j;
        let mut n = 0;
        for y in band.y0..band.y1 {
            if dist(px.at(x, y), bg) > 60 {
                n += 1;
            }
        }
        // The middle row of the band is inside any rule that spans it (the
        // band's edges may be a horizontal rule across the page).
        if n * 10 >= band.h() * 9 && narrow_ink(px, x, band.y0 + band.h() / 2, bg, 60) {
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
    for j in 0..6 {
        let y = band.y0 + (2 * j + 1) * band.h() / 12;
        for i in 0..24 {
            let x = band.x0 + (2 * i + 1) * band.w() / 48;
            n += 1;
            if dist(px.at(x, y), dom) <= 26 {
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
    for y in y0..y1 {
        let mut ink = false;
        for x in x0..x1 {
            if dist(px.at(x, y), bg) > 60 {
                ink = true;
                break;
            }
        }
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
            if dist(px.at(x, y), bg) > 60 {
                return true;
            }
        }
        false
    };
    let mut out: Vec<Rect> = Vec::new();
    let mut add = |ya: i32, yb: i32, out: &mut Vec<Rect>| {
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
                if dist(px.at(x, y), bg) > 60 {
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
    let mut inked = vec![false; w as usize];
    for x in 0..w {
        if is_rule(line.x0 + x) {
            continue;
        }
        for y in line.y0..line.y1 {
            if dist(px.at(line.x0 + x, y), bg) > 60 {
                inked[x as usize] = true;
                break;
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
    let mut chunk = |a: i32, b: i32, out: &mut Vec<Rect>| {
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
    let mut samples: Vec<Rgb> = Vec::new();
    for j in 0..4 {
        let y = r.y0 + (2 * j + 1) * r.h() / 8;
        for i in 0..6 {
            let x = r.x0 + (2 * i + 1) * r.w() / 12;
            let c = px.at(x, y);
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
        if dist(px.at(q.0, q.1), fill) <= 60 {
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
    let mut samples: Vec<Rgb> = Vec::new();
    for j in 0..4 {
        let y = r.y0 + (2 * j + 1) * r.h() / 8;
        for i in 0..6 {
            let x = r.x0 + (2 * i + 1) * r.w() / 12;
            let c = px.at(x, y);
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
        if dist(px.at(q.0, q.1), fill) <= 60 {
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
    let mut found: Option<(Rgb, i32, i32)> = None;
    for q in probes {
        if !page.contains_point(q.0, q.1) {
            continue;
        }
        let c = px.at(q.0, q.1);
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
        if !same(px.at(q.0, q.1)) {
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
    for y in inner.y0..inner.y1 {
        for x in inner.x0..inner.x1 {
            if dist(px.at(x, y), fill) > 45 {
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
pub fn grow_filled_box(px: &Pixels, area: Rect, x: i32, y: i32, same: &dyn Fn(Rgb) -> bool) -> Rect {
    const MAX_W: i32 = 520;
    const MAX_H: i32 = 140;
    let mut lx = x;
    let mut rx = x;
    while lx - 1 >= area.x0 && x - lx < MAX_W && same(px.at(lx - 1, y)) {
        lx -= 1;
    }
    while rx + 1 < area.x1 && rx - x < MAX_W && same(px.at(rx + 1, y)) {
        rx += 1;
    }
    let cx = (lx + 2).min(rx);
    let mut ty = y;
    let mut by = y;
    while ty - 1 >= area.y0 && y - ty < MAX_H && same(px.at(cx, ty - 1)) {
        ty -= 1;
    }
    while by + 1 < area.y1 && by - y < MAX_H && same(px.at(cx, by + 1)) {
        by += 1;
    }
    let ry = (ty + 1).min(by);
    let mut lx2 = cx;
    let mut rx2 = cx;
    while lx2 - 1 >= area.x0 && cx - lx2 < MAX_W && same(px.at(lx2 - 1, ry)) {
        lx2 -= 1;
    }
    while rx2 + 1 < area.x1 && rx2 - cx < MAX_W && same(px.at(rx2 + 1, ry)) {
        rx2 += 1;
    }
    let cx2 = (lx2 + 2).min(rx2);
    let mut ty2 = ry;
    let mut by2 = ry;
    while ty2 - 1 >= area.y0 && ry - ty2 < MAX_H && same(px.at(cx2, ty2 - 1)) {
        ty2 -= 1;
    }
    while by2 + 1 < area.y1 && by2 - ry < MAX_H && same(px.at(cx2, by2 + 1)) {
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
    for j in 0..4 {
        let y = r.y0 + (2 * j + 1) * r.h() / 8;
        for i in 0..8 {
            let x = r.x0 + (2 * i + 1) * r.w() / 16;
            n += 1;
            if same(px.at(x, y)) {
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
