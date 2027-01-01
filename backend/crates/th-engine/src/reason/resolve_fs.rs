//! Port of `backend/internal/execution-engine/concept-space/v1/resolve_fs.go`.
//!
//! The file system seen through a terminal (or a file manager): going into
//! another folder, listing what a folder holds, making a folder in it.

use crate::*;
use serde_json::Value;

/// mentionsTerminal reports whether the words name a terminal program.
pub fn mentions_terminal(tokens: &[String]) -> bool {
    tokens.iter().any(|t| matches!(t.as_str(), "terminal" | "console" | "shell" | "bash" | "zsh"))
}

/// isFolderConcept reports whether a concept is a folder or a place in the
/// file system: something a shell changes into and lists.
pub fn is_folder_concept(g: &Graph, id: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    if id == "folder" {
        return true;
    }
    g.is_a(id, "folder")
}

/// isTerminalConcept reports whether a concept is a terminal program.
pub fn is_terminal_concept(g: &Graph, id: &str) -> bool {
    !id.is_empty() && g.is_a(id, "desktop.terminal")
}

/// folderPathFor returns the file system path a folder concept stands for
/// ("/etc" for dir.etc, "~/Downloads" for place.downloads): the concept's own
/// path, or the path of a kind it is a kind of. "" when the concept has none.
pub fn folder_path_for(g: &Graph, id: &str) -> String {
    if id.is_empty() {
        return String::new();
    }
    let mut lineage = vec![id.to_string()];
    lineage.extend(g.ancestors(id));
    for cid in lineage {
        if let Some(c) = g.get(&cid)
            && let Some(p) = c.attributes.get("path").and_then(|v| v.as_str())
            && !p.is_empty()
        {
            return p.to_string();
        }
    }
    String::new()
}

/// literalPath returns a path written in the request ("/etc", "~/Downloads",
/// "./notes", ".."), "" when none.
pub fn literal_path(text: &str) -> String {
    for f in text.split_whitespace() {
        let f = f.trim_matches(|c| "\"'.,;:!?()[]{}".contains(c));
        if f.is_empty() {
            continue;
        }
        if f.starts_with('/') || f.starts_with("~/") || f.starts_with("./") || f.starts_with("../") || f == "~" {
            return f.to_string();
        }
    }
    String::new()
}

/// folderConceptInTokens finds the folder concept the words name: the longest
/// alias that appears ("downloads" → place.downloads, "/etc" → dir.etc).
pub fn folder_concept_in_tokens(g: &Graph, tokens: &[String]) -> String {
    let vocab = vocabulary(g);
    let mut best = String::new();
    let (mut best_len, mut best_at) = (0usize, -1isize);
    for c in g.concepts() {
        if c.kind == KIND_ACTION || c.id == "folder" || !g.is_a(&c.id, "folder") {
            continue;
        }
        for al in std::iter::once(&c.name).chain(c.aliases.iter()) {
            let ph = lemmatize_all(&tokenize(al), &vocab);
            if ph.is_empty() {
                continue;
            }
            let Some(at) = contains_phrase(tokens, &ph) else {
                continue;
            };
            if ph.len() > best_len || (ph.len() == best_len && at as isize > best_at) {
                best = c.id.clone();
                best_len = ph.len();
                best_at = at as isize;
            }
        }
    }
    best
}

