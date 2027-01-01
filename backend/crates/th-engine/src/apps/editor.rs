//! Port of `backend/internal/execution-engine/concept-space/v1/editor.go`.
//!
//! The text editor: typing, opening a file, saving. A text editor holds a
//! document and is driven like a person drives it: the text to type is typed
//! at the caret of the editor's window (each line with Enter between lines),
//! a file is opened by running the editor with its path, and saving goes
//! through the editor's own Save / Save As dialog (Ctrl+S, Ctrl+Shift+S, the
//! path typed into the dialog's Name field, Enter) and is verified on disk —
//! the file really holds what was written.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;

use chrono::Utc;
use regex::Regex;
use serde_json::Value;

use crate::*;

/// "go to the end" (of the document / file): the caret to the end of the text.
fn re_go_to_end() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^\s*go\s+to\s+(?:the\s+)?(?:end|bottom)(?:\s+of\s+(?:the\s+)?(?:file|document|text|editor|buffer|line|page))?\s*$")
            .expect("static regex")
    });
    &RE
}

/// The part before a colon that introduces literal text to type ("type:
/// hello", "write this text: a\nb", "add a new line: three").
fn re_typed_verb_prefix() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(?:please\s+|now\s+|then\s+|and\s+)*(?:go\s+to\s+the\s+end\s*,?\s*(?:and\s+)?)?(?:type|write|enter|input|put|insert|add|append)\b")
            .expect("static regex")
    });
    &RE
}

/// "run /root/hello.sh": run a script file.
fn re_run_script() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^\s*(?:please\s+)?(?:run|execute|start)\s+(?:the\s+)?(?:script\s+)?((?:~/|/|\.\.?/)[^\s,;]+)\s*$")
            .expect("static regex")
    });
    &RE
}

/// A bare file name ("notes.txt", "todo.md") in a request.
fn re_file_token() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|\s)([A-Za-z0-9_-]+\.[A-Za-z0-9]{1,6})(?:$|[\s,;.!?])")
            .expect("static regex")
    });
    &RE
}

/// The extensions of file names a request may write out and that must not be
/// read as concepts ("notes.txt" names a file, not the Notes app; "hello.sh"
/// a script, not a shell).
fn known_file_ext(ext: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "md"
            | "markdown"
            | "sh"
            | "bash"
            | "py"
            | "js"
            | "ts"
            | "json"
            | "xml"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "css"
            | "html"
            | "htm"
            | "go"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "rs"
            | "java"
            | "rb"
            | "php"
            | "pl"
            | "lua"
            | "sql"
            | "csv"
            | "tsv"
            | "log"
            | "rst"
            | "tex"
            | "bat"
            | "ps1"
            | "desktop"
            | "pdf"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "svg"
            | "webp"
            | "bmp"
            | "zip"
            | "tar"
            | "gz"
            | "tgz"
            | "bz2"
            | "xz"
            | "7z"
            | "rar"
            | "doc"
            | "docx"
            | "odt"
            | "xls"
            | "xlsx"
            | "ods"
            | "ppt"
            | "pptx"
            | "mp3"
            | "mp4"
            | "wav"
            | "ogg"
            | "mkv"
            | "avi"
            | "mov"
            | "flac"
            | "deb"
            | "rpm"
            | "iso"
            | "img"
            | "diff"
            | "patch"
            | "lock"
    )
}

/// The extension of a file name without its dot (Go's local `filepathExt`
/// in `resolve.go`: "notes.txt" → "txt"), unlike Go's `filepath.Ext`.
fn ext_no_dot(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) => &name[i + 1..],
        None => "",
    }
}

/// A request that gives literal text after a colon, split into the command
/// part and the text itself.
#[derive(Clone, Debug, Default)]
pub(crate) struct TypedColon {
    pub cmd: String,
    pub lit: String,
    pub newline: bool,
    pub replace: bool,
}

/// Splits a request that gives literal text after a colon into the command
/// part and the text itself: "type: buy milk" → ("type", "buy milk"); "write
/// this text: a\nb" → ("write this text", "a\nb"); "add a new line: three" →
/// ("add a new line", "three"). The literal is kept exactly (newlines and
/// punctuation included) — its words are never read as concepts.
pub(crate) fn split_typed_colon(text: &str) -> Option<TypedColon> {
    let i = text.find(':')?;
    if i == 0 {
        return None;
    }
    let before = text[..i].trim().to_string();
    let after = &text[i + 1..];
    if before.is_empty() || after.trim().is_empty() || before.chars().count() > 80 {
        return None;
    }
    if after.trim_start().starts_with("//") {
        return None; // an address ("http://…"), not text after a colon
    }
    if before.contains('/') || before.contains('\\') {
        return None;
    }
    if !re_typed_verb_prefix().is_match(&before) {
        return None;
    }
    let lit = after
        .strip_prefix(' ')
        .unwrap_or(after)
        .trim_end_matches(['\r', '\n'])
        .to_string();
    let low = before.to_lowercase();
    let add = low.contains("add") || low.contains("append") || low.contains("insert");
    let newline = low.contains("new line")
        || low.contains("newline")
        || (add && low.contains("line"))
        || (add && low.contains("end"))
        || low.contains("append");
    // "write this text: …" (as opposed to "type: …" at the caret or "add a
    // new line: …" at the end) writes the text as the document: what was in
    // the buffer before is replaced.
    let mut verb = low.trim().to_string();
    for p in ["please ", "now ", "then ", "and "] {
        verb = verb.strip_prefix(p).unwrap_or(&verb).to_string();
    }
    let replace = verb.starts_with("write") && !newline;
    Some(TypedColon {
        cmd: before,
        lit,
        newline,
        replace,
    })
}

/// Reads a request that types literal text ("type: …", "write this text: …",
/// "add a new line: …") or moves the caret to the end ("go to the end").
/// `None` when the request is not one of those.
pub fn editor_text_request(g: &Graph, text: &str) -> Option<Resolution> {
    if re_go_to_end().is_match(text) {
        if let Some(c) = g.get("desktop.text-editor") {
            let mut params = HashMap::new();
            params.insert("key".to_string(), Value::String("ctrl+end".to_string()));
            return Some(Resolution {
                concept_id: c.id.clone(),
                concept_name: c.name.clone(),
                action_id: "act.key".to_string(),
                action_name: "key".to_string(),
                confidence: 0.9,
                act_on: c.id.clone(),
                params,
                reason: "go to the end of the text".to_string(),
                tokens: tokenize(text),
                ..Resolution::default()
            });
        }
    }
    let tc = split_typed_colon(text)?;
    let mut params: HashMap<String, Value> = HashMap::new();
    params.insert("text".to_string(), Value::String(tc.lit.clone()));
    params.insert("typed".to_string(), Value::Bool(true));
    if tc.newline {
        params.insert("at".to_string(), Value::String("end".to_string()));
        params.insert("newline".to_string(), Value::Bool(true));
    }
    if tc.replace {
        params.insert("replace".to_string(), Value::Bool(true));
    }
    let (mut id, mut name, mut act_on) = (
        "display".to_string(),
        "display".to_string(),
        "display".to_string(),
    );
    if let Some(r) = resolve_local_ctx(g, &tc.cmd, &ResolveContext::default()) {
        if editor_names_target(g, &r) {
            id = r.concept_id.clone();
            name = r.concept_name.clone();
            act_on = r.act_on.clone();
        }
    }
    let lines = tc.lit.matches('\n').count() + 1;
    Some(Resolution {
        concept_id: id,
        concept_name: name,
        action_id: "act.type".to_string(),
        action_name: "type".to_string(),
        confidence: 0.9,
        params,
        act_on,
        tokens: tokenize(text),
        reason: format!("type the text given ({lines} line(s))"),
        ..Resolution::default()
    })
}

/// Reports whether the command part of a colon-literal request names a real
/// target ("in the text editor", "in the terminal") and not a notion its
/// words happen to spell ("write this text" is editing text, "add a new
/// line" is a line of text).
fn editor_names_target(g: &Graph, r: &Resolution) -> bool {
    if r.concept_id.is_empty() || r.concept_id == "display" {
        return false;
    }
    if g.is_a(&r.concept_id, "function") || g.is_a(&r.concept_id, "action") {
        return false;
    }
    if r.concept_id == "text" || r.concept_id.starts_with("text.") {
        return false;
    }
    true
}

/// Completes the command part of a colon-literal request with the subject
/// from the previous step ("type: hello" → "type text editor: hello") without
/// touching the literal text.
pub fn complete_colon_request(
    g: &Graph,
    request: &str,
    subject: &str,
    _where_: &str,
) -> (String, bool) {
    let Some(tc) = split_typed_colon(request) else {
        return (request.to_string(), false);
    };
    if subject.is_empty() {
        return (request.to_string(), false);
    }
    let eff = format!("{} {}", tc.cmd.trim(), subject).trim().to_string();
    if resolve_local(g, &eff).is_none() {
        return (request.to_string(), false);
    }
    (format!("{eff}: {}", tc.lit), true)
}

/// Hides bare file names ("notes.txt") from object matching: they name a file
/// on disk, not the concepts their words happen to spell ("notes" is not the
/// Notes app, "script" not the shell's script concept).
pub fn mask_file_names(g: &Graph, text: &str) -> String {
    re_file_token()
        .replace_all(text, |caps: &regex::Captures| {
            let m = caps.get(0).map(|m| m.as_str()).unwrap_or("");
            let tok = m.trim();
            if tok.is_empty() || path_is_known_folder(g, tok) {
                return m.to_string();
            }
            if !known_file_ext(&ext_no_dot(tok).to_lowercase()) {
                return m.to_string();
            }
            " ".to_string()
        })
        .into_owned()
}

/// "write the text hello world into /root/hello.txt": writing a text into a
/// file.
fn re_write_text_to_file() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^\s*(?:please\s+)?(?:write|put|save|enter)\s+(.+?)\s+(?:into|to)\s+((?:~/|/|\.\.?/)[^\s,;]+)\s*$")
            .expect("static regex")
    });
    &RE
}

/// Reads "write the text hello world into /root/hello.txt": writing a text
/// into a file.
pub fn write_text_to_file_resolution(g: &Graph, text: &str) -> Option<Resolution> {
    let m = re_write_text_to_file().captures(text)?;
    let mut body = m[1].trim().to_string();
    let low = body.to_lowercase();
    for pre in [
        "this text ",
        "the following text ",
        "the text ",
        "the words ",
        "the word ",
        "the line ",
        "the lines ",
        "the content ",
        "the message ",
        "some text ",
        "text ",
    ] {
        if low.starts_with(pre) {
            body = body[pre.len()..].trim().to_string();
            break;
        }
    }
    let q = quoted_text(&body);
    if !q.is_empty() {
        body = q;
    }
    let body = body.trim_matches(['"', '\'']).to_string();
    let path = m[2].trim_end_matches(['.', ',', ';', ':']).to_string();
    if body.is_empty() || path.is_empty() {
        return None;
    }
    match body.to_lowercase().as_str() {
        "file" | "the file" | "document" | "the document" | "folder" | "directory" => {
            return None; // "write the file to …" names no text to write
        }
        _ => {}
    }
    let (id, name) = match g.get("file") {
        Some(c) => (c.id.clone(), c.name.clone()),
        None => ("file".to_string(), "file".to_string()),
    };
    let mut params = HashMap::new();
    params.insert("text".to_string(), Value::String(body.clone()));
    params.insert("path".to_string(), Value::String(path.clone()));
    params.insert("writeText".to_string(), Value::Bool(true));
    Some(Resolution {
        concept_id: id.clone(),
        concept_name: name,
        action_id: "act.save".to_string(),
        action_name: "write".to_string(),
        confidence: 0.9,
        act_on: id,
        params,
        reason: format!("write the text {body:?} into {path}"),
        tokens: tokenize(text),
        ..Resolution::default()
    })
}

/// Reads "run /root/hello.sh": running a script file.
pub fn script_run_resolution(g: &Graph, text: &str) -> Option<Resolution> {
    let m = re_run_script().captures(text)?;
    let path = m[1].trim_end_matches(['.', ',', ';', ':']).to_string();
    if path.is_empty() {
        return None;
    }
    let c = g.get("desktop.terminal")?;
    let mut params = HashMap::new();
    params.insert("script".to_string(), Value::String(path.clone()));
    params.insert(
        "cmd".to_string(),
        Value::String(clean_go_path(&expand_path(&path))),
    );
    Some(Resolution {
        concept_id: c.id.clone(),
        concept_name: c.name.clone(),
        action_id: "act.run".to_string(),
        action_name: "run".to_string(),
        confidence: 0.9,
        act_on: c.id.clone(),
        params,
        reason: format!("run the script {path}"),
        tokens: tokenize(text),
        ..Resolution::default()
    })
}

/// The shell line that runs a script file: the file itself when it is
/// executable, else the interpreter its #! line names (a script just written
/// in the editor is not executable) — or the usual interpreter for its
/// extension.
pub fn script_run_command(path: &str) -> String {
    if let Ok(st) = std::fs::metadata(path) {
        use std::os::unix::fs::PermissionsExt;
        if st.permissions().mode() & 0o111 != 0 {
            return shell_quote(path);
        }
    }
    if let Ok(data) = std::fs::read_to_string(path) {
        let first = data.split('\n').next().unwrap_or("");
        if let Some(rest) = first.strip_prefix("#!") {
            let fields: Vec<&str> = rest.split_whitespace().collect();
            if !fields.is_empty() {
                if fields[0].ends_with("env") && fields.len() >= 2 {
                    return format!("{} {}", fields[1..].join(" "), shell_quote(path));
                }
                return format!("{} {}", fields.join(" "), shell_quote(path));
            }
        }
    }
    match filepath_ext(path).to_lowercase().as_str() {
        ".py" => format!("python3 {}", shell_quote(path)),
        ".js" => format!("node {}", shell_quote(path)),
        ".rb" => format!("ruby {}", shell_quote(path)),
        ".pl" => format!("perl {}", shell_quote(path)),
        _ => format!("sh {}", shell_quote(path)),
    }
}

