//! Port of `backend/internal/execution-engine/concept-space/v1/cookiebanner.go`.
//!
//! ---- A cookie / consent banner drawn inside the web page ----------------------
//!
//! On a site's first load a cookie consent banner is part of the page: a bar
//! or a box inside the page area holding a notice ("We use cookies to ...")
//! and its own Accept / Reject / Allow buttons. It is no dialog of another
//! program — nothing to back out of with Escape, and Escape does not close
//! it — yet the dialog guard saw a cluster of changed cells and reported
//! "a dialog or popup is open on screen that this task did not open and did
//! not go away". A person dismisses the banner with its own Reject (or
//! Accept) button and goes on with what they asked; so does the guard here,
//! and a banner with no consent button read on it is simply ignored: it is
//! the page's own bar, not an untouchable dialog.

use crate::*;
use serde_json::json;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

/// The words of a cookie/consent notice: a box of the page that says them is
/// the page's cookie banner, not a dialog.
pub const COOKIE_NOTICE_WORDS: &[&str] = &[
    "cookie",
    "cookies",
    "consent",
    "gdpr",
    "privacy choices",
    "privacy preferences",
];

/// The banner's refusing buttons, the person's own choice first: only the
/// cookies the site needs.
pub const COOKIE_REJECT_WORDS: &[&str] = &[
    "reject all",
    "reject",
    "decline all",
    "decline",
    "deny",
    "refuse",
    "only necessary",
    "necessary only",
    "strictly necessary",
    "essential only",
    "essential cookies only",
    "necessary cookies only",
    "only essential",
];

/// The banner's accepting buttons (and its plain ways out), used when the
/// banner offers no refusing button.
pub const COOKIE_ACCEPT_WORDS: &[&str] = &[
    "accept all",
    "accept all cookies",
    "accept cookies",
    "accept",
    "allow all",
    "allow cookies",
    "allow",
    "i agree",
    "agree",
    "got it",
    "ok",
    "okay",
    "close",
    "dismiss",
    "understood",
];

impl Runner {
    /// Whether a box of changed pixels is a cookie/consent banner drawn inside
    /// a browser page: the box lies in the page area of a browser window and
    /// the page's own words in it are a cookie notice. Returns the banner's
    /// dismissing button — Reject (or Declining) when there is one, else
    /// Accept/Allow — and ok true; ok false when the box is not such a banner.
    pub fn cookie_banner_at(
        &self,
        ctx: &Ctx,
        obs: &Arc<Observation>,
        box_: Rect,
    ) -> (Option<Arc<Evidence>>, bool) {
        if box_.is_empty() {
            return (None, false);
        }
        // Only a box on the page a browser shows: a dialog of another program
        // (or of the browser itself) is no cookie banner of the page.
        if page_content_covering(obs, Some(self.s.graph().as_ref()), box_).is_empty() {
            return (None, false);
        }
        if let Err(err) = self.s.ensure_evidence(ctx, obs, "web.page.button", 0)
            && ctx.is_done()
        {
            let _ = err;
            return (None, false);
        }
        let in_box = |e: &Evidence| -> bool {
            if e.rect.is_empty() {
                return false;
            }
            let (cx, cy) = e.rect.center();
            if box_.pad(8).contains_point(cx, cy) {
                return true;
            }
            box_.intersection(&e.rect).area() * 10 >= e.rect.area() * 3
        };
        let mut notice: Vec<String> = Vec::new();
        let mut cands: Vec<Arc<Evidence>> = Vec::new();
        for cid in ["web.page.text-block", "web.page.button", "web.page.link"] {
            for e in obs.evidence(cid) {
                if !in_box(&e) {
                    continue;
                }
                let t = page_element_label(&e);
                if t.is_empty() {
                    continue;
                }
                notice.push(t);
                if cid == "web.page.button" || cid == "web.page.link" {
                    cands.push(e.clone());
                }
            }
        }
        let mentions_cookie_notice = |texts: &[String]| -> bool {
            let text = texts.join(" ").to_lowercase();
            COOKIE_NOTICE_WORDS.iter().any(|w| text.contains(w))
        };
        if !mentions_cookie_notice(&notice) {
            // The banner may be a box the page's own row reader did not reach (a
            // notice box a site draws over the page): the changed box is read on
            // its own, and its words are checked the same way.
            let (texts, btns) = self.box_page_text(obs, box_);
            notice.extend(texts);
            cands.extend(btns);
        }
        if !mentions_cookie_notice(&notice) {
            return (None, false);
        }
        // The button: a refusing one first (the person's own choice), else an
        // accepting one. Among the same kind a button of the page beats a link,
        // and a short caption ("Reject all" over "Reject all and close").
        let pick = |words: &[&str]| -> Option<Arc<Evidence>> {
            let mut best: Option<Arc<Evidence>> = None;
            let mut best_score = -1 << 30;
            for e in &cands {
                let label = norm_label_text(&page_element_label(e));
                if label.is_empty() {
                    continue;
                }
                let mut score = -1;
                for (i, w) in words.iter().enumerate() {
                    if label == *w {
                        score = 100 - i as i32;
                        break;
                    }
                    if word_read_as(w, &label) {
                        let s = 60 - i as i32;
                        if s > score {
                            score = s;
                        }
                    }
                }
                if score < 0 {
                    continue;
                }
                if e.concept_id == "web.page.button" {
                    score += 10;
                }
                if score > best_score {
                    best = Some(e.clone());
                    best_score = score;
                }
            }
            best
        };
        if let Some(b) = pick(COOKIE_REJECT_WORDS) {
            return (Some(b), true);
        }
        if let Some(b) = pick(COOKIE_ACCEPT_WORDS) {
            return (Some(b), true);
        }
        (None, true)
    }

