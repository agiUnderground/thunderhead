//! Port of `backend/internal/execution-engine/concept-space/v1/seed_download.go`.

use crate::*;
use serde_json::{Value, json};

/// seedProgramDownloads adds what downloading a program is: the distribution's
/// package fetched by the package manager without installing it (the
/// deterministic way), or — when the distribution has no usable package for
/// the program — the program's own installer from its official website, whose
/// domain is checked against Wikipedia before anything is downloaded.
///
/// A program (or a kind of program: "a video player") affords downloading; the
/// download lands as a file in the Downloads folder.
pub fn seed_program_downloads(g: &Graph) {
    if !has(g, "act.download") {
        return;
    }
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };
    if has(g, "program") {
        e("program", "act.download", REL_AFFORDS, 0.85, None);
    }
    // The ways a program is downloaded: its package from the package manager
    // (apt-get download, dnf download …) — no install, only the file — and,
    // for a program the distribution does not package, the download link on
    // its official website.
    e(
        "act.download",
        "act.run",
        REL_MEANS,
        0.85,
        Some(json!({
            "scope": "program", "host": true, "command": true, "verify": "exit",
            "note": "download the program's package with the distribution's package manager, without installing it"})),
    );
    e(
        "act.download",
        "act.click",
        REL_MEANS,
        0.6,
        Some(json!({
            "scope": "program",
            "note":  "from the program's official website (validated against Wikipedia): click the download link for this computer's architecture"})),
    );
    if has(g, "file") {
        e(
            "act.download",
            "file",
            REL_CAUSES,
            0.9,
            Some(json!({"note": "the package or installer lands in the Downloads folder"})),
        );
    }
    // What a downloaded installer is: a file in Downloads, ready to install.
    if !has(g, "package.download") {
        g.add_concept(&Concept {
            id: "package.download".into(),
            name: "downloaded installer".into(),
            description: "a program's installer file downloaded into the Downloads folder (a .deb, .rpm, .tar.xz, .AppImage…), ready to be installed".into(),
            kind: KIND_SOFTWARE.into(),
            aliases: split_aliases("downloaded installer,downloaded package,package file,downloaded file"),
            ..Default::default()
        });
        if has(g, "file") {
            e("package.download", "file", REL_IS_A, 0.95, None);
        }
        if has(g, "place.downloads") {
            e(
                "package.download",
                "place.downloads",
                REL_LOCATED,
                0.8,
                Some(json!({"of": "place.downloads"})),
            );
        }
    }
}
