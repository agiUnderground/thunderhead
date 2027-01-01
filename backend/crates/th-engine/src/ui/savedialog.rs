//! Port of `backend/internal/execution-engine/concept-space/v1/savedialog.go`.
//!
//! A "Save changes?" dialog: answered the way a person does. Closing a text
//! editor whose document has unsaved changes does not close it at once: the
//! editor asks ("Save changes to document 'Untitled 1' before closing?
//! [Cancel] [Discard changes] [Save]"). Unlike a terminal's "Close window?"
//! confirmation this dialog has no single positive answer: a person decides.
//! So does the engine, from the request and the document:
//!
//! - "discard the changes and close" / "close without saving" → Discard
//! - "save and close the editor" → Save, then the window closes
//! - a plain "close the editor": Save when the document already has a file (it
//!   is saved, then closed); Cancel when it is untitled — nothing is thrown
//!   away unasked — and the reply says so: "the editor has unsaved changes —
//!   not closed; save it first or say discard".
//!
//! The outcome is verified: after Save/Discard the window is gone, after
//! Cancel the window is still there and the dialog is not.

use crate::*;
use chrono::Utc;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

/// Normalises a button caption for matching: lower case, without mnemonics
/// (&Save, _Save), punctuation or extra spaces.
///
/// Go: `answerLabel`.
pub fn answer_label(s: &str) -> String {
    let s = s.replace('_', " ");
    norm_label_text(&s)
}

/// Reports whether a dialog's words are an editor's "save changes before
/// closing?" question (not a terminal's close confirmation and not a Save As
/// file chooser).
///
/// Go: `saveChangesDialogText`.
pub fn save_changes_dialog_text(text: &str, title: &str) -> bool {
    let t = text.to_lowercase();
    let ti = title.to_lowercase();
    let asks = t.contains("save")
        && (t.contains("changes")
            || t.contains("before closing")
            || t.contains("unsaved")
            || t.contains("permanently lost")
            || t.contains("not saved")
            || t.contains("save?")
            || t.contains("save it"));
    let title_says = ti.contains("save changes")
        || ti.contains("unsaved")
        || ti.trim() == "save?"
        || ti.contains("close without saving");
    asks || (title_says && t.contains("save"))
}

/// Reports whether an editor title names a document that already has a file
/// ("*notes.txt - Mousepad" → true; "*Untitled 1 - Mousepad", "Unsaved
/// Document 1 - gedit" → false): saving it needs no Save As dialog.
///
/// Go: `editorTitleHasName`.
pub fn editor_title_has_name(title: &str) -> bool {
    let mut t = title.trim().trim_start_matches('*').trim().to_string();
    for sep in [" - ", " — ", " – ", " (~/"] {
        if let Some(i) = t.rfind(sep) {
            if i > 0 {
                t = t[..i].trim().to_string();
                break;
            }
        }
    }
    let t = t.trim().to_string();
    if t.is_empty() {
        return false;
    }
    let low = t.to_lowercase();
    for p in ["untitled", "unsaved", "new document", "document 1", "no name", "nameless"] {
        if low == p
            || low.starts_with(&format!("{p} "))
            || low.starts_with(&format!("{p}-"))
            || low.starts_with(&format!("{p}_"))
        {
            return false;
        }
    }
    true
}

/// Decides how an editor's "Save changes?" dialog is answered for this
/// request: `"discard"`, `"save"` or `"cancel"` (see the module comment).
/// `companion_title` is the title of the editor window the dialog asks about.
///
/// Go: `saveDialogChoice`.
pub fn save_dialog_choice(request: &str, companion_title: &str) -> String {
    let low = request.to_lowercase();
    for p in [
        "discard",
        "don't save",
        "dont save",
        "do not save",
        "without saving",
        "throw away",
        "drop the changes",
        "lose the changes",
        "no need to save",
        "skip saving",
    ] {
        if low.contains(p) {
            return "discard".into();
        }
    }
    if low.contains("save") {
        return "save".into(); // "save and close the editor"
    }
    if editor_title_has_name(companion_title) {
        return "save".into(); // the document has a file: save it, then it closes
    }
    "cancel".into() // untitled: a plain close never throws the text away
}