/// The file path an open request names ("" when none).
fn editor_open_path(res: &Resolution) -> String {
    match res.params.get("path").and_then(|v| v.as_str()) {
        Some(p) => p.trim().to_string(),
        None => String::new(),
    }
}

/// Reports whether a window is a dialog of the editor (its Save As / Open
/// dialog) rather than the editor's own window.
pub fn editor_is_dialog(w: &X11Window) -> bool {
    if w.type_.eq_ignore_ascii_case("dialog") || w.transient_for != 0 {
        return true;
    }
    let t = w.title.trim().to_lowercase();
    // A window titled with just the program's name is a startup dialog of
    // the editor (Mousepad's "previous session did not end normally —
    // restore?" prompt), not a document window ("Untitled 1 - Mousepad").
    if matches!(
        t.as_str(),
        "mousepad" | "gedit" | "kate" | "leafpad" | "xed" | "pluma"
    ) {
        return true;
    }
    for n in [
        "save as",
        "save file",
        "save",
        "open file",
        "open",
        "select file",
        "confirm",
        "find and replace",
        "find",
        "replace",
        "go to",
    ] {
        if t == n || t.starts_with(&format!("{n} ")) {
            return true;
        }
    }
    false
}

/// The file path an editor's title names ("/root/todo.txt - Mousepad" →
/// /root/todo.txt; "Untitled 1 - Mousepad" → ""). A leading "*" marks unsaved
/// changes.
pub fn editor_title_path(title: &str) -> String {
    let mut t = title.trim().trim_start_matches(['*', ' ']).to_string();
    for sep in [" - ", " — ", " – ", " (~/"] {
        if let Some(i) = t.rfind(sep) {
            if i > 0 {
                t = t[..i].trim().to_string();
                break;
            }
        }
    }
    t = t.trim().to_string();
    for suffix in ["(modified)", "[modified]"] {
        if let Some(s) = t.strip_suffix(suffix) {
            t = s.trim().to_string();
        }
    }
    if t.starts_with('/') || t.starts_with("~/") {
        return clean_go_path(&expand_path(&t));
    }
    String::new()
}

/// Reports whether the title marks unsaved changes.
pub fn editor_title_modified(title: &str) -> bool {
    let t = title.trim();
    t.starts_with('*')
        || t.to_lowercase().contains("(modified)")
        || t.to_lowercase().contains("[modified]")
}

/// The part of the editor's window that holds the document: below the title
/// bar and the menu bar, above the bottom edge. Static rows (the root warning
/// banner some editors show) are merely constant pixels.
pub fn editor_body_band(w: &X11Window) -> Rect {
    let wr = w.rect();
    let top = if wr.h() < 120 { wr.y0 + 10 } else { wr.y0 + 44 };
    Rect::new(wr.x0 + 4, top, wr.x1 - 28, wr.y1 - 10)
}

/// Counts the sampled pixels of the document band that differ between two
/// frames (the caret's own box is skipped: its blink is not typing).
pub fn editor_ink_changed(
    before: Option<&Observation>,
    after: Option<&Observation>,
    band: Rect,
    cursor: Point,
    has_cursor: bool,
) -> i32 {
    let (Some(before), Some(after)) = (before, after) else {
        return 0;
    };
    if before.w != after.w || before.h != after.h {
        return 0;
    }
    let band = band.clamp(after.w, after.h);
    let mut changed = 0;
    let mut y = band.y0;
    while y < band.y1 {
        let mut x = band.x0;
        while x < band.x1 {
            if has_cursor && (x - cursor.x).abs() <= 18 && (y - cursor.y).abs() <= 18 {
                x += 2;
                continue;
            }
            let a = after.pix[(y * after.w + x) as usize];
            let b = before.pix[(y * before.w + x) as usize];
            if dist(a, b) > 40 {
                changed += 1;
            }
            x += 2;
        }
        y += 2;
    }
    changed
}

/// Reports whether the file on disk now has new content (or did not exist
/// before and exists now).
pub fn editor_file_saved(
    path: &str,
    before: &[u8],
    had_before: bool,
    before_mod: std::time::SystemTime,
) -> bool {
    let Ok(st) = std::fs::metadata(path) else {
        return false;
    };
    if st.is_dir() {
        return false;
    }
    if !had_before {
        return true;
    }
    if let Ok(now) = std::fs::read(path) {
        if now != before {
            return true;
        }
    }
    match st.modified() {
        Ok(m) => m > before_mod + Duration::from_millis(10),
        Err(_) => false,
    }
}

fn re_find_replace() -> &'static Regex {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)\b(?:find\s+and\s+replace|find\s*&\s*replace|search\s+and\s+replace|replace(?:\s+all)?(?:\s+occurrences?\s+of)?)\s+(?:"([^"]+)"|'([^']+)'|(\S+))\s+(?:with|by|to|->)\s+(?:"([^"]+)"|'([^']+)'|(\S+))"#)
            .expect("static regex")
    });
    &RE
}

/// Reads the search and replacement text of a find-and-replace request
/// ("find and replace draft with final", "replace all occurrences of draft
/// with final").
pub fn find_replace_request(text: &str) -> Option<(String, String)> {
    let m = re_find_replace().captures(text)?;
    let pick =
        |a: Option<regex::Match>, b: Option<regex::Match>, c: Option<regex::Match>| -> String {
            for v in [a, b, c] {
                if let Some(v) = v {
                    if !v.as_str().is_empty() {
                        return v
                            .as_str()
                            .trim_matches(['.', ',', ';', ':', '!', '?'])
                            .to_string();
                    }
                }
            }
            String::new()
        };
    let find = pick(m.get(1), m.get(2), m.get(3));
    let repl = pick(m.get(4), m.get(5), m.get(6));
    if find.is_empty() || repl.is_empty() {
        return None;
    }
    Some((find, repl))
}

/// Finds the label that reads as `want`: an exact reading first, then one
/// that contains the wanted words (a button "Replace" over a line "Replace
/// all in:").
pub fn find_label_exact(labels: &[FmLabel], want: &str) -> Option<FmLabel> {
    let w = normalize_name(want);
    if w.is_empty() {
        return None;
    }
    let mut best: Option<FmLabel> = None;
    let mut best_score = -1i32;
    for l in labels {
        let n = normalize_name(&l.text);
        if n.is_empty() {
            continue;
        }
        if n == w {
            return Some(l.clone());
        }
        if n.contains(&w) {
            let score = 100 - (n.chars().count() as i32 - w.chars().count() as i32).abs();
            if score > best_score {
                best = Some(l.clone());
                best_score = score;
            }
        }
    }
    if best_score >= 0 { best } else { None }
}

/// Finds a button among the labels of a dialog by its own words: the label
/// must be just those words (a field's caption "Replace with:" is not the
/// "Replace" button), allowing the letter reader one wrong letter per word.
pub fn find_button_label(labels: &[FmLabel], want: &str) -> Option<FmLabel> {
    let w: Vec<String> = want
        .to_lowercase()
        .split_whitespace()
        .map(|x| x.to_string())
        .collect();
    if w.is_empty() {
        return None;
    }
    let mut best: Option<FmLabel> = None;
    let mut best_score = -1i32;
    for l in labels {
        let mut ws = split_words(&l.text.trim().to_lowercase());
        if ws.len() < w.len() {
            continue;
        }
        // The label may carry the button's icon or a mnemonic in front
        // ("(2 Repl", "x Close"): the button's own words are at the end.
        if ws.len() > w.len() {
            ws = ws[ws.len() - w.len()..].to_vec();
        }
        let mut ok = true;
        let mut score = 0i32;
        for i in 0..w.len() {
            let x = normalize_name(&ws[i]);
            let y = normalize_name(&w[i]);
            if x == y {
                score += 10;
                continue;
            }
            let yl = y.chars().count() as i32;
            let xl = x.chars().count() as i32;
            let mut need = (yl - 1).max(0);
            if yl >= 6 {
                need = yl - 2;
            }
            if yl >= 3 && lcs_len(&x, &y) as i32 >= need {
                score += 5;
                continue;
            }
            // A button's label cut short at the end ("Repl" for "Replace"):
            // the first letters of the word are the word's own.
            if xl >= 4 && y.starts_with(&x) {
                score += 4;
                continue;
            }
            ok = false;
            break;
        }
        if ok && score > best_score {
            best = Some(l.clone());
            best_score = score;
        }
    }
    if best_score >= 0 { best } else { None }
}

/// The cursor of a runner's dependencies: `(point, has_cursor)`.
fn deps_cursor(r: &Runner) -> (Point, bool) {
    match &r.deps.cursor {
        Some(f) => match f() {
            Some(p) => (p, true),
            None => (Point::default(), false),
        },
        None => (Point::default(), false),
    }
}

/// Reports whether `id` names the text editor (or one of its states).
fn editorish(g: &Graph, id: &str) -> bool {
    id == "desktop.text-editor"
        || (!id.is_empty()
            && (g.is_a(id, "desktop.text-editor")
                || id == "fn.edit-text"
                || id == "editor.state"
                || id == "editor.document"
                || g.is_a(id, "editor.state")))
}

/// The steps: runs a request about the text editor the way a person works in
/// it: typing text, opening a file, saving through the editor's dialog. It
/// reports whether the request was such a step (false: the usual ways).
impl Runner {
    pub fn editor_step(&mut self, ctx: &Ctx, res: &Resolution) -> (bool, anyhow::Result<()>) {
        if self.deps.actuator.is_none() || self.deps.windows.is_none() {
            return (false, Ok(()));
        }
        let g = self.s.graph().clone();
        match res.action_id.as_str() {
            "act.open" => {
                let path = editor_open_path(res);
                if path.is_empty()
                    || (!editorish(&g, &res.concept_id) && !editorish(&g, &res.act_on))
                {
                    return (false, Ok(()));
                }
                (true, self.editor_open_file(ctx, res, &path))
            }
            "act.find" | "act.search" | "act.replace" | "text.search" => {
                // "find and replace draft with final": the editor's own Find
                // and Replace dialog (Ctrl+R, Ctrl+H on older versions).
                let request = self.deps.request.clone();
                if let Some((find, repl)) = find_replace_request(&request) {
                    match self.editor_window(ctx) {
                        None => {
                            if res.concept_id == "text.search"
                                || res.action_id == "text.search"
                                || editorish(&g, &res.concept_id)
                                || editorish(&g, &res.act_on)
                            {
                                let msg =
                                    "no text editor window is on screen to find and replace in";
                                return (true, Err(self.fail(ctx, msg)));
                            }
                            return (false, Ok(()));
                        }
                        Some(w) => {
                            return (true, self.editor_find_replace(ctx, res, &w, &find, &repl));
                        }
                    }
                }
                (false, Ok(()))
            }
            "act.type" => {
                let text = res
                    .params
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if text.is_empty() {
                    return (false, Ok(()));
                }
                let typed = res
                    .params
                    .get("typed")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let explicit = editorish(&g, &res.concept_id) || editorish(&g, &res.act_on);
                if !explicit && !typed {
                    return (false, Ok(()));
                }
                match self.editor_window(ctx) {
                    None => {
                        if explicit {
                            let msg = "no text editor window is on screen to type in";
                            return (true, Err(self.fail(ctx, msg)));
                        }
                        return (false, Ok(()));
                    }
                    Some(w) => {
                        if !explicit && !w.active {
                            // Text with no editor named goes to the window
                            // with the keyboard focus: only when the editor
                            // has it.
                            return (false, Ok(()));
                        }
                        return (true, self.editor_type_on(ctx, res, &w, &text));
                    }
                }
            }
            "act.save" | "act.save-as" => {
                let wt = res
                    .params
                    .get("writeText")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if wt {
                    return (true, self.editor_write_text_file(ctx, res));
                }
                if !editorish(&g, &res.concept_id) && !editorish(&g, &res.act_on) {
                    return (false, Ok(()));
                }
                (true, self.editor_save(ctx, res))
            }
            "act.key" => {
                let key = res.params.get("key").and_then(|v| v.as_str()).unwrap_or("");
                if key == "ctrl+end" && editorish(&g, &res.concept_id) {
                    return (true, self.editor_caret_end(ctx, res));
                }
                (false, Ok(()))
            }
            _ => (false, Ok(())),
        }
    }

    /// Runs a script file in the terminal ("run /root/hello.sh"): the command
    /// is typed at the terminal's prompt (a terminal is opened when none is
    /// there) and its exit status read back; when no terminal can be had the
    /// script runs on the host.
    pub fn script_step(&mut self, ctx: &Ctx, res: &Resolution) -> (bool, anyhow::Result<()>) {
        if self.deps.actuator.is_none() || res.action_id != "act.run" {
            return (false, Ok(()));
        }
        let raw = res
            .params
            .get("script")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if raw.is_empty() {
            return (false, Ok(()));
        }
        let abs = clean_go_path(&expand_path(&raw));
        match std::fs::metadata(&abs) {
            Ok(st) if !st.is_dir() => {}
            _ => {
                let msg = format!("{abs} is not a file: nothing to run");
                return (true, Err(self.fail(ctx, &msg)));
            }
        }
        let cmd = script_run_command(&abs);
        let base = go_base_name(&abs);
        self.subtask(3, &format!("run {base}"), true, None);
        self.event(
            "act",
            "desktop.terminal",
            "",
            &format!("run {abs} in the terminal: {cmd}"),
        );
        let (ran, rerr) = self.run_visible(ctx, &cmd, &format!("running {base}"), None);
        if !ran {
            let herr = match self.deps.actuator.clone() {
                Some(act) => act.run_sync(ctx, &cmd),
                None => Err(anyhow::anyhow!("nothing to run with")),
            };
            if let Err(herr) = herr {
                let msg = format!("running {abs} failed: {herr}");
                return (true, Err(self.fail(ctx, &msg)));
            }
            let msg = format!(
                "ran {abs} (no terminal could be opened: it ran on the computer and exited 0)"
            );
            return (true, self.finish(STATUS_COMPLETED, &msg));
        }
        if let Err(e) = rerr {
            let msg = e.to_string();
            return (true, Err(self.fail(ctx, &msg)));
        }
        let msg = format!("ran {abs} in the terminal: the command exited 0");
        (true, self.finish(STATUS_COMPLETED, &msg))
    }