    /// The dialog guard's handling of a cookie banner that appeared on the
    /// page: its own Reject/Accept button is clicked (a person does the same),
    /// and the banner is left alone when no consent button reads on it. It
    /// reports whether the box was such a banner (the guard then does not back
    /// out of it with Escape and does not stop the task).
    pub fn dismiss_cookie_banner(&mut self, ctx: &Ctx, obs: &Arc<Observation>, box_: Rect) -> bool {
        let (btn, ok) = self.cookie_banner_at(ctx, obs, box_);
        if !ok {
            return false;
        }
        let Some(btn) = btn else {
            self.event(
                "guard",
                "web.cookie",
                "pixel.page-text",
                &format!(
                    "a cookie banner is part of the page at {} with no consent button read on it: ignored (it is the page's own bar, no dialog)",
                    fmt_rect(box_)
                ),
            );
            return true;
        };
        let (cx, cy) = btn.rect.center();
        let label = clip_text(&page_element_label(&btn), 60);
        self.event(
            "guard",
            "web.cookie",
            "pixel.page-text",
            &format!(
                "a cookie banner is part of the page at {}: clicking its {:?} button at ({},{}) to dismiss it",
                fmt_rect(box_),
                label,
                cx,
                cy
            ),
        );
        self.s.memory().record_event(
            "guard",
            "web.cookie",
            "cookie banner",
            &format!(
                "dismissed the page's cookie banner by clicking {:?} at ({},{})",
                label, cx, cy
            ),
            0,
        );
        if let Some(act) = self.raw_actuator() {
            // the click is the engine's own action: the screen settling after it is no stranger
            self.last_action_at = chrono::Utc::now();
            let _ = act.click(ctx, cx, cy);
            sleep_ctx(ctx, Duration::from_millis(500));
        }
        true
    }

    /// Reads what is written in one box of the page directly: every row of
    /// the box against the box's own background, and the filled boxes the
    /// words sit in as the box's buttons. It is the guard's own reading of a
    /// change on the page that the page's row reader did not reach — a notice
    /// box a site draws over the page (a cookie banner centred on the paper,
    /// with the page's own rows far behind it).
    pub fn box_page_text(
        &self,
        obs: &Arc<Observation>,
        box_: Rect,
    ) -> (Vec<String>, Vec<Arc<Evidence>>) {
        let px = Pixels::new(obs.clone(), "pixel.page-text");
        let box_ = box_.clamp(obs.w, obs.h);
        if box_.w() < 40 || box_.h() < 16 {
            return (Vec::new(), Vec::new());
        }
        let vocab = self.s.words();
        let bg = region_color(&px, box_);
        let mut seen: HashSet<Rect> = HashSet::new();
        let mut texts: Vec<String> = Vec::new();
        let mut buttons: Vec<Arc<Evidence>> = Vec::new();
        let mut add_button = |row: Rect, fill: Rgb, texts: &mut Vec<String>, buttons: &mut Vec<Arc<Evidence>>| -> bool {
            let label = read_button_label(&px, row, fill, &vocab);
            if label.is_empty() || seen.contains(&row) {
                return false;
            }
            seen.insert(row);
            texts.push(label.clone());
            buttons.push(Arc::new(Evidence {
                concept_id: "web.page.button".to_string(),
                rect: row,
                details: [
                    ("text".to_string(), json!(label)),
                    ("word".to_string(), json!(label)),
                ]
                .into_iter()
                .collect(),
                ..Default::default()
            }));
            true
        };
        for row in page_band_rows(&px, box_, bg, &vocab) {
            if row.box_ {
                add_button(row.rect, row.bg, &mut texts, &mut buttons);
                continue;
            }
            // A row that is a row of buttons side by side (a banner's Reject and
            // Accept): cut it into its pieces on the box's background and take
            // each filled box with its label read against its own fill.
            let mut boxes = 0;
            for sub in page_band_rows_on(&px, row.rect, bg, &vocab) {
                if sub.box_ && add_button(sub.rect, sub.bg, &mut texts, &mut buttons) {
                    boxes += 1;
                }
            }
            if boxes > 0 {
                continue;
            }
            let rd = read_line(&px, row.rect, Some(&vocab));
            let t = rd.text.trim().to_string();
            if !t.is_empty() {
                texts.push(t);
            }
            for w in &rd.words {
                let wr = word_rect(w);
                if wr.area() == 0 {
                    continue;
                }
                if let Some((b, fill)) = button_around(&px, wr, bg, box_) {
                    add_button(b, fill, &mut texts, &mut buttons);
                }
            }
        }
        (texts, buttons)
    }
}

/// The words written on a page element (its label, else the word read, else
/// its row).
pub fn page_element_label(e: &Evidence) -> String {
    for k in ["text", "word", "line"] {
        let v = e.detail_string(k);
        let v = v.trim();
        if !v.is_empty() {
            return v.to_string();
        }
    }
    String::new()
}

/// Formats a rectangle the way Go's `%v` prints a struct: `{x0 y0 x1 y1}`.
pub fn fmt_rect(r: Rect) -> String {
    format!("{{{} {} {} {}}}", r.x0, r.y0, r.x1, r.y1)
}