/// Finds the button of a wanted answer on a dialog: `"save"` ("Save"),
/// `"discard"` ("Discard changes", "Don't Save", "Close without saving") or
/// `"cancel"` ("Cancel"). Returns the button's rect and its caption.
///
/// Go: `dialogAnswerRect`.
pub fn dialog_answer_rect(d: &CloseDialog, choice: &str) -> Option<(Rect, String)> {
    let mut best: Option<&DialogAnswer> = None;
    for a in &d.answers {
        let t = answer_label(&a.text);
        let matched = match choice {
            "save" => {
                t == "save"
                    || t == "save file"
                    || t == "save now"
                    || t == "save document"
                    || t == "save changes"
            }
            "discard" => {
                t.starts_with("discard")
                    || t.contains("don't save")
                    || t.contains("dont save")
                    || t.contains("without saving")
                    || t == "close without saving"
                    || t == "don't save"
            }
            "cancel" => t == "cancel" || t.starts_with("cancel ") || t == "no",
            _ => false,
        };
        if !matched {
            continue;
        }
        let better = match best {
            None => true,
            Some(b) => {
                a.rect.y0 > b.rect.y0 + 2
                    || (abs64(a.rect.y0 - b.rect.y0) <= 2 && a.rect.x0 > b.rect.x0)
            }
        };
        if better {
            best = Some(a);
        }
    }
    best.map(|b| (b.rect, b.text.clone()))
}

impl Runner {
    /// Answers a "Save changes?" dialog per `save_dialog_choice` and verifies
    /// the outcome: after Save/Discard the dialog and the editor window are
    /// gone (true); after Cancel the dialog is gone and the window stays open
    /// (false, with `save_dialog_note` saying why). When the wanted button
    /// cannot be read nothing is clicked — a save dialog is never answered
    /// blindly.
    ///
    /// Go: `answerSaveDialog`.
    pub fn answer_save_dialog(&mut self, ctx: &Ctx, d: &CloseDialog, target_id: u32) -> bool {
        if self.deps.actuator.is_none() {
            return false;
        }
        let mut d = d.clone();
        let mut target_id = target_id;
        if target_id == 0 {
            target_id = d.companion;
        }
        let mut comp_title = String::new();
        if let Some(obs) = self.observe(ctx, false) {
            if target_id != 0 {
                if let Some(w) = x11_window_in_obs(&obs, target_id) {
                    comp_title = w.title.clone();
                }
            }
        }
        let choice = save_dialog_choice(&self.deps.request, &comp_title);
        self.last_save_choice = choice.clone();
        let mut found = dialog_answer_rect(&d, &choice);
        if found.is_none() {
            // re-read the dialog once (the letter reader may have missed it)
            if let Some(fresh) = self.observe(ctx, true) {
                if let Some(nw) = x11_window_in_obs(&fresh, d.win.id) {
                    if let Some(d2) = self.close_dialog_text(ctx, &fresh, &nw) {
                        if d2.save_changes {
                            d = d2;
                        }
                    }
                }
            }
            found = dialog_answer_rect(&d, &choice);
        }
        if found.is_none() {
            // The wanted caption was not read (an icon beside the words can
            // merge into them: Mousepad's "⬇ Save"): GTK lays the dialog's
            // answers out in one row at its bottom — the one button of that row
            // that holds none of the read captions is the unread answer; it is
            // clicked only when its place in the row is the wanted one (Save
            // right-most, Cancel left-most), never otherwise.
            if let Some(fresh) = self.observe(ctx, true) {
                if let Some(nw) = x11_window_in_obs(&fresh, d.win.id) {
                    found = unread_answer_button(&fresh, &nw, &d.answers, &choice);
                }
            }
        }
        let Some((rect, mut caption)) = found else {
            self.save_dialog_note = format!(
                "the {:?} dialog asks about unsaved changes and its {:?} button could not be read: nothing was clicked — the window stays open with its changes",
                d.title, choice
            );
            let note = self.save_dialog_note.clone();
            self.event("broken", C_WINDOW, "pixel.letters", &note);
            return false;
        };
        if caption.is_empty() {
            caption = format!("({choice} button, caption unread)");
        }
        let (cx, cy) = rect.center();
        let verb = match choice.as_str() {
            "save" => "save its changes, then it closes",
            "discard" => "discard the changes, then it closes",
            _ => "cancel: the window stays open with its changes",
        };
        self.event(
            "act",
            C_WINDOW,
            "pixel.letters",
            &format!(
                "the {:?} dialog asks about unsaved changes ({:?}): {} — click {:?} at ({},{})",
                d.title,
                clip_text(&d.text, 120),
                verb,
                clip_text(&caption, 30),
                cx,
                cy
            ),
        );
        let Some(act) = self.deps.actuator.clone() else {
            return false;
        };
        if act.click(ctx, cx, cy).is_err() {
            return false;
        }
        // the dialog goes; after Save/Discard the window goes too (a save may
        // take a moment), after Cancel it must still be there
        let deadline = scaled_deadline(Duration::from_secs(5));
        let mut dialog_gone = false;
        while Utc::now() < deadline {
            if ctx.is_done() {
                return false;
            }
            sleep_ctx(ctx, Duration::from_millis(150));
            let Some(fresh) = self.observe(ctx, false) else {
                continue;
            };
            if x11_window_in_obs(&fresh, d.win.id).is_some() {
                continue;
            }
            dialog_gone = true;
            if target_id == 0 || x11_window_in_obs(&fresh, target_id).is_none() {
                if choice == "save" {
                    self.saved_before_close = true;
                } else if choice == "discard" {
                    self.discarded_before_close = true;
                }
                return true;
            }
            if choice == "cancel" {
                self.save_dialog_note =
                    "the editor has unsaved changes — not closed; save it first or say discard".into();
                self.event(
                    "met",
                    C_WINDOW,
                    "x11.windows",
                    "the dialog was cancelled: the editor is still open with its unsaved changes",
                );
                return false;
            }
        }
        if !dialog_gone {
            self.save_dialog_note = format!(
                "the {:?} dialog is still open after clicking {:?}: the window was not closed",
                d.title,
                clip_text(&caption, 30)
            );
            return false;
        }
        self.save_dialog_note = format!(
            "{:?} was clicked but the window is still open: it was not closed",
            clip_text(&caption, 30)
        );
        false
    }