    /// Lists the text editor's visible windows on the current desktop
    /// (dialogs excluded).
    /// The editor windows on screen (the windows whose program is a text
    /// editor, per the graph). Also used by the saved/unsaved answer.
    pub fn editor_windows_in(&self, obs: &Observation) -> Vec<X11Window> {
        let (cur_desktop, _) = x11_desktops(obs);
        let mut out = Vec::new();
        for w in self.x11_program_windows(obs, "desktop.text-editor") {
            if w.minimized || w.width <= 80 || w.height <= 60 || editor_is_dialog(&w) {
                continue;
            }
            if cur_desktop >= 0 && w.desktop >= 0 && w.desktop != cur_desktop {
                continue;
            }
            out.push(w);
        }
        out
    }

    /// The text editor's window on screen: the active one when there is one,
    /// else the topmost.
    fn editor_window(&mut self, ctx: &Ctx) -> Option<X11Window> {
        let obs = self.observe(ctx, false)?;
        let mut ws = self.editor_windows_in(&obs);
        if ws.is_empty() {
            return None;
        }
        ws.sort_by(|a, b| {
            if a.active != b.active {
                b.active.cmp(&a.active)
            } else {
                tag_rank(b.stack_rank).cmp(&tag_rank(a.stack_rank))
            }
        });
        Some(ws.remove(0))
    }

    /// Reports whether the window has the keyboard focus: the window
    /// manager's active window lies on it. A snapshot with no active window
    /// at all (no focus information) cannot tell and returns true.
    fn editor_active(&mut self, ctx: &Ctx, w: &X11Window) -> bool {
        let Some(obs) = self.observe(ctx, false) else {
            return true;
        };
        let mut any_active = false;
        let (cx, cy) = w.rect().center();
        for o in x11_windows_of(&obs) {
            if !o.active {
                continue;
            }
            any_active = true;
            // The window manager names the active window by its id: several
            // windows can share one rectangle (two maximized windows), so the
            // rectangle alone would take the covering window for the editor.
            if w.id != 0 && o.id != 0 {
                if o.id == w.id {
                    return true;
                }
                continue;
            }
            let or = o.rect();
            if or.contains_point(cx, cy) || or.iou(&w.rect()) >= 0.5 {
                return true;
            }
        }
        !any_active
    }