/// filesystemResolution reads what a request about a folder asks a terminal
/// or the file manager to do: change to the folder (act.cd), list what it
/// holds (act.list), or make a folder in it (act.create). It rewrites `res`
/// in place; it returns true when the request became the terminal's (cd, ls,
/// mkdir at its prompt) or the file manager's, false when the resolution
/// stands as it is (any path it carries stays in the parameters).
///
/// A terminal reaches the file system from its prompt: when a terminal is the
/// context (an earlier step opened one, or the clause names one) the request
/// is the terminal's (cd, ls, mkdir typed at its prompt). Otherwise the file
/// manager does it, and what it shows is verified before anything is made.
pub fn filesystem_resolution(g: &Graph, text: &str, tokens: &[String], res: &mut Resolution, rc: &ResolveContext) -> bool {
    if res.question.is_some() {
        return false;
    }
    // "cd"/"mkdir" are shell commands: saying them means a terminal.
    let term = rc.in_terminal || mentions_terminal(tokens) || contains_any_token(tokens, &["cd", "mkdir"]);

    // What folder the clause is about: the one the action was resolved on, a
    // folder concept named in the clause, or a path written in it.
    let mut dir_id = String::new();
    if is_folder_concept(g, &res.act_on) {
        dir_id = res.act_on.clone();
    } else if is_folder_concept(g, &res.concept_id) {
        dir_id = res.concept_id.clone();
    }
    let mut path = str_param(&res.params, "path");
    if path.is_empty() {
        let p = extract_path(text);
        if !p.is_empty() {
            path = p;
        }
    }
    let lit = literal_path(text);
    if !lit.is_empty() && path.is_empty() {
        path = lit;
    }
    if dir_id.is_empty() {
        let id = folder_concept_in_tokens(g, tokens);
        if !id.is_empty() {
            dir_id = id;
        }
    }
    if dir_id.is_empty() && !path.is_empty() {
        dir_id = "folder".to_string();
    }
    if path.is_empty() && !dir_id.is_empty() {
        path = folder_path_for(g, &dir_id);
    }

    let action = res.action_id.clone();
    match action.as_str() {
        "act.cd" => {}
        "act.list" => {
            if dir_id.is_empty() && path.is_empty() {
                return false; // "list files" names no folder: the usual ways
            }
        }
        "act.create" => {
            if !term || (dir_id.is_empty() && path.is_empty()) {
                return false; // the file manager / host mkdir step handles creation
            }
            // Making a file (not a folder) at the terminal is the shell's own way
            // (touch): leave the request as the file creation it is, so it is not
            // turned into the folder's mkdir way.
            if request_makes_file(g, text, res) {
                return false;
            }
        }
        "act.open" => {
            let is_folder_open = is_folder_concept(g, &res.act_on) || res.act_on == "folder" || is_folder_concept(g, &res.concept_id);
            let term_open = is_terminal_concept(g, &res.act_on) || is_terminal_concept(g, &res.concept_id);
            // "open file manager at /etc": the file manager opened at a folder
            // (the path is carried; the engine opens/navigates it there).
            if !is_folder_open && !(term && term_open) && (res.act_on == "desktop.file-manager" || res.concept_id == "desktop.file-manager") && !path.is_empty() {
                res.params.insert("path".to_string(), Value::String(path));
                return false;
            }
            if !is_folder_open && !(term && term_open && (!dir_id.is_empty() || !path.is_empty())) {
                return false;
            }
            if dir_id.is_empty() && path.is_empty() {
                return false; // "open folder": nothing says which
            }
            if !term {
                // The file manager shows the folder; the resolution stands and
                // carries the path to go to.
                if !path.is_empty() {
                    res.params.insert("path".to_string(), Value::String(path));
                }
                return false;
            }
            res.action_id = "act.cd".to_string();
            res.action_name = "go to directory".to_string();
        }
        _ => return false,
    }

    if !path.is_empty() {
        res.params.insert("path".to_string(), Value::String(path));
    }
    if term {
        if let Some(c) = g.get("desktop.terminal") {
            res.concept_id = c.id.clone();
            res.concept_name = c.name.clone();
        }
        if !dir_id.is_empty() && let Some(c) = g.get(&dir_id) {
            res.act_on = c.id.clone();
        }
    } else if action == "act.list" || action == "act.cd" {
        if let Some(c) = g.get("desktop.file-manager") {
            res.concept_id = c.id.clone();
            res.concept_name = c.name.clone();
        }
        if !dir_id.is_empty() {
            res.act_on = dir_id;
        }
    }
    true
}

/// requestMakesFile reports whether a create request makes a file rather than
/// a folder: the concept is a file, the request says "file"/"document", or the
/// name carries an extension — unless it names a folder.
pub fn request_makes_file(g: &Graph, text: &str, res: &Resolution) -> bool {
    if res.concept_id == "file" || res.act_on == "file" || g.is_a(&res.concept_id, "file") || g.is_a(&res.act_on, "file") {
        return true;
    }
    let (mut file_word, mut folder_word) = (false, false);
    for w in WORD_SPLIT.find_iter(&text.to_lowercase()) {
        match w.as_str() {
            "file" | "files" | "document" | "documents" => file_word = true,
            "folder" | "folders" | "directory" | "directories" | "dir" | "dirs" | "subfolder" | "subfolders" | "desktop" => folder_word = true,
            _ => {}
        }
    }
    if folder_word {
        return false;
    }
    if file_word {
        return true;
    }
    let name = str_param(&res.params, "name");
    if !name.is_empty() {
        let clean = clean_entry_name(&name);
        let ext = filepath_ext(&clean);
        if ext.len() > 1 {
            return true;
        }
    }
    false
}