    /// Answers "is the file saved?" / "does the file have unsaved changes?"
    /// from the editor's title: a leading "*" (or "(modified)") marks unsaved
    /// changes.
    ///
    /// Go: `savedAnswer`.
    pub fn saved_answer(&mut self, ctx: &Ctx, _res: &Resolution, _q: &Question) -> String {
        let Some(obs) = self.observe(ctx, true) else {
            return String::new();
        };
        let mut ws = self.editor_windows_in(&obs);
        if ws.is_empty() {
            // any other window whose title carries a modified marker (an editor
            // the graph does not name)
            for w in x11_windows_of(&obs) {
                if w.app() && !w.minimized && editor_title_modified(&w.title) && !confirm_dialog_window(&w) {
                    ws.push(w);
                }
            }
        }
        if ws.is_empty() {
            return "No text editor is open, so no file is open to be saved or unsaved.".into();
        }
        let mut modified: Vec<String> = Vec::new();
        let mut clean: Vec<String> = Vec::new();
        for w in &ws {
            if editor_title_modified(&w.title) {
                modified.push(w.title.clone());
            } else {
                clean.push(w.title.clone());
            }
        }
        if !modified.is_empty() {
            let who = "the editor's title";
            if ws.len() > 1 && !clean.is_empty() {
                return format!(
                    "No. One of the open documents has unsaved changes: {} reads {:?} (the * marks unsaved changes); {:?} is saved.",
                    who, modified[0], clean[0]
                );
            }
            return format!(
                "No. The file has unsaved changes: {} reads {:?} (the * marks unsaved changes).",
                who, modified[0]
            );
        }
        format!(
            "Yes. The file is saved: the editor's title reads {:?} — no unsaved-changes marker.",
            clean[0]
        )
    }