    /// Brings the editor window to the front when another window covers it or
    /// it lacks the keyboard focus.
    fn raise_editor(&mut self, ctx: &Ctx, w: &X11Window) -> X11Window {
        if self.deps.actuator.is_none() || w.id == 0 {
            return w.clone();
        }
        if self.editor_active(ctx, w) {
            return w.clone();
        }
        self.event(
            "act",
            "desktop.text-editor",
            "",
            &format!(
                "bring the text editor to the front: {:?} (window {})",
                w.title, w.id
            ),
        );
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.run_sync(
                ctx,
                &format!(
                    "wmctrl -i -a 0x{:x} 2>/dev/null || xdotool windowactivate {}",
                    w.id, w.id
                ),
            );
        }
        sleep_ctx(ctx, Duration::from_millis(250));
        if let Some(cur) = self.editor_window_by_id(ctx, w.id) {
            return cur;
        }
        w.clone()
    }

    /// The editor window with the given window-manager id.
    fn editor_window_by_id(&mut self, ctx: &Ctx, id: u32) -> Option<X11Window> {
        if id == 0 {
            return None;
        }
        let obs = self.observe(ctx, false)?;
        self.editor_windows_in(&obs)
            .into_iter()
            .find(|w| w.id == id)
    }

    /// Brings the editor's window to the front and gives it the keyboard
    /// focus (a click on its title bar) so keys reach its document.
    fn focus_editor(&mut self, ctx: &Ctx, w: &X11Window) -> bool {
        if self.deps.actuator.is_none() {
            return false;
        }
        let w = self.raise_editor(ctx, w);
        if !self.editor_active(ctx, &w) {
            // A click on the header (away from the window buttons) focuses it.
            let fx = w.x + 30.max(w.width / 3);
            let fy = w.y + 12.min(6.max(w.height / 12));
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.click(ctx, fx, fy);
            }
            sleep_ctx(ctx, Duration::from_millis(200));
        }
        self.editor_active(ctx, &w)
    }

    /// Finds the editor window whose title names the file (the path, or its
    /// base name).
    fn editor_window_showing(&mut self, ctx: &Ctx, abs: &str) -> Option<X11Window> {
        let obs = self.observe(ctx, false)?;
        let base = go_base_name(abs);
        for w in self.editor_windows_in(&obs) {
            if w.title.contains(abs) || w.title.contains(&base) {
                return Some(w);
            }
        }
        None
    }

    /// The editor's command with the file to open: the first installed
    /// editor command the graph knows ("mousepad '/root/a.txt'").
    fn editor_command_for(&mut self, path: &str) -> String {
        let res = Resolution {
            concept_id: "desktop.text-editor".to_string(),
            concept_name: "text editor".to_string(),
            act_on: "desktop.text-editor".to_string(),
            action_id: "act.open".to_string(),
            ..Resolution::default()
        };
        let plan = Plan {
            command: true,
            ..Plan::default()
        };
        for c in self.commands_for(&res, &plan) {
            if c.contains('{') {
                continue;
            }
            if command_works_cached(&command_binary(&c)) {
                return format!("{} {}", c.trim(), shell_quote(path));
            }
        }
        String::new()
    }

    /// The editor's dialogs already on screen.
    fn editor_dialog_ids(&mut self, ctx: &Ctx) -> HashSet<u32> {
        let mut ids = HashSet::new();
        let Some(obs) = self.observe(ctx, false) else {
            return ids;
        };
        for w in x11_windows_of(&obs) {
            if w.app() && editor_is_dialog(&w) {
                ids.insert(w.id);
            }
        }
        ids
    }

    /// Waits for a dialog of the editor that was not there before.
    fn editor_wait_dialog(
        &mut self,
        ctx: &Ctx,
        before: &HashSet<u32>,
        timeout: Duration,
    ) -> Option<X11Window> {
        let deadline = scaled_deadline(timeout);
        while Utc::now() < deadline && !ctx.is_done() {
            sleep_ctx(ctx, Duration::from_millis(150));
            let Some(obs) = self.observe(ctx, false) else {
                continue;
            };
            for w in x11_windows_of(&obs) {
                if !w.app() || w.minimized || before.contains(&w.id) || !editor_is_dialog(&w) {
                    continue;
                }
                return Some(w);
            }
        }
        None
    }

    /// Waits (a few seconds) until the dialog's labels can be read: the
    /// window manager lists a dialog before it has finished drawing, and the
    /// reading of a frame taken too early is empty (or the clicks and keys
    /// sent then fall on a window that is not listening yet).
    fn wait_dialog_labels(
        &mut self,
        ctx: &Ctx,
        dlg: &X11Window,
        timeout: Duration,
    ) -> Vec<FmLabel> {
        let deadline = scaled_deadline(timeout);
        while Utc::now() < deadline && !ctx.is_done() {
            if let Some(obs) = self.observe(ctx, true) {
                let ls = self.text_labels_in(&obs, dlg.rect());
                if !ls.is_empty() {
                    sleep_ctx(ctx, Duration::from_millis(150));
                    return ls;
                }
            }
            sleep_ctx(ctx, Duration::from_millis(250));
        }
        Vec::new()
    }

    /// Reports whether the dialog window is still on screen.
    fn editor_dialog_open(&mut self, ctx: &Ctx, id: u32) -> bool {
        if id == 0 {
            return false;
        }
        let Some(obs) = self.observe(ctx, false) else {
            return false;
        };
        x11_windows_of(&obs)
            .iter()
            .any(|w| w.id == id && !w.minimized)
    }

    /// Opens a file in the text editor the way a person does: the editor is
    /// started with the file's path (an editor that is already open shows the
    /// file in another tab), and the window's title is waited for to name the
    /// file — the proof the file is the one shown.
    fn editor_open_file(&mut self, ctx: &Ctx, _res: &Resolution, path: &str) -> anyhow::Result<()> {
        let abs = clean_go_path(&expand_path(path));
        match std::fs::metadata(&abs) {
            Ok(st) if !st.is_dir() => {}
            _ => {
                let msg = format!("{abs} is not a file: nothing to open in the text editor");
                return Err(self.fail(ctx, &msg));
            }
        }
        let base = go_base_name(&abs);
        if let Some(w) = self.editor_window_showing(ctx, &abs) {
            self.raise_editor(ctx, &w);
            self.event(
                "judge",
                "desktop.text-editor",
                "x11.windows",
                &format!("the text editor already shows {base} ({:?})", w.title),
            );
            let msg = format!(
                "the file {abs} is already open in the text editor ({:?})",
                w.title
            );
            return self.finish(STATUS_COMPLETED, &msg);
        }
        let cmd = self.editor_command_for(&abs);
        if cmd.is_empty() {
            return Err(self.fail(ctx, "no text editor is installed on this computer"));
        }
        self.subtask(3, &format!("open {base} in the text editor"), true, None);
        self.event(
            "act",
            "desktop.text-editor",
            "",
            &format!("open {abs} in the text editor: {cmd}"),
        );
        let run_err = match self.deps.actuator.clone() {
            Some(act) => act.run(ctx, &cmd).err(),
            None => Some(anyhow::anyhow!("nothing to run with")),
        };
        if let Some(e) = run_err {
            let msg = format!("could not start the text editor for {abs}: {e}");
            return Err(self.fail(ctx, &msg));
        }
        let deadline = scaled_deadline(Duration::from_secs(12));
        while Utc::now() < deadline && !ctx.is_done() {
            sleep_ctx(ctx, Duration::from_millis(250));
            let Some(w) = self.editor_window_showing(ctx, &abs) else {
                // A crashed previous session leaves the editor asking whether
                // to restore its old data ("It seems that the previous
                // session did not end normally"): that stale data is not
                // what was asked to open — No, and the editor goes on to
                // open the file.
                self.dismiss_editor_crash_dialog(ctx);
                continue;
            };
            self.raise_editor(ctx, &w);
            sleep_ctx(ctx, Duration::from_millis(150));
            let note = "";
            self.event(
                "met",
                "editor.document",
                "x11.windows",
                &format!("the text editor window shows {base}: {:?}{note}", w.title),
            );
            self.s.memory().set_fact(
                "last.file",
                "file",
                Value::String(abs.clone()),
                0.95,
                "action",
                Duration::from_secs(30 * 60),
            );
            let msg = format!(
                "opened {abs} in the text editor: the window {:?} shows it{note}",
                w.title
            );
            return self.finish(STATUS_COMPLETED, &msg);
        }
        if ctx.is_done() {
            return Err(self.cancel(ctx));
        }
        let msg = format!(
            "the text editor did not open {abs}: no window title named it within the time given"
        );
        Err(self.fail(ctx, &msg))
    }

    /// Types text into the editor's window: the window is focused, the caret
    /// placed (at the end for "go to the end and add a new line", else at the
    /// start of the document), and every line typed with Enter between lines.
    /// It is confirmed from the pixels of the document: the text area changed
    /// (the caret's blink does not count).
    fn editor_type_on(
        &mut self,
        ctx: &Ctx,
        res: &Resolution,
        w: &X11Window,
        text: &str,
    ) -> anyhow::Result<()> {
        let lines: Vec<&str> = text.split('\n').collect();
        let at_end = res
            .params
            .get("at")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let newline = res
            .params
            .get("newline")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        self.subtask(
            3,
            &format!("type {} line(s) in the text editor", lines.len()),
            true,
            None,
        );
        if !self.focus_editor(ctx, w) {
            return Err(self.fail(
                ctx,
                "the text editor window could not be given the keyboard focus",
            ));
        }
        // The frame the typing is compared against is taken once the editor
        // is in front: its being raised is not the text appearing.
        sleep_ctx(ctx, Duration::from_millis(120));
        let before = self.observe(ctx, false);
        // The caret goes where the text is to be written: "write this text"
        // is the document's text (what was there is replaced), "add a new
        // line" is at the end, anything else is typed at the caret at the
        // start.
        let replace = res
            .params
            .get("replace")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let ctrl = vec!["ctrl".to_string()];
        if let Some(act) = self.deps.actuator.clone() {
            if replace {
                let _ = act.tap_key(ctx, "a", Some(&ctrl));
            } else if at_end == "end" || newline {
                let _ = act.tap_key(ctx, "end", Some(&ctrl));
            } else {
                let _ = act.tap_key(ctx, "home", Some(&ctrl));
            }
        }
        sleep_ctx(ctx, Duration::from_millis(120));
        if newline && !self.editor_ends_with_newline(w) {
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "enter", None);
            }
            sleep_ctx(ctx, Duration::from_millis(120));
        }
        self.event(
            "act",
            "desktop.text-editor",
            "",
            &format!(
                "type {} line(s) into {:?}: {:?}",
                lines.len(),
                w.title,
                clip_text(&text.replace('\n', "\\n"), 80)
            ),
        );
        for (i, line) in lines.iter().enumerate() {
            if !line.is_empty() {
                let typed = match self.deps.actuator.clone() {
                    Some(act) => act.type_text(ctx, line),
                    None => Err(anyhow::anyhow!("nothing to type with")),
                };
                if let Err(e) = typed {
                    let msg = format!("could not type the text into the text editor: {e}");
                    return Err(self.fail(ctx, &msg));
                }
            }
            if i + 1 < lines.len() {
                sleep_ctx(ctx, Duration::from_millis(80));
                let enter = match self.deps.actuator.clone() {
                    Some(act) => act.tap_key(ctx, "enter", None),
                    None => Err(anyhow::anyhow!("nothing to type with")),
                };
                if let Err(e) = enter {
                    let msg = format!("could not press Enter between lines: {e}");
                    return Err(self.fail(ctx, &msg));
                }
                sleep_ctx(ctx, Duration::from_millis(80));
            }
        }
        sleep_ctx(ctx, Duration::from_millis(250));
        let after = self.observe(ctx, false);
        let (cur, has_cursor) = deps_cursor(self);
        let changed = editor_ink_changed(
            before.as_deref(),
            after.as_deref(),
            editor_body_band(w),
            cur,
            has_cursor,
        );
        if changed < 30 {
            let clipped = clip_text(&text.replace('\n', "\\n"), 60);
            let msg = format!(
                "the text did not appear in the text editor: the document area changed by only {changed} samples after typing {clipped:?}"
            );
            return Err(self.fail(ctx, &msg));
        }
        let note = format!("the document area changed ({changed} samples)");
        self.event("met", "editor.document", "", &note);
        let p = editor_title_path(&w.title);
        if !p.is_empty() {
            self.s.memory().set_fact(
                "last.edited",
                "file",
                Value::String(p.clone()),
                0.95,
                "action",
                Duration::from_secs(30 * 60),
            );
            self.s.memory().set_fact(
                "last.file",
                "file",
                Value::String(p),
                0.95,
                "action",
                Duration::from_secs(30 * 60),
            );
        }
        let msg = format!("typed {} line(s) into the text editor: {note}", lines.len());
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Reports whether the document in the editor already sits at the start
    /// of an empty line at its end — the file the editor shows is unmodified
    /// and ends with a newline — so "add a new line" only has to type the
    /// text instead of opening yet another empty line.
    fn editor_ends_with_newline(&mut self, w: &X11Window) -> bool {
        if editor_title_modified(&w.title) {
            return false;
        }
        let path = editor_title_path(&w.title);
        if path.is_empty() {
            return false;
        }
        match std::fs::read(&path) {
            Ok(data) if !data.is_empty() => data[data.len() - 1] == b'\n',
            _ => false,
        }
    }

    /// Puts the caret at the end of the editor's document ("go to the end"):
    /// the window gets the focus and Ctrl+End goes there.
    fn editor_caret_end(&mut self, ctx: &Ctx, _res: &Resolution) -> anyhow::Result<()> {
        let Some(w) = self.editor_window(ctx) else {
            return Err(self.fail(
                ctx,
                "no text editor window is on screen to go to the end of",
            ));
        };
        self.subtask(3, "go to the end of the text in the editor", true, None);
        if !self.focus_editor(ctx, &w) {
            return Err(self.fail(
                ctx,
                "the text editor window could not be given the keyboard focus",
            ));
        }
        let ctrl = vec!["ctrl".to_string()];
        let tap = match self.deps.actuator.clone() {
            Some(act) => act.tap_key(ctx, "end", Some(&ctrl)),
            None => Err(anyhow::anyhow!("nothing to type with")),
        };
        if let Err(e) = tap {
            let msg = format!("could not move the caret to the end: {e}");
            return Err(self.fail(ctx, &msg));
        }
        sleep_ctx(ctx, Duration::from_millis(150));
        self.event(
            "act",
            "desktop.text-editor",
            "",
            &format!(
                "caret to the end of the document in {:?} (Ctrl+End)",
                w.title
            ),
        );
        let msg = format!(
            "the caret is at the end of the text in the text editor ({:?})",
            w.title
        );
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Writes a text into a file ("write the text hello world into
    /// /root/hello.txt"): the file is written and read back to confirm it
    /// holds the text.
    fn editor_write_text_file(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let path = res
            .params
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let body = res
            .params
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let abs = clean_go_path(&expand_path(path));
        if let Ok(st) = std::fs::metadata(&abs) {
            if st.is_dir() {
                let msg = format!("{abs} is a folder: a text cannot be written into it");
                return Err(self.fail(ctx, &msg));
            }
        }
        self.subtask(3, &format!("write the text into {abs}"), true, None);
        if let Some(parent) = std::path::Path::new(&abs).parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                let msg = format!("could not make the folder for {abs}: {e}");
                return Err(self.fail(ctx, &msg));
            }
        }
        self.event(
            "act",
            "file",
            "",
            &format!("write {:?} into {abs}", clip_text(body, 60)),
        );
        if let Err(e) = std::fs::write(&abs, format!("{body}\n")) {
            let msg = format!("could not write {abs}: {e}");
            return Err(self.fail(ctx, &msg));
        }
        let holds = std::fs::read_to_string(&abs)
            .map(|got| got.contains(body.trim()))
            .unwrap_or(false);
        if !holds {
            let msg = format!("{abs} was written but does not hold the text");
            return Err(self.fail(ctx, &msg));
        }
        self.s.memory().set_fact(
            "last.file",
            "file",
            Value::String(abs.clone()),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        let msg = format!(
            "wrote the text {:?} into {abs}: the file holds it",
            clip_text(body, 60)
        );
        self.finish(STATUS_COMPLETED, &msg)
    }

    /// Saves the editor's document: Ctrl+S in place when the document already
    /// has the file's path, else Ctrl+Shift+S opens the Save As dialog, the
    /// path is typed into its Name field and Enter confirms. What is saved is
    /// checked on disk: the file is there and holds the new content.
    fn editor_save(&mut self, ctx: &Ctx, res: &Resolution) -> anyhow::Result<()> {
        let Some(w) = self.editor_window(ctx) else {
            return Err(self.fail(ctx, "no text editor window is on screen to save the file"));
        };
        let shown = editor_title_path(&w.title);
        let mut want = String::new();
        let to = res.params.get("to").and_then(|v| v.as_str()).unwrap_or("");
        let p = res
            .params
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !to.is_empty() {
            want = clean_go_path(&expand_path(to));
        } else if !p.is_empty() {
            want = clean_go_path(&expand_path(p));
        }
        if want.is_empty() {
            want = shown.clone();
        }
        if want.is_empty() {
            let msg = format!(
                "the text editor shows no file ({:?}) and no path was named to save it as",
                w.title
            );
            return Err(self.fail(ctx, &msg));
        }
        if let Ok(st) = std::fs::metadata(&want) {
            if st.is_dir() {
                let msg = format!("{want} is a folder, not a file: nothing to save there");
                return Err(self.fail(ctx, &msg));
            }
        }
        let (before_bytes, had_before) = match std::fs::read(&want) {
            Ok(b) => (b, true),
            Err(_) => (Vec::new(), false),
        };
        let before_mod = std::fs::metadata(&want)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        let save_as = shown != want;
        if !self.focus_editor(ctx, &w) {
            return Err(self.fail(
                ctx,
                "the text editor window could not be given the keyboard focus",
            ));
        }
        self.subtask(3, &format!("save the file as {want}"), true, None);
        let dlg: Option<X11Window> = if save_as {
            self.event(
                "act",
                "desktop.text-editor",
                "",
                &format!("save the document as {want}: Ctrl+Shift+S opens the Save As dialog"),
            );
            let before = self.editor_dialog_ids(ctx);
            let ctrl_shift = vec!["ctrl".to_string(), "shift".to_string()];
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "s", Some(&ctrl_shift));
            }
            let mut dlg = self.editor_wait_dialog(ctx, &before, Duration::from_millis(2500));
            if dlg.is_none() {
                // Some editors open the save dialog from Ctrl+S on an untitled
                // document.
                let ctrl = vec!["ctrl".to_string()];
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.tap_key(ctx, "s", Some(&ctrl));
                }
                dlg = self.editor_wait_dialog(ctx, &before, Duration::from_millis(2500));
            }
            if dlg.is_none() {
                return Err(self.fail(ctx, "the Save As dialog did not open in the text editor"));
            }
            dlg
        } else {
            self.event(
                "act",
                "desktop.text-editor",
                "",
                &format!("save the document to {want}: Ctrl+S"),
            );
            let before = self.editor_dialog_ids(ctx);
            let ctrl = vec!["ctrl".to_string()];
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "s", Some(&ctrl));
            }
            sleep_ctx(ctx, Duration::from_millis(400));
            self.editor_wait_dialog(ctx, &before, Duration::from_millis(1200))
        };
        if let Some(dlg) = dlg {
            self.event_nums(
                "met",
                "editor.save-dialog",
                "x11.windows",
                &format!(
                    "the Save As dialog is open: {:?} ({})",
                    dlg.title, dlg.class
                ),
                &[0, 2500, 0],
            );
            self.wait_dialog_labels(ctx, &dlg, Duration::from_secs(4));
            // The Name field is emptied key by key and the full path typed
            // into it: Ctrl+A does not always select the existing name in the
            // file chooser's entry, and the path typed after it made a folder
            // name ("agenda.txt/root/office/archive/agenda-final.txt"). Up to
            // two tries: a chooser error dialog is dismissed with Enter first.
            let (mut ok, mut closed) = (false, false);
            let mut attempt = 0;
            while attempt < 2 && !ok && !ctx.is_done() {
                if attempt > 0 {
                    // dismiss an error dialog of the chooser ("The folder
                    // contents could not be displayed"), whose OK is its
                    // default button
                    if let Some(act) = self.deps.actuator.clone() {
                        let _ = act.tap_key(ctx, "enter", None);
                    }
                    sleep_ctx(ctx, Duration::from_millis(500));
                }
                sleep_ctx(ctx, Duration::from_millis(300));
                // Click into the dialog's Name field (the entry along its
                // top): the field is the dialog's own and it has to have the
                // keyboard focus before anything is typed.
                let dr = dlg.rect();
                if dr.w() > 200 && dr.h() > 100 {
                    if let Some(act) = self.deps.actuator.clone() {
                        let _ = act.click(ctx, dr.x0 + dr.w() / 2, dr.y0 + 50);
                    }
                    sleep_ctx(ctx, Duration::from_millis(250));
                }
                if let Some(act) = self.deps.actuator.clone() {
                    for _ in 0..48 {
                        let _ = act.tap_key(ctx, "backspace", None);
                        std::thread::sleep(Duration::from_millis(8));
                    }
                }
                sleep_ctx(ctx, Duration::from_millis(120));
                let typed = match self.deps.actuator.clone() {
                    Some(act) => act.type_text(ctx, &want),
                    None => Err(anyhow::anyhow!("nothing to type with")),
                };
                if let Err(e) = typed {
                    let msg = format!("could not type the path {want} into the Save dialog: {e}");
                    return Err(self.fail(ctx, &msg));
                }
                sleep_ctx(ctx, Duration::from_millis(250));
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.tap_key(ctx, "enter", None);
                }
                // The dialog closes and the file appears on disk.
                let deadline = scaled_deadline(Duration::from_secs(6));
                let mut entered = Utc::now();
                while Utc::now() < deadline && !ctx.is_done() {
                    closed = !self.editor_dialog_open(ctx, dlg.id);
                    if closed && editor_file_saved(&want, &before_bytes, had_before, before_mod) {
                        ok = true;
                        break;
                    }
                    if !closed && (Utc::now() - entered).num_milliseconds() > 2000 {
                        entered = Utc::now();
                        if let Some(act) = self.deps.actuator.clone() {
                            let _ = act.tap_key(ctx, "enter", None); // the dialog was still waiting
                        }
                    }
                    sleep_ctx(ctx, Duration::from_millis(200));
                }
                if !ok && closed {
                    break; // closed without writing the file: another try would not help
                }
                attempt += 1;
            }
            if !ok {
                if !closed {
                    let msg = format!("the Save As dialog stayed open: {want} was not saved");
                    return Err(self.fail(ctx, &msg));
                }
                let msg = format!(
                    "the Save dialog closed but {want} is not on disk with the document's content"
                );
                return Err(self.fail(ctx, &msg));
            }
        } else {
            // Saved in place (Ctrl+S): wait for the file to be written.
            let deadline = scaled_deadline(Duration::from_secs(6));
            let mut ok = false;
            while Utc::now() < deadline && !ctx.is_done() {
                if editor_file_saved(&want, &before_bytes, had_before, before_mod) {
                    ok = true;
                    break;
                }
                if let Some(cur) = self.editor_window_by_id(ctx, w.id) {
                    if !editor_title_modified(&cur.title) && shown == want && had_before {
                        // Nothing was changed in the document: it is already
                        // saved as it is.
                        if let Ok(cur_bytes) = std::fs::read(&want) {
                            if cur_bytes == before_bytes {
                                ok = true;
                                break;
                            }
                        }
                    }
                }
                sleep_ctx(ctx, Duration::from_millis(200));
            }
            if !ok {
                let msg = format!(
                    "saved {want} with Ctrl+S but the file was not written (still the old content)"
                );
                return Err(self.fail(ctx, &msg));
            }
        }
        let n = std::fs::read(&want).map(|d| d.len()).unwrap_or(0);
        self.s.memory().set_fact(
            "last.saved",
            "file",
            Value::String(want.clone()),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        self.s.memory().set_fact(
            "last.file",
            "file",
            Value::String(want.clone()),
            0.95,
            "action",
            Duration::from_secs(30 * 60),
        );
        let mut cur = String::new();
        if let Some(cw) = self.editor_window_by_id(ctx, w.id) {
            cur = cw.title.clone();
        }
        let mut note = format!("saved the file as {want}: it is on disk ({n} bytes)");
        if !cur.is_empty() {
            note += &format!(" and the editor's title is {cur:?}");
        }
        self.event("met", "editor.document", "", &note);
        self.finish(STATUS_COMPLETED, &note)
    }

    /// Does "find and replace X with Y" in the text editor's own Find and
    /// Replace dialog: the dialog is opened (Ctrl+R, Ctrl+H on older
    /// editors), the search text and the replacement are typed into its
    /// fields and Replace is clicked once for each occurrence in the document
    /// (the document on disk is what the count is read from). What proves it
    /// is the document area of the editor changing.
    fn editor_find_replace(
        &mut self,
        ctx: &Ctx,
        _res: &Resolution,
        w: &X11Window,
        find: &str,
        repl: &str,
    ) -> anyhow::Result<()> {
        let w = self.raise_editor(ctx, w);
        if !self.focus_editor(ctx, &w) {
            return Err(self.fail(
                ctx,
                "the text editor window could not be given the keyboard focus",
            ));
        }
        let path = editor_title_path(&w.title);
        let mut occurrences = 0usize;
        if !path.is_empty() {
            if let Ok(data) = std::fs::read_to_string(&path) {
                occurrences = data.matches(find).count();
            }
        }
        self.subtask(
            3,
            &format!("replace {find:?} with {repl:?} in the text editor"),
            true,
            None,
        );
        let before_frame = self.observe(ctx, false);
        self.event(
            "act",
            "desktop.text-editor",
            "",
            &format!(
                "open the Find and Replace dialog in {:?} (Ctrl+R) for {find:?} → {repl:?}",
                w.title
            ),
        );
        let before = self.editor_dialog_ids(ctx);
        let ctrl = vec!["ctrl".to_string()];
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "r", Some(&ctrl));
        }
        let mut dlg = self.editor_wait_dialog(ctx, &before, Duration::from_millis(2500));
        if dlg.is_none() {
            // Older editors bind Find and Replace to Ctrl+H.
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "h", Some(&ctrl));
            }
            dlg = self.editor_wait_dialog(ctx, &before, Duration::from_millis(1500));
        }
        let Some(dlg) = dlg else {
            return Err(self.fail(
                ctx,
                "the Find and Replace dialog did not open in the text editor",
            ));
        };
        self.event_nums(
            "met",
            "editor.find-dialog",
            "x11.windows",
            &format!(
                "the Find and Replace dialog is open: {:?} ({})",
                dlg.title, dlg.class
            ),
            &[0, 2500, 0],
        );
        let labels = self.wait_dialog_labels(ctx, &dlg, Duration::from_secs(4));
        if labels.is_empty() {
            // Nothing in the dialog could be read to click the fields safely:
            // close it rather than typing blind into the document.
            if self.editor_dialog_open(ctx, dlg.id) {
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.tap_key(ctx, "esc", None);
                }
                sleep_ctx(ctx, Duration::from_millis(250));
            }
            return Err(self.fail(
                ctx,
                "the Find and Replace dialog opened but its fields could not be read (empty frame)",
            ));
        }
        // The two fields are clicked in by their captions ("Search for" /
        // "Replace with:") — Tab from the search entry lands on its drop-down
        // arrow, not in the replacement field, and the text typed there is
        // lost.
        let click_field = |r: &mut Runner, ctx: &Ctx, caption: &str| -> bool {
            for l in &labels {
                if label_names_text(&l.text, caption) {
                    let mut fx = l.rect.x1 + 60;
                    let fy = (l.rect.y0 + l.rect.y1) / 2;
                    if l.rect.x1 + 60 > dlg.rect().x1 - 20 {
                        fx = l.rect.x1 + 30;
                    }
                    if let Some(act) = r.deps.actuator.clone() {
                        let _ = act.click(ctx, fx, fy);
                    }
                    sleep_ctx(ctx, Duration::from_millis(180));
                    return true;
                }
            }
            false
        };
        let ctrl_a = vec!["ctrl".to_string()];
        // The "Search for" field has the keyboard focus when the dialog opens.
        if !click_field(self, ctx, "search for") {
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "a", Some(&ctrl_a));
            }
            sleep_ctx(ctx, Duration::from_millis(90));
        }
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "a", Some(&ctrl_a));
        }
        sleep_ctx(ctx, Duration::from_millis(90));
        let typed = match self.deps.actuator.clone() {
            Some(act) => act.type_text(ctx, find),
            None => Err(anyhow::anyhow!("nothing to type with")),
        };
        if let Err(e) = typed {
            let msg = format!("could not type the search text {find:?} into the dialog: {e}");
            return Err(self.fail(ctx, &msg));
        }
        sleep_ctx(ctx, Duration::from_millis(140));
        if !click_field(self, ctx, "replace with") {
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "tab", None);
            }
            sleep_ctx(ctx, Duration::from_millis(140));
        }
        if let Some(act) = self.deps.actuator.clone() {
            let _ = act.tap_key(ctx, "a", Some(&ctrl_a));
        }
        sleep_ctx(ctx, Duration::from_millis(90));
        let typed = match self.deps.actuator.clone() {
            Some(act) => act.type_text(ctx, repl),
            None => Err(anyhow::anyhow!("nothing to type with")),
        };
        if let Err(e) = typed {
            let msg = format!("could not type the replacement text {repl:?} into the dialog: {e}");
            return Err(self.fail(ctx, &msg));
        }
        sleep_ctx(ctx, Duration::from_millis(180));
        // The dialog's Replace button: once for each occurrence in the
        // document (a person clicks Replace until no match is left).
        let obs = self.observe(ctx, true);
        let labels = match &obs {
            Some(o) => self.text_labels_in(o, dlg.rect()),
            None => Vec::new(),
        };
        let seen: Vec<String> = labels.iter().map(|l| l.text.trim().to_string()).collect();
        self.event(
            "explore",
            "editor.find-dialog",
            "pixel.letters",
            &format!("the dialog's labels read: {}", seen.join(" | ")),
        );
        let btn = find_button_label(&labels, "replace all")
            .or_else(|| find_button_label(&labels, "replace"));
        match btn {
            None => {
                // A dialog without a readable button: its default action is
                // Enter.
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.tap_key(ctx, "enter", None);
                }
                sleep_ctx(ctx, Duration::from_millis(300));
            }
            Some(btn) => {
                let (cx, cy) = btn.rect.center();
                let clicks = if occurrences == 0 { 1 } else { occurrences };
                for i in 0..clicks {
                    self.event(
                        "act",
                        "editor.find-dialog",
                        "",
                        &format!(
                            "click {:?} at ({cx},{cy}) ({} of {clicks})",
                            btn.text.trim(),
                            i + 1
                        ),
                    );
                    if let Some(act) = self.deps.actuator.clone() {
                        let _ = act.click(ctx, cx, cy);
                    }
                    sleep_ctx(ctx, Duration::from_millis(350));
                }
            }
        }
        // Close the dialog: the editor is left ready for the next step
        // ("save").
        if self.editor_dialog_open(ctx, dlg.id) {
            let obs = self.observe(ctx, true);
            let labels = match &obs {
                Some(o) => self.text_labels_in(o, dlg.rect()),
                None => Vec::new(),
            };
            if let Some(close_btn) = find_button_label(&labels, "close") {
                let (ccx, ccy) = close_btn.rect.center();
                self.event(
                    "act",
                    "editor.find-dialog",
                    "",
                    &format!(
                        "close the dialog: click {:?} at ({ccx},{ccy})",
                        close_btn.text.trim()
                    ),
                );
                if let Some(act) = self.deps.actuator.clone() {
                    let _ = act.click(ctx, ccx, ccy);
                }
                sleep_ctx(ctx, Duration::from_millis(300));
            }
        }
        let mut i = 0;
        while i < 3 && self.editor_dialog_open(ctx, dlg.id) {
            // Escape closes the dialog (its Close button may read badly).
            self.event("act", "editor.find-dialog", "", "close the dialog: Escape");
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.tap_key(ctx, "esc", None);
            }
            sleep_ctx(ctx, Duration::from_millis(300));
            i += 1;
        }
        if self.editor_dialog_open(ctx, dlg.id) {
            self.event(
                "also",
                "editor.find-dialog",
                "",
                &format!(
                    "the dialog {:?} is still open after Replace and Escape",
                    dlg.title
                ),
            );
        }
        // What proves it: the document area of the editor changed.
        sleep_ctx(ctx, Duration::from_millis(200));
        let after_frame = self.observe(ctx, false);
        let (cur, has_cursor) = deps_cursor(self);
        let changed = editor_ink_changed(
            before_frame.as_deref(),
            after_frame.as_deref(),
            editor_body_band(&w),
            cur,
            has_cursor,
        );
        if changed < 20 {
            let msg = format!(
                "replace {find:?} with {repl:?} ran in the Find and Replace dialog but the document did not change ({changed} samples differ)"
            );
            return Err(self.fail(ctx, &msg));
        }
        let note = format!(
            "replaced {find:?} with {repl:?} in the text editor ({occurrences} occurrence(s) clicked in the Find and Replace dialog; the document changed, {changed} samples)"
        );
        if !path.is_empty() {
            self.s.memory().set_fact(
                "last.edited",
                "file",
                Value::String(path.clone()),
                0.95,
                "action",
                Duration::from_secs(30 * 60),
            );
            self.s.memory().set_fact(
                "last.file",
                "file",
                Value::String(path),
                0.95,
                "action",
                Duration::from_secs(30 * 60),
            );
        }
        self.event("met", "editor.document", "", &note);
        self.finish(STATUS_COMPLETED, &note)
    }

    /// Answers the editor's "previous session did not end normally — restore
    /// the available data?" prompt with No: the editor is being opened for a
    /// file now, and stale autosaved tabs would only be in the way. It does
    /// nothing when no such dialog is on screen.
    fn dismiss_editor_crash_dialog(&mut self, ctx: &Ctx) {
        if self.deps.actuator.is_none() || self.deps.windows.is_none() {
            return;
        }
        let Some(obs) = self.observe(ctx, false) else {
            return;
        };
        for w in x11_windows_of(&obs) {
            if !w.app() || w.minimized || w.width < 120 || w.height < 60 {
                continue;
            }
            let is_editor_window = editor_is_dialog(&w)
                || w.title.trim().eq_ignore_ascii_case("Mousepad")
                || format!("{} {}", w.class, w.instance)
                    .to_lowercase()
                    .contains("mousepad");
            if !is_editor_window {
                continue;
            }
            let area = w.rect().pad(30).clamp(obs.w, obs.h);
            let labels = self.text_labels_in(&obs, area);
            if labels.is_empty() {
                continue;
            }
            let words: Vec<String> = labels
                .iter()
                .map(|l| l.text.trim().to_lowercase())
                .collect();
            let joined = words.join(" ");
            let no_btn = find_button_label(&labels, "no");
            let has_yes = find_button_label(&labels, "yes").is_some();
            let asks_restore = joined.contains("restore")
                || joined.contains("session")
                || joined.contains("previous");
            // A small editor dialog with No and Yes buttons at startup is the
            // "previous session did not end normally — restore?" prompt (its
            // sentence may read badly as letters).
            if !asks_restore
                && !(no_btn.is_some()
                    && has_yes
                    && w.height < 260
                    && w.title.trim().eq_ignore_ascii_case("Mousepad"))
            {
                self.event(
                    "explore",
                    "desktop.text-editor",
                    "pixel.letters",
                    &format!(
                        "editor dialog {:?}: labels read: {}",
                        w.title,
                        words.join(" | ")
                    ),
                );
                continue;
            }
            let Some(btn) = no_btn else {
                continue;
            };
            let (cx, cy) = btn.rect.center();
            self.event(
                "act",
                "desktop.text-editor",
                "",
                &format!(
                    "the text editor asks whether to restore a previous session ({:?}): clicking No at ({cx},{cy})",
                    w.title
                ),
            );
            if let Some(act) = self.deps.actuator.clone() {
                let _ = act.click(ctx, cx, cy);
            }
            sleep_ctx(ctx, Duration::from_millis(350));
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_typed_colon_cases() {
        let tc = split_typed_colon("type: buy milk").expect("typed");
        assert_eq!(tc.cmd, "type");
        assert_eq!(tc.lit, "buy milk");
        assert!(!tc.newline && !tc.replace);

        let tc = split_typed_colon("write this text: a\nb").expect("write text");
        assert_eq!(tc.cmd, "write this text");
        assert_eq!(tc.lit, "a\nb");
        assert!(tc.replace && !tc.newline);

        let tc = split_typed_colon("add a new line: three").expect("add line");
        assert_eq!(tc.cmd, "add a new line");
        assert_eq!(tc.lit, "three");
        assert!(tc.newline && !tc.replace);

        let tc = split_typed_colon("go to the end and type: bye").expect("go to end and type");
        assert_eq!(tc.lit, "bye");
        assert!(!tc.newline);

        // Not literal text after a colon.
        assert!(split_typed_colon("open http://example.com").is_none());
        assert!(split_typed_colon("password: hunter2").is_none());
        assert!(split_typed_colon("no colon here").is_none());
        assert!(split_typed_colon(": leading colon").is_none());
        assert!(split_typed_colon("type: ").is_none());
    }

    #[test]
    fn editor_title_path_and_modified() {
        assert_eq!(
            editor_title_path("/root/todo.txt - Mousepad"),
            "/root/todo.txt"
        );
        assert_eq!(
            editor_title_path("*/root/todo.md - Mousepad"),
            "/root/todo.md"
        );
        assert_eq!(editor_title_path("Untitled 1 - Mousepad"), "");
        assert_eq!(editor_title_path("Mousepad"), "");
        let home = std::env::var("HOME").unwrap_or_default();
        if !home.is_empty() {
            assert_eq!(
                editor_title_path("~/notes.txt - Mousepad"),
                format!("{home}/notes.txt")
            );
        }
        assert_eq!(
            editor_title_path("/root/a.txt (modified) - Kate"),
            "/root/a.txt"
        );
        assert_eq!(
            editor_title_path("/root/a.txt [modified] - Kate"),
            "/root/a.txt"
        );
        assert!(editor_title_modified("*/root/todo.md - Mousepad"));
        assert!(!editor_title_modified("/root/todo.md - Mousepad"));
        assert!(editor_title_modified("/root/todo.md (modified) - Mousepad"));
        assert!(editor_title_modified("/root/todo.md [modified] - Mousepad"));
    }

    #[test]
    fn editor_is_dialog_tells_dialogs_from_documents() {
        let win = |title: &str, tp: &str, transient: u32| X11Window {
            title: title.to_string(),
            type_: tp.to_string(),
            transient_for: transient,
            ..X11Window::default()
        };
        assert!(editor_is_dialog(&win("Save As", "normal", 0)));
        assert!(editor_is_dialog(&win("Open File", "normal", 0)));
        assert!(editor_is_dialog(&win("Find and Replace", "normal", 0)));
        assert!(editor_is_dialog(&win("Anything", "dialog", 0)));
        assert!(editor_is_dialog(&win("Anything", "normal", 7)));
        assert!(editor_is_dialog(&win("Mousepad", "normal", 0)));
        assert!(!editor_is_dialog(&win(
            "Untitled 1 - Mousepad",
            "normal",
            0
        )));
        assert!(!editor_is_dialog(&win(
            "/root/todo.txt - Mousepad",
            "normal",
            0
        )));
        assert!(!editor_is_dialog(&win("notes.txt - Kate", "normal", 0)));
    }

    #[test]
    fn find_replace_request_parses() {
        for (text, find, repl) in [
            ("find and replace draft with final", "draft", "final"),
            ("find & replace draft with final", "draft", "final"),
            ("replace draft with final", "draft", "final"),
            (
                "replace all occurrences of draft with final",
                "draft",
                "final",
            ),
            (
                "find and replace \"old text\" with \"new text\"",
                "old text",
                "new text",
            ),
            ("replace todo with done in the file", "todo", "done"),
        ] {
            assert_eq!(
                find_replace_request(text),
                Some((find.to_string(), repl.to_string())),
                "find_replace_request({text:?})"
            );
        }
        for text in [
            "find the word draft",
            "replace the file /root/a.txt",
            "type draft",
            "go to the end",
        ] {
            assert_eq!(
                find_replace_request(text),
                None,
                "find_replace_request({text:?})"
            );
        }
    }

    #[test]
    fn find_button_label_picks_the_button_not_the_field_caption() {
        let labels = vec![
            FmLabel {
                text: "Search for".into(),
                rect: Rect::new(730, 475, 790, 489),
            },
            FmLabel {
                text: "Replace With".into(),
                rect: Rect::new(730, 515, 800, 529),
            },
            FmLabel {
                text: "Cl Find".into(),
                rect: Rect::new(900, 700, 960, 714),
            },
            FmLabel {
                text: "(2 Repl".into(),
                rect: Rect::new(990, 700, 1050, 714),
            },
            FmLabel {
                text: "x Close".into(),
                rect: Rect::new(1100, 700, 1150, 714),
            },
        ];
        match find_button_label(&labels, "replace") {
            Some(b) => assert_eq!(b.text, "(2 Repl"),
            None => panic!("find_button_label(replace) found nothing"),
        }
        match find_button_label(&labels, "close") {
            Some(b) => assert_eq!(b.text, "x Close"),
            None => panic!("find_button_label(close) found nothing"),
        }
        assert!(find_button_label(&labels, "replace all").is_none());
    }

    #[test]
    fn find_label_exact_prefers_the_exact_reading() {
        let labels = vec![
            FmLabel {
                text: "Replace all in:".into(),
                rect: Rect::new(0, 0, 10, 10),
            },
            FmLabel {
                text: "Replace".into(),
                rect: Rect::new(20, 0, 30, 10),
            },
        ];
        let got = find_label_exact(&labels, "replace").expect("a label");
        assert_eq!(got.text, "Replace");
        let got = find_label_exact(&labels, "replace all").expect("a label");
        assert_eq!(got.text, "Replace all in:");
        assert!(find_label_exact(&labels, "save").is_none());
    }

    #[test]
    fn editor_ink_changed_ignores_cursor_and_counts_text() {
        let mk = |marks: &dyn Fn(&mut Frame)| -> Observation {
            let mut img = Frame::filled(400, 300, [255, 255, 255, 255]);
            marks(&mut img);
            Observation::new(1, Some(std::sync::Arc::new(img)), None)
        };
        let band = Rect::new(0, 40, 400, 290);
        // A single caret-like mark at the cursor must not count as typing.
        let a = mk(&|_| {});
        let b = mk(&|img| {
            for y in 150..175 {
                for x in 150..155 {
                    img.set(x, y, [0, 0, 0, 255]);
                }
            }
        });
        assert_eq!(
            editor_ink_changed(Some(&a), Some(&b), band, Point::new(152, 162), true),
            0
        );
        // A line of text in the document does count.
        let c = mk(&|img| {
            for y in 80..95 {
                for x in (20..200).step_by(2) {
                    img.set(x, y, [0, 0, 0, 255]);
                }
            }
        });
        let got = editor_ink_changed(Some(&a), Some(&c), band, Point::new(1850, 1000), true);
        assert!(got >= 30, "text change counted {got} samples, want >= 30");
    }

    #[test]
    fn mask_file_names_hides_bare_file_names() {
        let g = Graph::default();
        assert_eq!(mask_file_names(&g, "open notes.txt now"), "open now");
        // An extension that is not a known file type is left alone.
        assert_eq!(
            mask_file_names(&g, "open notes.xyz now"),
            "open notes.xyz now"
        );
        // Text without a file name is unchanged.
        assert_eq!(mask_file_names(&g, "open the notes"), "open the notes");
    }

    #[test]
    fn body_band_is_below_the_title_bar() {
        let w = X11Window {
            x: 100,
            y: 50,
            width: 800,
            height: 600,
            ..X11Window::default()
        };
        assert_eq!(editor_body_band(&w), Rect::new(104, 94, 872, 640));
        let small = X11Window {
            x: 0,
            y: 0,
            width: 300,
            height: 100,
            ..X11Window::default()
        };
        assert_eq!(editor_body_band(&small), Rect::new(4, 10, 272, 90));
    }

    #[test]
    fn script_run_command_uses_the_shebang_or_the_extension() {
        let dir = std::env::temp_dir().join(format!("th-editor-script-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("hello.sh");
        std::fs::write(&script, "#!/bin/sh\necho hello\n").unwrap();
        let got = script_run_command(script.to_str().unwrap());
        assert!(got.starts_with("/bin/sh "), "got {got:?}");
        assert!(got.contains("hello.sh"), "got {got:?}");
        let py = dir.join("a.py");
        std::fs::write(&py, "print('hi')\n").unwrap();
        let got = script_run_command(py.to_str().unwrap());
        assert!(got.starts_with("python3 "), "got {got:?}");
        let env_script = dir.join("env.sh");
        std::fs::write(&env_script, "#!/usr/bin/env bash\necho hi\n").unwrap();
        let got = script_run_command(env_script.to_str().unwrap());
        assert!(got.starts_with("bash "), "got {got:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The editor's resolution and desktop tests (Go: editor_test.go).
#[cfg(test)]
mod editor_resolution_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness as th;

    fn json_str(res: &Resolution, key: &str) -> String {
        res.params
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    }

    /// Literal text after a colon is kept exactly, newlines included; its
    /// words never name concepts (Go: TestEditorTextResolution).
    #[test]
    fn editor_text_resolution() {
        let g = seed_graph();
        for (text, literal, newline) in [
            ("type: buy milk and eggs", "buy milk and eggs", false),
            ("type: line one\nline two", "line one\nline two", false),
            ("type: what's up", "what's up", false),
            (
                "write this text: buy milk\ncall mom\nfinish report",
                "buy milk\ncall mom\nfinish report",
                false,
            ),
            (
                "write this text: #!/bin/sh\necho hello from the script",
                "#!/bin/sh\necho hello from the script",
                false,
            ),
            ("add a new line: three", "three", true),
            ("go to the end and add a new line: three", "three", true),
        ] {
            let Some(res) = resolve_local(&g, text) else {
                panic!("{text:?} -> None");
            };
            assert_eq!(res.action_id, "act.type", "{text:?} action");
            assert_eq!(json_str(&res, "text"), literal, "{text:?} text");
            assert_eq!(
                res.params
                    .get("newline")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                newline,
                "{text:?} newline"
            );
            assert!(
                res.concept_id == "display" || res.concept_id == "desktop.text-editor",
                "{text:?} -> concept {}, want the display (the focused window) or the text editor",
                res.concept_id
            );
        }
        // "go to the end" and "add a new line" target the text editor.
        let res = resolve_local(&g, "go to the end").expect("go to the end");
        assert_eq!(
            (
                res.action_id.as_str(),
                json_str(&res, "key").as_str(),
                res.concept_id.as_str()
            ),
            ("act.key", "ctrl+end", "desktop.text-editor"),
            "go to the end -> {res:?}"
        );
        // "type: …" after "open the text editor": the subject is the editor
        // and the text stays literal.
        for (open, follow) in [
            ("open the text editor", "type: buy milk and eggs"),
            (
                "open the text editor",
                "write this text: buy milk\ncall mom",
            ),
            ("open the text editor", "type: line one\nline two"),
            ("open the text editor", "add a new line: four"),
        ] {
            let Some(eff) = complete_followup(&g, follow, open) else {
                panic!("followup {follow:?} after {open:?} was not completed");
            };
            let Some(res) = resolve_local(&g, &eff) else {
                panic!("followup {follow:?} -> {eff:?} -> None");
            };
            assert_eq!(
                (res.concept_id.as_str(), res.action_id.as_str()),
                ("desktop.text-editor", "act.type"),
                "followup {follow:?} -> {eff:?}"
            );
        }
        let eff = complete_followup(&g, "type: buy milk and eggs", "open the text editor")
            .expect("completed");
        assert_eq!(
            json_str(&resolve_local(&g, &eff).expect("resolve"), "text"),
            "buy milk and eggs",
            "completed {eff:?}"
        );
    }

    /// Saving the file: in place, as a path, as a copy (Go: TestEditorSaveResolution).
    #[test]
    fn editor_save_resolution() {
        let g = seed_graph();
        for (text, action, act_on, path) in [
            (
                "save the file as /root/todo.md",
                "act.save",
                "desktop.text-editor",
                "/root/todo.md",
            ),
            (
                "save the file as /root/hello.sh",
                "act.save",
                "desktop.text-editor",
                "/root/hello.sh",
            ),
            ("save the file", "act.save", "desktop.text-editor", ""),
            (
                "save as /root/copy.txt",
                "act.save-as",
                "desktop.text-editor",
                "/root/copy.txt",
            ),
        ] {
            let Some(res) = resolve_local(&g, text) else {
                panic!("{text:?} -> None");
            };
            assert_eq!(
                (res.action_id.as_str(), res.act_on.as_str()),
                (action, act_on),
                "{text:?}"
            );
            assert_eq!(json_str(&res, "path"), path, "{text:?} path");
        }
    }

    /// Files on the desktop: a file in ~/Desktop (Go: TestDesktopFileResolution).
    #[test]
    fn desktop_file_resolution() {
        let g = seed_graph();
        // "create a file … on the desktop": a file, in ~/Desktop.
        let res = resolve_local(&g, "create a file called notes.txt on the desktop")
            .expect("create file");
        assert_eq!(res.action_id, "act.create");
        assert_eq!(json_str(&res, "name"), "notes.txt", "create file name");
        assert_eq!(json_str(&res, "path"), "~/Desktop", "create file path");
        let r = Runner::new(RunnerDeps {
            space: Some(Space::new_space(None, "", default_config()).expect("space")),
            request: "create a file called notes.txt on the desktop".into(),
            ..Default::default()
        });
        assert!(
            r.request_creates_file(Some(&res)),
            "create a file on the desktop was read as a folder"
        );
        let r = Runner::new(RunnerDeps {
            space: Some(Space::new_space(None, "", default_config()).expect("space")),
            request: "create a folder called Projects on the desktop".into(),
            ..Default::default()
        });
        assert!(
            !r.request_creates_file(Some(&res)),
            "create a folder on the desktop was read as a file"
        );
        // "delete the file notes.txt from the desktop": the file in ~/Desktop.
        let res =
            resolve_local(&g, "delete the file notes.txt from the desktop").expect("delete file");
        assert_eq!(res.action_id, "act.delete");
        assert_eq!(json_str(&res, "path"), "~/Desktop", "delete path");
        assert_eq!(json_str(&res, "name"), "notes.txt", "delete name");
        assert_ne!(
            res.concept_id, "app.notes",
            "delete notes.txt: the file name was read as the Notes app"
        );
    }

    /// Running a script resolves to the terminal with the script as the parameter
    /// (Go: TestScriptRunResolution).
    #[test]
    fn script_run_resolution() {
        let g = seed_graph();
        let res = resolve_local(&g, "run /root/hello.sh").expect("run script");
        assert_eq!(
            (res.action_id.as_str(), res.concept_id.as_str()),
            ("act.run", "desktop.terminal")
        );
        assert_eq!(json_str(&res, "script"), "/root/hello.sh");
    }

    /// "write the text … into /root/hello.txt" writes a file; text after a
    /// colon is still typed (Go: TestWriteTextToFile, the resolution part).
    #[test]
    fn write_text_to_file_resolves() {
        let g = seed_graph();
        let res = resolve_local(&g, "write the text hello world into /root/hello.txt")
            .expect("write the text … into …");
        assert_eq!(res.action_id, "act.save");
        assert_eq!(json_str(&res, "text"), "hello world", "text");
        assert_eq!(json_str(&res, "path"), "/root/hello.txt", "path");
        assert_eq!(
            res.params.get("writeText").and_then(|v| v.as_bool()),
            Some(true),
            "writeText param missing"
        );
        // Text after a colon is still typed, not written into a file.
        let r = resolve_local(&g, "write this text: a\nb").expect("write this text: -> none");
        assert_eq!(r.action_id, "act.type", "write this text:");
        let r =
            resolve_local(&g, "save the file as /root/x.txt").expect("save the file as -> none");
        assert_eq!(r.action_id, "act.save");
        assert!(
            r.params.get("writeText").is_none(),
            "save the file as -> writeText set"
        );
    }

    /// "type hello world in the text editor": "world" is not folded to "word"
    /// and no concept is taken as the target
    /// (Go: TestTypeWordsResolutionPreservesText).
    #[test]
    fn type_words_resolution_preserves_text() {
        let g = seed_graph();
        let res = resolve_local(&g, "type hello world in the text editor").expect("resolves");
        assert_eq!(json_str(&res, "text"), "hello world");
        assert_eq!(res.concept_id, "desktop.text-editor");
        // After "open the text editor" the bare request gets the editor and
        // keeps the text.
        let eff = complete_followup(&g, "type hello world", "open the text editor")
            .expect("followup not completed");
        let res = resolve_local(&g, &eff).expect("followup resolves");
        assert_eq!(res.concept_id, "desktop.text-editor", "followup {eff:?}");
        assert_eq!(json_str(&res, "text"), "hello world", "followup {eff:?}");
    }

    /// "type: …" names no editor and the editor has no focus: the generic
    /// typing path handles it, not the editor step
    /// (Go: TestEditorTypeNotIntoUnfocusedEditor).
    #[test]
    fn editor_type_not_into_unfocused_editor() {
        let s = th::new_test_space();
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            request: "type: hello".into(),
            ..Default::default()
        });
        let res = resolve_local(s.graph(), "type: hello").expect("resolution");
        assert_eq!(res.concept_id, "display", "resolution = {res:?}");
        let mut r = r;
        let (did, _) = r.editor_step(&Ctx::background(), &res);
        assert!(
            !did,
            "editorStep took a subject-less type request with an unfocused editor"
        );
    }

    /// No file manager, no terminal: the file is made on disk in ~/Desktop
    /// (Go: TestDesktopCreateFileOnDesktopStep).
    #[test]
    fn desktop_create_file_on_desktop_step() {
        let home = th::TempDir::short();
        let _guard = th::set_home(&home.s());
        let desk = home.join("Desktop");
        std::fs::create_dir_all(&desk).expect("desktop dir");
        let s = th::new_test_space();
        let Some(draw) = th::TextDrawer::new() else {
            return;
        };
        let d = th::FakeFsDesktop::new(&home.s(), draw);
        let (mut r, _rep) = th::runner(
            &d,
            &s,
            "create a file called notes.txt on the desktop",
            false,
        );
        let mut res = resolve_local(s.graph(), "create a file called notes.txt on the desktop")
            .expect("resolve");
        res.params.insert("path".into(), serde_json::json!(desk)); // the test's home, not /root
        let (did, err) = r.editor_step(&Ctx::background(), &res);
        if did && err.is_err() {
            panic!("editorStep handled a create: {:?}", err.err());
        }
        let (did, err) = r.filesystem_step(&Ctx::background(), Some(&res));
        assert!(did, "filesystemStep did not take the create-file request");
        if let Err(e) = err {
            panic!("create file: {e}");
        }
        let path = std::path::Path::new(&desk).join("notes.txt");
        let meta = std::fs::metadata(&path).expect("notes.txt was not made as a file");
        assert!(!meta.is_dir(), "notes.txt was not made as a file");
        // Deleting it again names ~/Desktop/notes.txt.
        let mut res = resolve_local(s.graph(), "delete the file notes.txt from the desktop")
            .expect("delete resolve");
        res.params.insert("path".into(), serde_json::json!(desk));
        let (mut r2, _rep2) =
            th::runner(&d, &s, "delete the file notes.txt from the desktop", false);
        let (did, err) = r2.filesystem_step(&Ctx::background(), Some(&res));
        assert!(did, "filesystemStep did not take the delete request");
        if let Err(e) = err {
            panic!("delete: {e}");
        }
        assert!(!path.exists(), "notes.txt still there after delete");
    }
}

/// The editor's end-to-end tests on a simulated Mousepad desktop
/// (Go: editor_test.go's fakeEditorDesktop).
#[cfg(test)]
mod editor_e2e_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness as th;
    use crate::test_support::*;

    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[derive(Clone, Default)]
    struct FakeEDialog {
        #[allow(dead_code)]
        id: u32,
        title: String,
        entry: String,
    }

    struct FakeEditorDesktop {
        home: String,
        rect: Rect,
        title: String,
        lines: Vec<String>,
        focus: bool,
        dialogs: Vec<FakeEDialog>,
        next_id: u32,
        typed: Vec<String>,
        keys: Vec<String>,
        line: i32,
        col: i32,
        selected_all: bool,
        cmds: Vec<String>,
        synced: Vec<String>,
        dialog_from_ctrl_s: bool,
        on_sync: Option<Box<dyn Fn(&str) -> anyhow::Result<()> + Send>>,
    }

    impl FakeEditorDesktop {
        fn new(home: &str) -> Arc<Mutex<FakeEditorDesktop>> {
            Arc::new(Mutex::new(FakeEditorDesktop {
                home: home.to_string(),
                rect: Rect::new(0, 27, 1920, 1080),
                title: "Untitled 1 - Mousepad".into(),
                lines: vec![String::new()],
                focus: true,
                dialogs: Vec::new(),
                next_id: 60,
                typed: Vec::new(),
                keys: Vec::new(),
                line: 0,
                col: 0,
                selected_all: false,
                cmds: Vec::new(),
                synced: Vec::new(),
                dialog_from_ctrl_s: false,
                on_sync: None,
            }))
        }

        fn buffer(&self) -> String {
            self.lines.join("\n")
        }

        fn open_with(&mut self, path: &str) {
            match std::fs::read(path) {
                Ok(data) => {
                    self.lines = String::from_utf8_lossy(&data)
                        .to_string()
                        .split('\n')
                        .map(|s| s.to_string())
                        .collect();
                }
                Err(_) => self.lines = vec![String::new(), String::new()],
            }
            self.title = format!("{path} - Mousepad");
            self.line = 0;
            self.col = 0;
        }

        fn open_dialog(&mut self, title: &str) {
            self.next_id += 1;
            self.dialogs.push(FakeEDialog {
                id: self.next_id,
                title: title.to_string(),
                entry: String::new(),
            });
        }

        /// Renders the desktop: the editor window, its document text and any
        /// dialog over it.
        fn screen(&self) -> Arc<Frame> {
            let white = [0xff, 0xff, 0xff, 0xff];
            let black = [0, 0, 0, 255];
            let gray = [0xef, 0xef, 0xef, 0xff];
            let mut img = Frame::filled(1920, 1080, white);
            let wr = self.rect;
            fill(&mut img, wr, gray);
            // white body below the title bar and menubar
            let body_top = wr.y0 + 44;
            fill(
                &mut img,
                Rect::new(wr.x0 + 4, body_top, wr.x1 - 28, wr.y1 - 10),
                white,
            );
            draw_text_at(&mut img, &self.title, 14.0, wr.x0 + 20, wr.y0 + 16, black);
            for (i, line) in self.lines.iter().enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                draw_text_at(
                    &mut img,
                    line,
                    14.0,
                    wr.x0 + 10,
                    body_top + 18 + i as i32 * 18,
                    black,
                );
            }
            for dl in &self.dialogs {
                let dr = Rect::new(500, 250, 1500, 700);
                fill(&mut img, dr, [0xfa, 0xfa, 0xfa, 0xff]);
                draw_text_at(&mut img, &dl.title, 14.0, dr.x0 + 16, dr.y0 + 24, black);
                draw_text_at(&mut img, &dl.entry, 14.0, dr.x0 + 16, dr.y0 + 60, black);
            }
            Arc::new(img)
        }

        fn windows_json(&self) -> String {
            let mut ws = vec![serde_json::json!({
                "id": 50,
                "title": self.title,
                "class": "Org.xfce.mousepad",
                "instance": "org.xfce.mousepad",
                "type": "normal",
                "x": self.rect.x0,
                "y": self.rect.y0,
                "width": self.rect.w(),
                "height": self.rect.h(),
                "active": self.focus && self.dialogs.is_empty(),
                "desktop": 0,
                "stackRank": 2,
                "state": [],
            })];
            for dl in &self.dialogs {
                ws.push(serde_json::json!({
                    "id": dl.id,
                    "title": dl.title,
                    "class": "Org.xfce.mousepad",
                    "instance": "org.xfce.mousepad",
                    "type": "dialog",
                    "x": 500,
                    "y": 250,
                    "width": 1000,
                    "height": 450,
                    "active": true,
                    "desktop": 0,
                    "stackRank": 3,
                    "transientFor": 50,
                    "state": [],
                }));
            }
            serde_json::json!({"desktop": 0, "desktops": 4, "windows": ws}).to_string()
        }
    }

    fn insert_at_caret(d: &mut FakeEditorDesktop, text: &str) {
        if d.line < 0 || d.line as usize >= d.lines.len() {
            let last = d.lines.len().saturating_sub(1);
            d.line = last as i32;
            d.col = d.lines.get(last).map(|l| l.len()).unwrap_or(0) as i32;
        }
        if d.line < 0 {
            d.lines = vec![String::new()];
            d.line = 0;
        }
        let idx = d.line as usize;
        let ln = d.lines[idx].clone();
        let mut col = d.col.max(0) as usize;
        if col > ln.len() {
            col = ln.len();
        }
        let head = ln[..col].to_string();
        let tail = ln[col..].to_string();
        let parts: Vec<&str> = text.split('\n').collect();
        d.lines[idx] = format!("{head}{}", parts[0]);
        let mut at = idx + 1;
        for p in &parts[1..] {
            d.lines.insert(at, p.to_string());
            at += 1;
            d.line += 1;
        }
        let tail_line = d.line as usize;
        d.lines[tail_line].push_str(&tail);
        d.col = (head.len() + parts[parts.len() - 1].len()) as i32;
        if !d.title.starts_with('*') {
            d.title = format!("*{}", d.title);
        }
    }

    struct FakeEditorActuator {
        d: Arc<Mutex<FakeEditorDesktop>>,
    }

    impl Actuator for FakeEditorActuator {
        fn click(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            self.d.lock().unwrap().focus = true;
            Ok(())
        }
        fn double_click(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn right_click(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn move_to(&self, _ctx: &Ctx, _x: i32, _y: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn type_text(&self, _ctx: &Ctx, text: &str) -> anyhow::Result<()> {
            let mut g = self.d.lock().unwrap();
            let d = &mut *g;
            if let Some(dl) = d.dialogs.last_mut() {
                dl.entry.push_str(text);
                return Ok(());
            }
            d.typed.push(text.to_string());
            if d.selected_all {
                d.lines = vec![String::new()];
                d.line = 0;
                d.col = 0;
                d.selected_all = false;
            }
            insert_at_caret(d, text);
            Ok(())
        }
        fn tap_key(&self, _ctx: &Ctx, key: &str, mods: Option<&[String]>) -> anyhow::Result<()> {
            let mut g = self.d.lock().unwrap();
            let d = &mut *g;
            let mut parts: Vec<String> = Vec::new();
            if let Some(m) = mods {
                parts.extend(m.iter().cloned());
            }
            parts.push(key.to_string());
            let k = parts.join("+");
            d.keys.push(k.clone());
            match k.as_str() {
                "ctrl+home" => {
                    d.line = 0;
                    d.col = 0;
                    d.selected_all = false;
                }
                "ctrl+end" => {
                    d.line = d.lines.len() as i32 - 1;
                    d.col = d.lines[d.line as usize].len() as i32;
                    d.selected_all = false;
                }
                "ctrl+a" => {
                    if let Some(dl) = d.dialogs.last_mut() {
                        dl.entry.clear();
                    } else {
                        d.selected_all = true;
                    }
                }
                "ctrl+shift+s" => {
                    if d.dialogs.is_empty() {
                        d.open_dialog("Save As");
                    }
                }
                "ctrl+s" => {
                    let untitled_save_as = d.dialogs.is_empty()
                        && d.dialogs.is_empty()
                        && (d.dialog_from_ctrl_s || !d.title.contains('/'));
                    if untitled_save_as {
                        if d.dialogs.is_empty() {
                            d.open_dialog("Save As");
                        }
                    } else if d.dialogs.is_empty() {
                        let p = editor_title_path(&d.title);
                        if !p.is_empty() {
                            let _ = std::fs::write(&p, d.buffer().as_bytes());
                            let t = d.title.trim_start_matches('*').to_string();
                            let _ = t;
                            d.title = format!("{p} - Mousepad");
                        } else {
                            d.open_dialog("Save As");
                        }
                    }
                }
                "enter" => {
                    if let Some(dl) = d.dialogs.last().cloned() {
                        let path = dl.entry.trim().to_string();
                        if !path.is_empty() {
                            let _ = std::fs::write(&path, d.buffer().as_bytes());
                            d.title = format!("{path} - Mousepad");
                            let n = d.dialogs.len();
                            d.dialogs.truncate(n - 1);
                        }
                    } else {
                        d.selected_all = false;
                        insert_at_caret(d, "\n");
                    }
                }
                _ => {}
            }
            Ok(())
        }
        fn scroll(&self, _ctx: &Ctx, _x: i32, _y: i32, _amount: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn drag_to(
            &self,
            _ctx: &Ctx,
            _x0: i32,
            _y0: i32,
            _x1: i32,
            _y1: i32,
        ) -> anyhow::Result<()> {
            Ok(())
        }
        fn run(&self, _ctx: &Ctx, command: &str) -> anyhow::Result<()> {
            let mut g = self.d.lock().unwrap();
            let d = &mut *g;
            d.cmds.push(command.to_string());
            // "mousepad '/path'": the editor opens the file (in a new tab of
            // the same window).
            let fields: Vec<&str> = command.split_whitespace().collect();
            if fields.len() >= 2 && fields[0].contains("mousepad") {
                let path = th::shell_unquote(fields[fields.len() - 1]);
                if let Ok(data) = std::fs::read(&path) {
                    d.lines = String::from_utf8_lossy(&data)
                        .to_string()
                        .split('\n')
                        .map(|s| s.to_string())
                        .collect();
                    d.title = format!("{path} - Mousepad");
                    d.line = 0;
                    d.col = 0;
                }
            }
            Ok(())
        }
        fn run_sync(&self, _ctx: &Ctx, command: &str) -> anyhow::Result<()> {
            let mut g = self.d.lock().unwrap();
            let d = &mut *g;
            d.synced.push(command.to_string());
            if let Some(f) = d.on_sync.as_ref() {
                return f(command);
            }
            if command.contains("wmctrl") {
                d.focus = true;
            }
            Ok(())
        }
    }

    fn editor_runner(
        d: &Arc<Mutex<FakeEditorDesktop>>,
        s: &Arc<Space>,
        request: &str,
    ) -> (Runner, Arc<FakeReporter>) {
        let rep = FakeReporter::new();
        let d_act = d.clone();
        let d_cap = d.clone();
        let d_win = d.clone();
        let r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t-1".into(),
            request: request.to_string(),
            reporter: Some(rep.clone()),
            actuator: Some(Arc::new(FakeEditorActuator { d: d_act })),
            capture: Some(Arc::new(move |_ctx: &Ctx| {
                Ok(d_cap.lock().unwrap().screen())
            })),
            windows: Some(Arc::new(move |_ctx: &Ctx| {
                Ok(d_win.lock().unwrap().windows_json())
            })),
            cursor: Some(Arc::new(|| Some(Point::new(1850, 1000)))),
            no_sentinel: true,
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(6),
            ..Default::default()
        });
        (r, rep)
    }

    fn desktop_with(
        tag: &str,
    ) -> (
        th::TempDir,
        th::HomeGuard,
        Arc<Space>,
        Arc<Mutex<FakeEditorDesktop>>,
    ) {
        let home = th::TempDir::short();
        let guard = th::set_home(&home.s());
        let s = th::new_test_space();
        let d = FakeEditorDesktop::new(&home.s());
        let _ = tag;
        (home, guard, s, d)
    }

    /// An editor window is open and focused: the text (with its newlines)
    /// goes into it (Go: TestEditorTypeMultiLine).
    #[test]
    fn editor_type_multi_line() {
        let (_home, _guard, s, d) = desktop_with("type-multi");
        let (mut r, _rep) = editor_runner(&d, &s, "type: line one\nline two");
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            "completed",
            "summary = {}",
            r.episode().summary
        );
        let g = d.lock().unwrap();
        assert_eq!(g.buffer(), "line one\nline two", "document");
        assert_eq!(
            g.keys.first().map(|k| k.as_str()),
            Some("ctrl+home"),
            "first key, want ctrl+home"
        );
        assert_eq!(
            g.typed,
            vec!["line one".to_string(), "line two".to_string()],
            "typed"
        );
    }

    /// "type text editor: …" with the editor named as the subject
    /// (Go: TestEditorTypeAfterOpenWithSubject).
    #[test]
    fn editor_type_after_open_with_subject() {
        let (_home, _guard, s, d) = desktop_with("type-subject");
        let (mut r, _rep) = editor_runner(
            &d,
            &s,
            "type text editor: buy milk\ncall mom\nfinish report",
        );
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            "completed",
            "summary = {}",
            r.episode().summary
        );
        assert_eq!(
            d.lock().unwrap().buffer(),
            "buy milk\ncall mom\nfinish report",
            "document"
        );
    }

    /// Opening a file by its path starts the editor with it, and a second
    /// request for the same file finds it already open
    /// (Go: TestEditorOpenFileByPath).
    #[test]
    fn editor_open_file_by_path() {
        let (home, _guard, s, d) = desktop_with("open-path");
        let file = home.join("shopping.txt");
        std::fs::write(&file, "shopping list\napples\nbananas\n").expect("write");
        let (mut r, _rep) = editor_runner(&d, &s, &format!("open {file} in a text editor"));
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            "completed",
            "summary = {}",
            r.episode().summary
        );
        let before = {
            let g = d.lock().unwrap();
            assert!(
                !g.cmds.is_empty() && g.cmds.join(" ").contains(&file),
                "editor command = {:?}, want it to name {file}",
                g.cmds
            );
            assert!(
                g.title.contains("shopping.txt"),
                "window title = {:?}",
                g.title
            );
            g.cmds.len()
        };
        // A second request for the same file finds it already open: no second
        // editor command.
        let (mut r2, _rep2) = editor_runner(&d, &s, &format!("open {file} in a text editor"));
        if let Err(e) = r2.run(&Ctx::background()) {
            panic!("run 2: {e}");
        }
        assert_eq!(
            r2.episode().outcome,
            "completed",
            "second open summary = {}",
            r2.episode().summary
        );
        assert_eq!(
            d.lock().unwrap().cmds.len(),
            before,
            "the editor was started again for an already open file"
        );
    }

    /// Saving as: Ctrl+Shift+S opens the Save As dialog, the Name field is
    /// cleared key by key, the path is typed and Enter saves
    /// (Go: TestEditorSaveAsThroughDialog).
    #[test]
    fn editor_save_as_through_dialog() {
        let (home, _guard, s, d) = desktop_with("save-as");
        let target = home.join("todo.md");
        {
            let mut g = d.lock().unwrap();
            g.lines = vec!["buy milk".into(), "call mom".into(), "finish report".into()];
            g.title = "*Untitled 1 - Mousepad".into();
        }
        let (mut r, _rep) = editor_runner(&d, &s, &format!("save the file as {target}"));
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            "completed",
            "summary = {}",
            r.episode().summary
        );
        {
            let g = d.lock().unwrap();
            let joined = g.keys.join(" ");
            for want in ["ctrl+shift+s", "backspace", "enter"] {
                assert!(joined.contains(want), "keys = {:?}, want {want}", g.keys);
            }
            assert!(
                g.dialogs.is_empty(),
                "save dialog still open: {:?}",
                g.dialogs.len()
            );
        }
        let data =
            std::fs::read_to_string(&target).unwrap_or_else(|e| panic!("file not saved: {e}"));
        assert_eq!(data, "buy milk\ncall mom\nfinish report", "saved file");
    }

    /// Saving in place: Ctrl+S on a file with a path saves it, no dialog
    /// (Go: TestEditorSaveInPlace).
    #[test]
    fn editor_save_in_place() {
        let (home, _guard, s, d) = desktop_with("save-in-place");
        let target = home.join("todo.txt");
        std::fs::write(&target, "one\ntwo\n").expect("write");
        {
            let mut g = d.lock().unwrap();
            g.open_with(&target);
            g.lines = vec!["one".into(), "two".into(), "three".into()];
            g.title = format!("*{target} - Mousepad");
        }
        let (mut r, _rep) = editor_runner(&d, &s, "save the file");
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            "completed",
            "summary = {}",
            r.episode().summary
        );
        {
            let g = d.lock().unwrap();
            assert!(
                g.keys.join(" ").contains("ctrl+s"),
                "keys = {:?}, want ctrl+s",
                g.keys
            );
            assert!(
                g.dialogs.is_empty(),
                "Ctrl+S on a file with a path must not open a dialog"
            );
        }
        let data = std::fs::read_to_string(&target).expect("read");
        assert_eq!(data, "one\ntwo\nthree", "file after save");
    }

    /// "go to the end and add a new line: three" on a file already ending in a
    /// newline types the text without another Enter
    /// (Go: TestEditorGoToEndAndAddLine).
    #[test]
    fn editor_go_to_end_and_add_line() {
        let (home, _guard, s, d) = desktop_with("end-add-line");
        let target = home.join("todo.txt");
        std::fs::write(&target, "one\ntwo\n").expect("write");
        {
            let mut g = d.lock().unwrap();
            g.open_with(&target);
        }
        let (mut r, _rep) = editor_runner(&d, &s, "go to the end and add a new line: three");
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            "completed",
            "summary = {}",
            r.episode().summary
        );
        let g = d.lock().unwrap();
        let joined = g.keys.join(" ");
        assert!(
            joined.contains("ctrl+end"),
            "keys = {:?}, want ctrl+end",
            g.keys
        );
        assert!(
            !joined.contains("enter"),
            "keys = {:?}: an empty line was added to a file already ending in a newline",
            g.keys
        );
        assert_eq!(g.buffer(), "one\ntwo\nthree", "document");
    }

    /// "add a new line: three" on a file with no trailing newline presses Enter
    /// first (Go: TestEditorAddLineWithoutTrailingNewline).
    #[test]
    fn editor_add_line_without_trailing_newline() {
        let (home, _guard, s, d) = desktop_with("add-line");
        let target = home.join("todo.txt");
        std::fs::write(&target, "one\ntwo").expect("write");
        {
            let mut g = d.lock().unwrap();
            g.open_with(&target);
        }
        let (mut r, _rep) = editor_runner(&d, &s, "add a new line: three");
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            "completed",
            "summary = {}",
            r.episode().summary
        );
        let g = d.lock().unwrap();
        assert!(
            g.keys.join(" ").contains("enter"),
            "keys = {:?}, want Enter (the last line had no newline)",
            g.keys
        );
        assert_eq!(g.buffer(), "one\ntwo\nthree", "document");
    }

    /// A script that is not executable runs through the interpreter its #!
    /// line names, on the host when no terminal is on screen
    /// (Go: TestScriptStepRunsScript).
    #[test]
    fn script_step_runs_script() {
        let (home, _guard, s, d) = desktop_with("script-step");
        let script = home.join("hello.sh");
        std::fs::write(&script, "#!/bin/sh\necho hello from the script\n").expect("write");
        // A script that is not executable runs through the interpreter its #!
        // line names.
        assert_eq!(
            script_run_command(&script),
            format!("/bin/sh {}", shell_quote(&script)),
            "scriptRunCommand"
        );
        // No terminal on screen: the command runs on the host (RunSync).
        {
            let mut g = d.lock().unwrap();
            let focus = g.focus;
            let _ = focus;
            g.on_sync = Some(Box::new(|_cmd: &str| Ok(())));
        }
        let rep = FakeReporter::new();
        let d_act = d.clone();
        let d_cap = d.clone();
        let mut r = Runner::new(RunnerDeps {
            space: Some(s.clone()),
            task_id: "t-1".into(),
            request: format!("run {script}"),
            reporter: Some(rep.clone()),
            actuator: Some(Arc::new(FakeEditorActuator { d: d_act })),
            capture: Some(Arc::new(move |_ctx: &Ctx| {
                Ok(d_cap.lock().unwrap().screen())
            })),
            cursor: Some(Arc::new(|| Some(Point::new(1850, 1000)))),
            no_sentinel: true,
            poll_base: Duration::from_millis(1),
            poll_max: Duration::from_millis(5),
            retry_delay: Duration::from_millis(1),
            max_time: Duration::from_secs(6),
            ..Default::default()
        });
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            "completed",
            "summary = {}",
            r.episode().summary
        );
        let g = d.lock().unwrap();
        let ran = g
            .synced
            .iter()
            .find(|c| !c.contains("wmctrl"))
            .cloned()
            .unwrap_or_default();
        assert!(
            ran.contains("hello.sh") && ran.contains("sh"),
            "script command = {ran:?}, want it run with sh"
        );
    }

    /// "write this text: …" replaces the document (Ctrl+A before typing)
    /// (Go: TestEditorWriteTextReplacesDocument).
    #[test]
    fn editor_write_text_replaces_document() {
        let (_home, _guard, s, d) = desktop_with("write-text");
        {
            let mut g = d.lock().unwrap();
            g.lines = vec!["old notes".into(), "more old notes".into()];
            g.title = "*Untitled 1 - Mousepad".into();
        }
        let (mut r, _rep) = editor_runner(&d, &s, "write this text: buy milk\ncall mom");
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            "completed",
            "summary = {}",
            r.episode().summary
        );
        let g = d.lock().unwrap();
        assert!(
            g.keys.join(" ").contains("ctrl+a"),
            "keys = {:?}, want ctrl+a (write this text replaces the document)",
            g.keys
        );
        assert_eq!(g.buffer(), "buy milk\ncall mom", "document");
    }

    /// "write the text hello world into <path>" writes the file
    /// (Go: TestWriteTextToFile, the run part).
    #[test]
    fn write_text_to_file_runs() {
        let (home, _guard, s, d) = desktop_with("write-text-file");
        let target = home.join("hello.txt");
        let (mut r, _rep) =
            editor_runner(&d, &s, &format!("write the text hello world into {target}"));
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            "completed",
            "summary = {}",
            r.episode().summary
        );
        let data =
            std::fs::read_to_string(&target).unwrap_or_else(|e| panic!("file not written: {e}"));
        assert_eq!(data.trim(), "hello world", "file");
    }
}