    /// Reads every text line of a dialog window off its pixels: its words and
    /// its button-like captions.
    ///
    /// Go: `readDialogWords`.
    pub fn read_dialog_words(&mut self, ctx: &Ctx, obs: &Arc<Observation>, w: &X11Window) -> (String, Vec<DialogAnswer>) {
        if w.width < 80 || w.height < 30 {
            return (String::new(), Vec::new());
        }
        let dr = w.rect();
        if dr.intersection(&Rect::new(0, 0, obs.w, obs.h)).is_empty() {
            return (String::new(), Vec::new());
        }
        let _ = self.s.ensure_evidence(ctx, obs, "desktop.label", 0);
        let px = Pixels::new(Arc::clone(obs), "pixel.letters");
        let vocab = self.s.words();
        let mut lines: Vec<String> = Vec::new();
        let mut answers: Vec<DialogAnswer> = Vec::new();
        for l in obs.evidence("desktop.label") {
            if l.rect.is_empty() {
                continue;
            }
            if !dr.contains_rect(&l.rect) && dr.containment_of(&l.rect) < 0.75 {
                continue;
            }
            let rd = read_line(&px, l.rect, Some(vocab.as_ref()));
            let t = rd.text.trim().to_string();
            if t.is_empty() {
                continue;
            }
            if button_caption(&t) {
                answers.push(DialogAnswer { rect: l.rect, text: t.clone() });
            }
            lines.push(t);
        }
        (lines.join(" "), answers)
    }

    /// Finds the file manager's overwrite confirmation open for the file
    /// manager window `fm_id`: its words and answers, or `None`.
    ///
    /// Go: `overwriteDialogFor` (returns `(*closeDialog, bool)`).
    pub fn overwrite_dialog_for(&mut self, ctx: &Ctx, obs: &Arc<Observation>, fm_id: u32) -> Option<CloseDialog> {
        let ws = x11_windows_of(obs);
        let fm: Option<X11Window> = if fm_id != 0 { x11_window_by_id(&ws, fm_id) } else { None };
        for w in &ws {
            if !w.app() || w.minimized || w.id == fm_id || w.width < 80 || w.height < 30 || !confirm_dialog_window(w) {
                continue;
            }
            if let Some(fm) = &fm {
                if !self.same_program_window(w, fm) {
                    continue;
                }
            }
            let (text, answers) = self.read_dialog_words(ctx, obs, w);
            if !overwrite_dialog_text(&text) {
                continue;
            }
            return Some(CloseDialog {
                win: w.clone(),
                companion: fm_id,
                title: w.title.clone(),
                text,
                answers,
                ..Default::default()
            });
        }
        None
    }
}

/// Reports whether a dialog's words are the file manager's "a file named X
/// already exists. Do you want to replace it?" question.
///
/// Go: `overwriteDialogText`.
pub fn overwrite_dialog_text(text: &str) -> bool {
    let t = text.to_lowercase();
    (t.contains("already exists") || t.contains("already exist"))
        && (t.contains("replace") || t.contains("overwrite"))
}

/// Picks the dialog's "Replace" button (plain "Replace" over "Replace All").
///
/// Go: `overwriteReplaceAnswer` (returns `(Rect, string, bool)`).
pub fn overwrite_replace_answer(answers: &[DialogAnswer]) -> Option<(Rect, String)> {
    let mut all: Option<&DialogAnswer> = None;
    for a in answers {
        let t = answer_label(&a.text);
        if t.starts_with("don't replace") || t.starts_with("do not replace") {
            continue;
        }
        if t == "replace" {
            return Some((a.rect, a.text.clone()));
        }
        if t.starts_with("replace") && all.is_none() {
            all = Some(a);
        }
    }
    all.map(|a| (a.rect, a.text.clone()))
}

/// A short content digest of a file (`""` when it cannot be read): the proof a
/// pasted copy landed with the source's content.
///
/// Go: `fileDigest`.
pub fn file_digest(path: &str) -> String {
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    let digest = sha256(&bytes);
    let mut out = String::with_capacity(16);
    for b in &digest {
        out.push_str(&format!("{b:02x}"));
    }
    out.truncate(16);
    out
}