/// Phase-A port (g-rust-2 — CLAIM: editor_test.go TestEditorInkChangedIgnoresCursor on this test block).
#[cfg(test)]
mod editor_ink_tests {
    use super::*;
    use std::sync::Arc;

    /// A caret-like mark at the cursor does not count as typing; a line of text
    /// in the document does.
    ///
    /// Go: `TestEditorInkChangedIgnoresCursor` (editor_test.go).
    #[test]
    fn test_editor_ink_changed_ignores_cursor() {
        let mk = |marks: &dyn Fn(&mut Frame)| -> Arc<Observation> {
            let mut img = Frame::filled(400, 300, [255, 255, 255, 255]);
            marks(&mut img);
            Observation::new_shared(1, Some(Arc::new(img)), None)
        };
        let band = Rect::new(0, 40, 400, 290);
        // A single caret-like mark at the cursor must not count as typing.
        let a = mk(&|_img| {});
        let b = mk(&|img| {
            for y in 150..175 {
                for x in 150..155 {
                    img.set(x, y, [0, 0, 0, 255]);
                }
            }
        });
        let got = editor_ink_changed(Some(&a), Some(&b), band, Point::new(152, 162), true);
        assert_eq!(got, 0, "cursor-only change counted {got} samples, want 0");
        // A line of text in the document does count.
        let c = mk(&|img| {
            for y in 80..95 {
                for x in (20..200).step_by(2) {
                    img.set(x, y, [0, 0, 0, 255]);
                }
            }
        });
        let got = editor_ink_changed(Some(&a), Some(&c), band, Point::new(1850, 1000), true);
        assert!(got >= 30, "text change counted {got} samples, want >= 30");
    }
}