/// Finds the dialog's answer button whose caption was not read: a detected
/// button in the answers' row (the bottom row of the dialog) that contains
/// none of the read captions. It is the wanted answer only by its place: Save
/// is the right-most answer, Cancel the left-most.
///
/// Go: `unreadAnswerButton` (returns `(Rect, string, bool)`).
pub fn unread_answer_button(
    obs: &Observation,
    w: &X11Window,
    answers: &[DialogAnswer],
    choice: &str,
) -> Option<(Rect, String)> {
    if answers.is_empty() {
        return None;
    }
    let dr = w.rect();
    // the answers' row: the bottom-most read caption's vertical band
    let mut row_y0 = answers[0].rect.y0;
    for a in &answers[1..] {
        if a.rect.y0 > row_y0 {
            row_y0 = a.rect.y0;
        }
    }
    let mut row: Vec<Rect> = Vec::new();
    let mut seen: HashSet<Rect> = HashSet::new();
    for cid in ["desktop.press-button", "desktop.button"] {
        for b in obs.evidence(cid) {
            if b.rect.is_empty() || seen.contains(&b.rect) || !dr.contains_rect(&b.rect.pad(-2)) {
                continue;
            }
            // a button of the answers' row: it holds a read caption of that row
            let mut in_row = false;
            for a in answers {
                if abs64(a.rect.y0 - row_y0) <= 6 && (b.rect.contains_rect(&a.rect) || b.rect.iou(&a.rect) > 0.0) {
                    in_row = true;
                }
            }
            if !in_row {
                continue;
            }
            seen.insert(b.rect);
            row.push(b.rect);
        }
    }
    if row.len() < 2 {
        return None;
    }
    row.sort_by(|a, b| a.x0.cmp(&b.x0));
    let mut unread: Vec<Rect> = Vec::new();
    for b in &row {
        let mut free = true;
        for a in answers {
            if abs64(a.rect.y0 - row_y0) <= 6 && b.contains_rect(&a.rect) {
                free = false;
            }
        }
        if free {
            unread.push(*b);
        }
    }
    if unread.len() != 1 {
        return None;
    }
    let target = unread[0];
    match choice {
        "save" => {
            if target.x1 >= row[row.len() - 1].x1 - 2 {
                return Some((target, String::new()));
            }
        }
        "cancel" => {
            if target.x0 <= row[0].x0 + 2 {
                return Some((target, String::new()));
            }
        }
        _ => {}
    }
    None
}

/// SHA-256 (FIPS 180-4) of `data`, the digest Go's `crypto/sha256` gives.
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let temp1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How an editor's "Save changes?" dialog is answered follows the request:
    /// discard words → Discard; "save" → Save; a plain close saves a document
    /// that already has a file and cancels on an untitled one (never throws the
    /// text away unasked).
    ///
    /// Go: `TestR5hSaveDialogChoice` (r5h_fixes_test.go).
    #[test]
    fn r5h_save_dialog_choice() {
        let cases = [
            ("close the text editor", "*Untitled 1 - Mousepad", "cancel"),
            ("close the window", "*Unsaved Document 1 - gedit", "cancel"),
            ("close the editor", "*notes.txt - Mousepad", "save"),
            ("close the editor", "*~/todo.md - Mousepad", "save"),
            ("discard the changes and close", "*Untitled 1 - Mousepad", "discard"),
            ("close the editor without saving", "*notes.txt - Mousepad", "discard"),
            ("don't save, just close it", "*Untitled 1 - Mousepad", "discard"),
            ("save and close the editor", "*Untitled 1 - Mousepad", "save"),
            ("save the file and close the editor", "*notes.txt - Mousepad", "save"),
        ];
        for (request, title, want) in cases {
            let got = save_dialog_choice(request, title);
            assert_eq!(got, want, "saveDialogChoice({request:?}, {title:?})");
        }
        assert!(editor_title_has_name("*notes.txt - Mousepad"));
        assert!(!editor_title_has_name("*Untitled 1 - Mousepad"));
        assert!(!editor_title_has_name("Unsaved Document 3 - gedit"));
        assert!(!editor_title_has_name("Untitled - Mousepad"));
    }

    /// The dialog is told apart from a terminal's close confirmation and from a
    /// Save As file chooser; its buttons are matched with or without mnemonics.
    ///
    /// Go: `TestR5hSaveDialogDetection` (r5h_fixes_test.go).
    #[test]
    fn r5h_save_dialog_detection() {
        assert!(save_changes_dialog_text(
            r#"Save changes to document "Untitled 1" before closing? If you don't save, changes will be permanently lost."#,
            "Mousepad"
        ));
        assert!(save_changes_dialog_text(
            "Do you want to save the changes to the document before closing?",
            "Save changes?"
        ));
        assert!(!save_changes_dialog_text(
            "Close window? There is still a process running. Closing this window will kill it.",
            "Warning"
        ));
        assert!(!save_changes_dialog_text("Name the file to save", "Save As"));
        let d = CloseDialog {
            answers: vec![
                DialogAnswer { rect: Rect::new(10, 10, 50, 30), text: "Cancel".into() },
                DialogAnswer { rect: Rect::new(60, 10, 150, 30), text: "Discard Changes".into() },
                DialogAnswer { rect: Rect::new(160, 10, 220, 30), text: "_Save".into() },
            ],
            ..Default::default()
        };
        for (choice, want_x) in [("cancel", 10), ("discard", 60), ("save", 160)] {
            match dialog_answer_rect(&d, choice) {
                Some((rect, _cap)) => assert_eq!(rect.x0, want_x, "answer {choice:?}"),
                None => panic!("answer {choice:?} not found"),
            }
        }
        let d2 = CloseDialog {
            answers: vec![
                DialogAnswer { rect: Rect::new(0, 0, 1, 1), text: "Cancel".into() },
                DialogAnswer { rect: Rect::new(2, 0, 3, 1), text: "Don't Save".into() },
            ],
            ..Default::default()
        };
        let got = dialog_answer_rect(&d2, "discard");
        assert!(
            matches!(&got, Some((_, cap)) if cap == "Don't Save"),
            "\"Don't Save\" should be the discard answer, got {got:?}"
        );
        // the file manager's overwrite question and its Replace button
        assert!(overwrite_dialog_text(
            r#"A file named "notes.txt" already exists. Do you want to replace it?"#
        ));
        let ov = vec![
            DialogAnswer { rect: Rect::new(0, 0, 1, 1), text: "Cancel".into() },
            DialogAnswer { rect: Rect::new(2, 0, 3, 1), text: "Skip".into() },
            DialogAnswer { rect: Rect::new(4, 0, 5, 1), text: "Replace All".into() },
            DialogAnswer { rect: Rect::new(6, 0, 7, 1), text: "Replace".into() },
        ];
        let got = overwrite_replace_answer(&ov);
        assert!(
            matches!(&got, Some((_, cap)) if cap == "Replace"),
            "plain Replace should be picked over Replace All, got {got:?}"
        );
        assert!(overwrite_replace_answer(&ov[..3]).is_some(), "Replace All should be picked when it is the only replace answer");
    }

    /// `fileDigest` is the first 16 hex digits of the SHA-256 of the file.
    #[test]
    fn file_digest_is_first_16_hex_of_sha256() {
        let dir = std::env::temp_dir().join(format!("th-file-digest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let p = dir.join("abc.txt");
        std::fs::write(&p, b"abc").expect("write");
        assert_eq!(file_digest(p.to_str().expect("path")), "ba7816bf8f01cfea");
        assert_eq!(file_digest("/nonexistent/thunderhead/nope"), "");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod r5h_savedialog_tests {
    use super::*;

    /// Go `TestR5hSaveDialogChoice` (r5h_fixes_test.go): how an editor's
    /// "Save changes?" dialog is answered follows the request.
    #[test]
    fn r5h_save_dialog_choice() {
        let cases: &[(&str, &str, &str)] = &[
            ("close the text editor", "*Untitled 1 - Mousepad", "cancel"),
            ("close the window", "*Unsaved Document 1 - gedit", "cancel"),
            ("close the editor", "*notes.txt - Mousepad", "save"),
            ("close the editor", "*~/todo.md - Mousepad", "save"),
            ("discard the changes and close", "*Untitled 1 - Mousepad", "discard"),
            ("close the editor without saving", "*notes.txt - Mousepad", "discard"),
            ("don't save, just close it", "*Untitled 1 - Mousepad", "discard"),
            ("save and close the editor", "*Untitled 1 - Mousepad", "save"),
            ("save the file and close the editor", "*notes.txt - Mousepad", "save"),
        ];
        for (request, title, want) in cases {
            assert_eq!(save_dialog_choice(request, title), *want, "saveDialogChoice({request:?}, {title:?})");
        }
        assert!(editor_title_has_name("*notes.txt - Mousepad"));
        assert!(!editor_title_has_name("*Untitled 1 - Mousepad"));
        assert!(!editor_title_has_name("Unsaved Document 3 - gedit"));
        assert!(!editor_title_has_name("Untitled - Mousepad"));
    }
}

/// Go: `r5h_fixes_test.go` — the "Save changes?" dialog answered end-to-end on
/// a fake desktop: an untitled document is never discarded unasked, a named one
/// is saved and closed, "discard" / "save" words decide the answer, and "is
/// the file saved?" reads the editor's title.
#[cfg(test)]
mod r5h_save_close_flow_tests {
    use super::*;
    use crate::test_support::{crash_page_test_font, run_wd, WdDesktop, WdWin, WaitScaleGuard};

    /// The editor window of the r5h tests: a Mousepad window whose document is
    /// named as `save_dialog` ("Untitled 1", "notes.txt") (Go's `r5hEditor`).
    fn r5h_editor(id: u32, title: &str, save_dialog: &str, active: bool) -> WdWin {
        WdWin {
            id,
            title: title.to_string(),
            class: "Mousepad".to_string(),
            instance: "mousepad".to_string(),
            rect: Rect::new(200, 120, 1100, 800),
            save_dialog: save_dialog.to_string(),
            active,
            ..Default::default()
        }
    }

    /// "close the text editor" on an untitled document with unsaved changes:
    /// the "Save changes?" dialog is answered Cancel — never Discard — the
    /// editor stays open and the reply says why.
    ///
    /// Go: `TestR5hCloseUntitledEditorCancelsAndReports`.
    #[test]
    fn r5h_close_untitled_editor_cancels_and_reports() {
        let _scale = WaitScaleGuard::new(0.15);
        if crash_page_test_font().is_none() {
            eprintln!("skipping: no sans font to render the dialog text");
            return;
        }
        let d = WdDesktop::new();
        d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
        let ed = d.add(r5h_editor(301, "*Untitled 1 - Mousepad", "Untitled 1", true));
        let (rep, _act, r) = run_wd(&d, "close the text editor");
        assert_eq!(
            rep.status(),
            STATUS_BROKEN,
            "status = {:?} ({:?}), want broken (not completed): nothing was closed",
            rep.status(),
            rep.detail()
        );
        assert!(
            rep.detail().contains("unsaved changes") && rep.detail().contains("discard"),
            "detail = {:?}, want the unsaved-changes note telling to save first or say discard",
            rep.detail()
        );
        assert!(
            d.by_id(ed).is_some(),
            "the editor with unsaved changes was closed: {:?} (detail {:?})",
            d.ids(),
            rep.detail()
        );
        for id in d.ids() {
            if let Some(w) = d.by_id(id) {
                assert!(
                    w.dialog_of != ed,
                    "the Save changes? dialog is still open: {w:?}"
                );
            }
        }
        assert_eq!(
            d.dialog_clicks(),
            vec!["Cancel".to_string()],
            "dialog buttons clicked = {:?}, want exactly Cancel",
            d.dialog_clicks()
        );
        assert_eq!(
            r.last_save_choice, "cancel",
            "lastSaveChoice = {:?}, want cancel",
            r.last_save_choice
        );
        // Go records whether a judge note mentions the unsaved changes and
        // ignores it (`_ = judged`).
        let _judged = r
            .episode()
            .timeline
            .iter()
            .any(|e| e.kind == "judge" && e.note.contains("unsaved changes"));
    }

    /// "close the editor" on a named document ("*notes.txt - Mousepad"): the
    /// dialog is answered Save — the file is saved, then the window closes.
    ///
    /// Go: `TestR5hCloseNamedEditorSavesThenCloses`.
    #[test]
    fn r5h_close_named_editor_saves_then_closes() {
        let _scale = WaitScaleGuard::new(0.15);
        if crash_page_test_font().is_none() {
            eprintln!("skipping: no sans font to render the dialog text");
            return;
        }
        let d = WdDesktop::new();
        d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
        let ed = d.add(r5h_editor(311, "*notes.txt - Mousepad", "notes.txt", true));
        let (rep, _act, _r) = run_wd(&d, "close the editor");
        assert_eq!(
            rep.status(),
            STATUS_COMPLETED,
            "status = {:?} ({:?}), want completed",
            rep.status(),
            rep.detail()
        );
        assert!(
            d.by_id(ed).is_none(),
            "the editor is still open: {:?} (detail {:?})",
            d.ids(),
            rep.detail()
        );
        assert_eq!(
            d.dialog_clicks(),
            vec!["_Save".to_string()],
            "dialog buttons clicked = {:?}, want exactly Save",
            d.dialog_clicks()
        );
        assert!(
            rep.detail().contains("saved first"),
            "detail = {:?}, want it to say the changes were saved first",
            rep.detail()
        );
    }

    /// "discard the changes and close the editor" answers Discard; "save and
    /// close the editor" answers Save — both then see the window closed.
    ///
    /// Go: `TestR5hDiscardOrSaveThenClose`.
    #[test]
    fn r5h_discard_or_save_then_close() {
        let _scale = WaitScaleGuard::new(0.15);
        if crash_page_test_font().is_none() {
            eprintln!("skipping: no sans font to render the dialog text");
            return;
        }
        for (request, click, title) in [
            (
                "discard the changes and close the editor",
                "Discard Changes",
                "*Untitled 1 - Mousepad",
            ),
            (
                "close the editor without saving",
                "Discard Changes",
                "*notes.txt - Mousepad",
            ),
            (
                "save and close the editor",
                "_Save",
                "*notes.txt - Mousepad",
            ),
        ] {
            let d = WdDesktop::new();
            d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
            let ed = d.add(r5h_editor(321, title, "notes.txt", true));
            let (rep, _act, _r) = run_wd(&d, request);
            assert_eq!(
                rep.status(),
                STATUS_COMPLETED,
                "{request:?}: status = {:?} ({:?}), want completed",
                rep.status(),
                rep.detail()
            );
            assert!(
                d.by_id(ed).is_none() && d.dialog_clicks() == vec![click.to_string()],
                "{request:?}: editor open={} dialogClicks={:?}, want it closed after clicking {click:?} (detail {:?})",
                d.by_id(ed).is_some(),
                d.dialog_clicks(),
                rep.detail()
            );
        }
    }

    /// "is the file saved?" / "does the file have unsaved changes?" is answered
    /// from the editor's title: the leading * marks unsaved changes.
    ///
    /// Go: `TestR5hIsFileSaved`.
    #[test]
    fn r5h_is_file_saved() {
        if crash_page_test_font().is_none() {
            eprintln!("skipping: no sans font");
            return;
        }
        for (title, request, want, not_want) in [
            ("*Untitled 1 - Mousepad", "is the file saved?", "No.", "Yes."),
            (
                "*notes.txt - Mousepad",
                "does the file have unsaved changes?",
                "No.",
                "Yes.",
            ),
            (
                "notes.txt - Mousepad",
                "is the file saved?",
                "Yes.",
                "unsaved changes:",
            ),
        ] {
            let d = WdDesktop::new();
            d.set_docks(vec![Rect::new(0, 1032, 1920, 1080)]);
            d.add(r5h_editor(331, title, "", true));
            let (rep, _act, _r) = run_wd(&d, request);
            assert_eq!(
                rep.status(),
                STATUS_COMPLETED,
                "{request:?} ({title:?}): status = {:?} ({:?})",
                rep.status(),
                rep.detail()
            );
            let unwanted = !not_want.is_empty()
                && rep.detail().contains(not_want)
                && not_want != "Yes.";
            assert!(
                rep.detail().starts_with(want) && !unwanted,
                "{request:?} ({title:?}): detail = {:?}, want it to start with {want:?}",
                rep.detail()
            );
        }
        // no editor open: says so rather than guessing
        let d = WdDesktop::new();
        let (rep, _act, _r) = run_wd(&d, "is the file saved?");
        assert!(
            rep.status() == STATUS_COMPLETED && rep.detail().contains("No text editor is open"),
            "with no editor open: status = {:?} ({:?})",
            rep.status(),
            rep.detail()
        );
    }
}
