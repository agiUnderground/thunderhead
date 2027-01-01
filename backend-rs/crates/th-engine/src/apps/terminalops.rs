//! More shell jobs: counting occurrences, archives and folder sizes
//! (port of `terminalops.go`).
//!
//! The GNU tools a person reaches for at a prompt:
//!   - "how many times does each host appear in hosts.txt" → `sort | uniq -c`
//!   - "extract the archive /root/x.tar.gz into /root/dst" → `tar -xzf … -C …`
//!   - "list the contents of the archive /root/x.tar.gz" → `tar -tzf …` (or `unzip -Z1`)
//!   - "how much disk space does /root/office use?" → `du -sh /root/office`

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::*;

use crate::terminalcmd::{ShellOp, ShellOpMatch};

/// Matches the verb of unpacking an archive (not the noun "archive" of a
/// request that asks for something else with it).
pub(crate) static RE_EXTRACT_VERB: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:extract|unpack|untar|unzip|decompress|unarchive)\b").expect("valid regex")
});

/// Matches a request to count how often each line (or value) appears in a
/// file: "how many times does each host appear in …", "count how many times
/// each line occurs in …", "sort and count duplicates in …".
static RE_UNIQ_COUNT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:how\s+many\s+times|times\s+each|each\s+\w+\s+appear|count\s+each|each\s+line|duplicates?|unique\s+lines|uniq|most\s+(?:frequent|common)|frequency)\b")
        .expect("valid regex")
});

/// Turns "how many times does each host appear in F" into `sort F | uniq -c`:
/// every distinct line of the file with how often it is in it.
pub(crate) fn uniq_count_op(req: &str, paths: &[String]) -> ShellOpMatch {
    let low = req.to_lowercase();
    if !RE_UNIQ_COUNT.is_match(&low) {
        return (None, String::new());
    }
    if paths.is_empty() {
        return (None, String::new());
    }
    let p = &paths[paths.len() - 1];
    let target = expand_path(p);
    if !host_exists(p) {
        return (None, format!("the file {p} is not there to count in"));
    }
    if host_dir(p) {
        return (None, String::new());
    }
    let cmd = format!("sort -- {} | uniq -c", shell_quote(&target));
    let p_owned = p.clone();
    (
        Some(ShellOp {
            cmd,
            what: format!("counting how many times each line appears in {p}"),
            read_out: true,
            message: Some(Box::new(move |out: &str| {
                let counts = parse_uniq_counts(out);
                if counts.is_empty() {
                    return format!("{p_owned} has no lines to count");
                }
                format!(
                    "in {p_owned} each line and how many times it appears: {}",
                    counts.join(", ")
                )
            })),
            ..Default::default()
        }),
        String::new(),
    )
}

/// Turns `uniq -c` output ("      3 server1") into "server1 (3)" items, most
/// frequent first as printed.
pub(crate) fn parse_uniq_counts(out: &str) -> Vec<String> {
    let mut items = Vec::new();
    for ln in out.split('\n') {
        let ln = ln.trim();
        if ln.is_empty() {
            continue;
        }
        let Some(i) = ln.find(|c| c == ' ' || c == '\t') else {
            continue;
        };
        let Ok(n) = ln[..i].trim().parse::<i32>() else {
            continue;
        };
        let val = ln[i..].trim();
        if val.is_empty() {
            continue;
        }
        items.push(format!("{val} ({n})"));
    }
    items
}

/// Reports whether a path names a tar (possibly compressed) or zip archive
/// by its suffix.
pub(crate) fn is_archive_file(path: &str) -> bool {
    let l = path.to_lowercase();
    [
        ".zip", ".jar", ".tar", ".tar.gz", ".tgz", ".tar.bz2", ".tbz2", ".tar.xz", ".txz",
        ".tar.zst", ".7z", ".rar", ".deb", ".gz", ".xz", ".bz2",
    ]
    .iter()
    .any(|suf| l.ends_with(suf))
}

/// Lists an archive's entries: tar's own listing or unzip's.
pub(crate) fn archive_list_cmd(target: &str) -> String {
    let l = target.to_lowercase();
    let q = shell_quote(target);
    if l.ends_with(".zip") || l.ends_with(".jar") {
        format!("unzip -Z1 {q} 2>/dev/null || unzip -l {q}")
    } else if l.ends_with(".tar.gz") || l.ends_with(".tgz") {
        format!("tar -tzf {q}")
    } else if l.ends_with(".tar.bz2") || l.ends_with(".tbz2") {
        format!("tar -tjf {q}")
    } else if l.ends_with(".tar.xz") || l.ends_with(".txz") {
        format!("tar -tJf {q}")
    } else {
        format!("tar -tf {q}")
    }
}

/// Reads the entries of an archive instead of its bytes: a tar/zip is not
/// text, so "list the contents of /root/x.tar.gz" runs tar -t (or unzip) and
/// names what is inside.
pub(crate) fn archive_list_op(low: &str, p: &str, target: &str) -> ShellOpMatch {
    if !is_archive_file(target) {
        return (None, String::new());
    }
    let wants_list = low.contains("list")
        || low.contains("contents")
        || low.contains("content")
        || low.contains("entries")
        || low.contains("inside")
        || low.contains("files in")
        || low.contains("what is in")
        || low.contains("archive");
    if !wants_list {
        return (None, String::new());
    }
    let cmd = archive_list_cmd(target);
    let p_owned = p.to_string();
    (
        Some(ShellOp {
            cmd,
            what: format!("listing the archive {p}"),
            read_out: true,
            message: Some(Box::new(move |out: &str| {
                let mut names: Vec<String> = Vec::new();
                for ln in out.split('\n') {
                    let ln = ln.trim();
                    if ln.is_empty()
                        || ln.starts_with("Archive:")
                        || ln.starts_with("Length ")
                        || ln.starts_with("---------")
                        || ln.ends_with("files")
                    {
                        continue;
                    }
                    names.push(ln.to_string());
                }
                if names.is_empty() {
                    return format!("the archive {p_owned} has no entries");
                }
                format!("the archive {p_owned} contains: {}", names.join(", "))
            })),
            ..Default::default()
        }),
        String::new(),
    )
}

/// Unpacks a named archive into a folder ("extract the archive
/// /root/x.tar.gz into /root/dst"): tar -xf / unzip -d typed in the
/// terminal, and the files appearing in the folder is the proof. A request
/// that names no path ("unpack the downloaded archive") is left to the
/// artifact step.
pub(crate) fn extract_op(req: &str, low: &str, paths: &[String]) -> ShellOpMatch {
    let _ = req;
    if !RE_EXTRACT_VERB.is_match(low) {
        return (None, String::new());
    }
    if paths.is_empty() {
        return (None, String::new());
    }
    // A folder named as the place to unpack into ("extract the downloaded
    // zip to /root/out") is the destination, not the archive: the archive is
    // named by state ("downloaded") and the artifact step unpacks it there.
    if paths.len() == 1 && host_dir(&paths[0]) && (low.contains(" to ") || low.contains(" into ")) {
        return (None, String::new());
    }
    let src = &paths[0];
    if !host_exists(src) {
        return (None, format!("the archive {src} is not there to extract"));
    }
    if host_dir(src) {
        return (
            None,
            format!("{src} is a folder, not an archive: nothing to extract"),
        );
    }
    if !is_archive_file(src) {
        return (
            None,
            format!("{src} is not an archive (not a tar or a zip): nothing to extract"),
        );
    }
    let mut dst = parent_dir(&expand_path(src));
    if paths.len() >= 2 {
        dst = expand_path(&paths[paths.len() - 1]);
        let is_dir = std::fs::metadata(&dst).map(|m| m.is_dir()).unwrap_or(false);
        if !is_dir {
            return (
                None,
                format!("the folder {dst} is not there to extract into"),
            );
        }
    } else if archive_top_dir(&expand_path(src)).is_empty() {
        // No destination named: a tarball carrying its own top folder
        // unpacks next to the archive into it; loose files (a zip, a .deb)
        // go into a folder named after the archive.
        dst = join_path(&dst, &archive_stem(&go_base_name(&expand_path(src))));
    }
    let before: BTreeSet<String> = dir_entries(&dst);
    let (cmd, mut why) = archive_unpack_line(&expand_path(src), &dst);
    if cmd.is_empty() {
        if why.is_empty() {
            why = "no tool to unpack it is installed".to_string();
        }
        return (None, format!("{src} cannot be unpacked: {why}"));
    }
    let mut src_name = src.clone();
    if !src_name.starts_with('/') && !src_name.starts_with('~') {
        src_name = format!("{dst}/{}", go_base_name(src));
    }
    let before_check = before.clone();
    let dst_check = dst.clone();
    let before_msg = before.clone();
    let dst_msg = dst.clone();
    let src_msg = src_name.clone();
    (
        Some(ShellOp {
            cmd,
            what: format!("extracting {src_name} into {dst}"),
            read_out: true,
            check: Some(Box::new(move || {
                let now: BTreeSet<String> = dir_entries(&dst_check);
                now.iter().any(|k| !before_check.contains(k))
            })),
            message: Some(Box::new(move |_out: &str| {
                let now: BTreeSet<String> = dir_entries(&dst_msg);
                let mut added: Vec<String> = now
                    .iter()
                    .filter(|k| !before_msg.contains(*k))
                    .cloned()
                    .collect();
                if added.is_empty() {
                    added = expected_names(&dst_msg, false);
                }
                if added.is_empty() {
                    return format!(
                        "extracted {src_msg} into {dst_msg} (the folder is still empty)"
                    );
                }
                format!(
                    "extracted {src_msg} into {dst_msg}: {} is there now ({dst_msg})",
                    added.join(", ")
                )
            })),
            ..Default::default()
        }),
        String::new(),
    )
}

/// Answers "how much disk space does FOLDER use?" (du -sh) — the folder's own
/// size, not the whole disk's free space (df): the df answer is for "how much
/// disk space is free?".
pub(crate) fn du_question_op(low: &str, paths: &[String]) -> Option<ShellOp> {
    if paths.is_empty() {
        return None;
    }
    let asks_usage = low.contains("use")
        || low.contains("uses")
        || low.contains("taking")
        || low.contains("takes")
        || low.contains("how big")
        || low.contains("size of")
        || low.contains("how large");
    if !asks_usage {
        return None;
    }
    let about_disk = low.contains("disk")
        || low.contains("space")
        || low.contains("storage")
        || low.contains("how big")
        || low.contains("size")
        || low.contains("how large");
    if !about_disk {
        return None;
    }
    let p = &paths[paths.len() - 1];
    if !host_exists(p) {
        return None;
    }
    let target = expand_path(p);
    let p_owned = p.clone();
    Some(ShellOp {
        cmd: format!("du -sh -- {}", shell_quote(&target)),
        what: format!("asking how much disk space {p} uses"),
        read_out: true,
        message: Some(Box::new(move |out: &str| {
            let line = first_line(out);
            let mut size = line.clone();
            if let Some(i) = line.find(|c| c == ' ' || c == '\t') {
                if i > 0 {
                    size = line[..i].trim().to_string();
                }
            }
            if size.is_empty() {
                return format!("{p_owned} does not use any disk space (du printed nothing)");
            }
            format!("{p_owned} uses {size} on disk")
        })),
        ..Default::default()
    })
}

/// Go's `filepath.Dir` for the paths the terminal layer handles.
pub(crate) fn parent_dir(path: &str) -> String {
    let cleaned = clean_go_path(path);
    match cleaned.rfind('/') {
        None => ".".to_string(),
        Some(0) => "/".to_string(),
        Some(i) => cleaned[..i].to_string(),
    }
}

/// Lexical path cleaning matching Go's `filepath.Clean`.
pub(crate) fn clean_go_path(p: &str) -> String {
    if p.is_empty() {
        return ".".to_string();
    }
    let rooted = p.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => match parts.last() {
                Some(&last) if last != ".." => {
                    parts.pop();
                }
                Some(_) => {
                    if !rooted {
                        parts.push("..");
                    }
                }
                None => {
                    if !rooted {
                        parts.push("..");
                    }
                }
            },
            s => parts.push(s),
        }
    }
    let joined = parts.join("/");
    if rooted {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

/// Go's `filepath.Join` (empty elements ignored, result cleaned, all-empty "").
pub(crate) fn join_path(a: &str, b: &str) -> String {
    let parts: Vec<&str> = [a, b].iter().copied().filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return String::new();
    }
    clean_go_path(&parts.join("/"))
}

/// Go's `filepath.Base`.
pub(crate) fn go_base_name(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    match trimmed.rfind('/') {
        Some(i) => trimmed[i + 1..].to_string(),
        None => trimmed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_uniq_counts_formats_count_then_value() {
        let out = "      3 server1\n      1 server2\n\n  no-count\n      2 two words\n";
        assert_eq!(
            parse_uniq_counts(out),
            vec!["server1 (3)", "server2 (1)", "two words (2)"]
        );
        assert!(parse_uniq_counts("").is_empty());
    }

    #[test]
    fn archive_suffixes_and_commands() {
        for p in [
            "/a/x.zip",
            "/a/x.tar.gz",
            "/a/x.tgz",
            "/a/x.tar",
            "/a/x.deb",
            "/a/x.7z",
        ] {
            assert!(is_archive_file(p), "{p} should be an archive");
        }
        for p in ["/a/x.txt", "/a/x.tar.gz.bak", "/a/x"] {
            assert!(!is_archive_file(p), "{p} is not an archive");
        }
        assert_eq!(
            archive_list_cmd("/r/x.zip"),
            "unzip -Z1 '/r/x.zip' 2>/dev/null || unzip -l '/r/x.zip'"
        );
        assert_eq!(archive_list_cmd("/r/x.tar.gz"), "tar -tzf '/r/x.tar.gz'");
        assert_eq!(archive_list_cmd("/r/x.tar.bz2"), "tar -tjf '/r/x.tar.bz2'");
        assert_eq!(archive_list_cmd("/r/x.txz"), "tar -tJf '/r/x.txz'");
        assert_eq!(archive_list_cmd("/r/x.rar"), "tar -tf '/r/x.rar'");
    }

    #[test]
    fn archive_list_op_needs_an_archive_and_a_listing_word() {
        let (op, why) = archive_list_op(
            "list the contents of /r/x.tar.gz",
            "/r/x.tar.gz",
            "/r/x.tar.gz",
        );
        let op = op.expect("op");
        assert_eq!(op.cmd, "tar -tzf '/r/x.tar.gz'");
        assert_eq!(op.what, "listing the archive /r/x.tar.gz");
        assert!(why.is_empty());
        assert!(op.read_out);
        let msg = (op.message.unwrap())("a.txt\nb.txt\n");
        assert_eq!(msg, "the archive /r/x.tar.gz contains: a.txt, b.txt");
        // An archive with no entries says so.
        let (op, _) = archive_list_op("list /r/x.tar.gz", "/r/x.tar.gz", "/r/x.tar.gz");
        assert_eq!(
            (op.unwrap().message.unwrap())(""),
            "the archive /r/x.tar.gz has no entries"
        );
        // Not an archive, or not a listing request.
        let (op, _) = archive_list_op("list /r/x.txt", "/r/x.txt", "/r/x.txt");
        assert!(op.is_none());
        let (op, _) = archive_list_op("read /r/x.tar.gz", "/r/x.tar.gz", "/r/x.tar.gz");
        assert!(op.is_none());
    }
}

/// The wd2_fixes_test.go cases of the archive / disk / uniq shell operations.
#[cfg(test)]
mod wd2_terminalops_tests {
    use super::*;

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("th-wd2-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("temp dir");
        d
    }

    /// "how many times does each host appear in F": sort | uniq -c, and the
    /// answer counts each line; "count the .txt files in DIR" is still the file
    /// count.
    ///
    /// Go: `TestUniqCountOpSortsAndCounts` (wd2_fixes_test.go).
    #[test]
    fn uniq_count_op_sorts_and_counts() {
        let dir = temp_dir("uniq");
        let f = dir.join("hosts.txt");
        std::fs::write(&f, "server1\nserver2\nserver1\nserver3\nserver2\nserver1\n")
            .expect("write");
        let fs = f.to_string_lossy().into_owned();
        let req = format!("how many times does each host appear in {fs}");
        let (op, why) = uniq_count_op(&req, &crate::terminalcmd::paths_in(&req));
        assert!(why.is_empty(), "uniqCountOp why = {why:?}");
        let op = op.expect("uniqCountOp");
        assert!(
            op.cmd.contains("sort --") && op.cmd.contains("| uniq -c"),
            "uniq count command = {:?}, want sort | uniq -c",
            op.cmd
        );
        let msg =
            (op.message.expect("message"))("      3 server1\n      2 server2\n      1 server3\n");
        assert!(
            msg.contains("server1 (3)") && msg.contains("server2 (2)"),
            "uniq count message = {msg:?}"
        );
        // "count the .txt files in DIR" is still the file count, not uniq.
        let req = format!("count the .txt files in {}", dir.to_string_lossy());
        let (op, _) = uniq_count_op(&req, &crate::terminalcmd::paths_in(&req));
        assert!(op.is_none(), "uniqCountOp took the file-count request");
        // countOp still handles the file count.
        let (op, _) = crate::terminalcmd::count_op(&req, &crate::terminalcmd::paths_in(&req));
        let op = op.expect("countOp");
        assert!(
            op.cmd.contains("wc -l"),
            "countOp = {:?}, want a wc -l of files",
            op.cmd
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Extract and compress commands: the noun "archive" of an extract request
    /// must not compress anything.
    ///
    /// Go: `TestExtractAndCompressOps` (wd2_fixes_test.go).
    #[test]
    fn extract_and_compress_ops() {
        // Not "extract" in the tag: the temp path is part of the request, and
        // the word "extract" in it is the unpack verb (Go's t.TempDir path is
        // one long word).
        let dir = temp_dir("arch");
        let archive = dir.join("logs.tar.gz");
        std::fs::write(&archive, b"x").expect("write");
        let dst = dir.join("drafts");
        std::fs::create_dir_all(&dst).expect("dst");
        let req = format!(
            "extract the archive {} into {}",
            archive.to_string_lossy(),
            dst.to_string_lossy()
        );
        let low = req.to_lowercase();
        let paths = crate::terminalcmd::paths_in(&req);
        let (op, why) = extract_op(&req, &low, &paths);
        assert!(why.is_empty(), "extractOp why = {why:?}");
        let op = op.expect("extractOp");
        assert!(
            op.cmd.contains("tar -xf") && op.cmd.contains("-C "),
            "extract command = {:?}, want tar -xf … -C …",
            op.cmd
        );
        // The noun "archive" of the extract request must not compress anything.
        let (cop, _) = crate::terminalcmd::compress_op(&low, &paths);
        assert!(cop.is_none(), "compressOp took an extract request");
        // A real compress request still compresses.
        let src = dir.join("logs");
        std::fs::create_dir_all(&src).expect("src");
        let creq = format!(
            "compress the folder {} into {}",
            src.to_string_lossy(),
            dir.join("out.tar.gz").to_string_lossy()
        );
        let (cop, _) = crate::terminalcmd::compress_op(
            &creq.to_lowercase(),
            &crate::terminalcmd::paths_in(&creq),
        );
        let cop = cop.expect("compressOp");
        assert!(
            cop.cmd.contains("tar -czf"),
            "compressOp = {:?}, want tar -czf",
            cop.cmd
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Listing an archive's entries reads them out; a text file is not listed as
    /// an archive even with the word "archive".
    ///
    /// Go: `TestArchiveListOpListsEntries` (wd2_fixes_test.go).
    #[test]
    fn archive_list_op_lists_entries() {
        let dir = temp_dir("archive-list");
        let archive = dir.join("logs.tar.gz");
        std::fs::write(&archive, b"x").expect("write");
        let low = format!(
            "list the contents of the archive {}",
            archive.to_string_lossy()
        )
        .to_lowercase();
        let (op, why) =
            archive_list_op(&low, &archive.to_string_lossy(), &archive.to_string_lossy());
        assert!(why.is_empty(), "archiveListOp why = {why:?}");
        let op = op.expect("archiveListOp");
        assert!(
            op.cmd.contains("tar -tzf"),
            "archive list command = {:?}, want tar -tzf",
            op.cmd
        );
        let msg = (op.message.expect("message"))("app.log\nnotes.txt\n");
        assert!(
            msg.contains("app.log") && msg.contains("notes.txt"),
            "archive list message = {msg:?}"
        );
        let txt = dir.join("a.txt");
        let (op, _) = archive_list_op(
            &format!("read the file {}", txt.to_string_lossy()),
            "a.txt",
            &txt.to_string_lossy(),
        );
        assert!(op.is_none(), "archiveListOp took a text file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// "how much disk space does FOLDER use?" asks du for a folder; the
    /// free-space question stays df.
    ///
    /// Go: `TestDuQuestionOpUsesDuForAFolder` (wd2_fixes_test.go).
    #[test]
    fn du_question_op_uses_du_for_a_folder() {
        let dir = temp_dir("du");
        let ds = dir.to_string_lossy().into_owned();
        let req = format!("how much disk space does {ds} use?");
        let op = du_question_op(&req.to_lowercase(), &crate::terminalcmd::paths_in(&req))
            .expect("duQuestionOp");
        assert!(
            op.cmd.contains("du -sh") && op.cmd.contains(&ds),
            "du command = {:?}",
            op.cmd
        );
        let msg = (op.message.expect("message"))(&format!("84M\t{ds}\n"));
        assert!(msg.contains("84M"), "du message = {msg:?}");
        assert!(
            du_question_op("how much disk space is free?", &[]).is_none(),
            "duQuestionOp took the free-space question"
        );
        let op = crate::terminalcmd::shell_question_op("how much disk space is free?")
            .expect("shellQuestionOp");
        assert_eq!(op.cmd, "df -h /");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Go: `r5d_fixes_test.go` — two archives in Downloads and "unpack downloaded
/// archive" (no archive named): the newest is unpacked and the choice is
/// stated — the detail names the archive taken and the others that were
/// there.
#[cfg(test)]
mod r5d_unpack_tests {
    use super::*;
    use crate::apps::terminalfs::test_harness::{
        FakeFsDesktop, TempDir as HarnessTemp, TextDrawer, runner,
    };
    use crate::test_support::ENV_LOCK;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    // ---- minimal archive writers (no tar/flate crate in th-engine) ---------

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                if crc & 1 != 0 {
                    crc = (crc >> 1) ^ 0xedb8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    /// A gzip stream of stored (uncompressed) deflate blocks.
    fn gzip_store(data: &[u8]) -> Vec<u8> {
        let mut out: Vec<u8> = vec![0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0x03];
        let mut i = 0usize;
        loop {
            let chunk = (data.len() - i).min(65535);
            let last = i + chunk == data.len();
            out.push(if last { 0x01 } else { 0x00 });
            out.extend_from_slice(&(chunk as u16).to_le_bytes());
            out.extend_from_slice(&(!(chunk as u16)).to_le_bytes());
            out.extend_from_slice(&data[i..i + chunk]);
            i += chunk;
            if last {
                break;
            }
        }
        out.extend_from_slice(&crc32(data).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out
    }

    fn tar_header(name: &str, size: usize) -> [u8; 512] {
        let mut h = [0u8; 512];
        let put = |h: &mut [u8; 512], off: usize, s: &[u8]| {
            let n = s.len().min(512 - off);
            h[off..off + n].copy_from_slice(&s[..n]);
        };
        put(&mut h, 0, name.as_bytes());
        put(&mut h, 100, b"0000644\0");
        put(&mut h, 108, b"0000000\0");
        put(&mut h, 116, b"0000000\0");
        put(&mut h, 124, format!("{size:011o}\0").as_bytes());
        put(&mut h, 136, b"00000000000\0");
        h[148..156].copy_from_slice(b"        ");
        h[156] = b'0';
        put(&mut h, 257, b"ustar\0");
        put(&mut h, 263, b"00");
        let sum: u32 = h.iter().map(|&b| b as u32).sum();
        put(&mut h, 148, format!("{sum:06o}\0 ").as_bytes());
        h
    }

    fn write_tar_gz(path: &str, files: &[(&str, &str)]) {
        if let Some(p) = Path::new(path).parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let mut tar: Vec<u8> = Vec::new();
        for (name, body) in files {
            tar.extend_from_slice(&tar_header(name, body.len()));
            tar.extend_from_slice(body.as_bytes());
            let pad = (512 - body.len() % 512) % 512;
            tar.extend(std::iter::repeat_n(0u8, pad));
        }
        tar.extend(std::iter::repeat_n(0u8, 1024));
        std::fs::write(path, gzip_store(&tar)).expect("write tar.gz");
    }

    /// A zip archive with stored (uncompressed) entries.
    fn write_zip(path: &str, files: &[(&str, &str)]) {
        if let Some(p) = Path::new(path).parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let mut out: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        for (name, body) in files {
            let data = body.as_bytes();
            let crc = crc32(data);
            let offset = out.len() as u32;
            let name_bytes = name.as_bytes();
            // local file header
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // method: stored
            out.extend_from_slice(&0u16.to_le_bytes()); // time
            out.extend_from_slice(&0u16.to_le_bytes()); // date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(data);
            // central directory entry
            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // flags
            central.extend_from_slice(&0u16.to_le_bytes()); // method
            central.extend_from_slice(&0u16.to_le_bytes()); // time
            central.extend_from_slice(&0u16.to_le_bytes()); // date
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // extra
            central.extend_from_slice(&0u16.to_le_bytes()); // comment
            central.extend_from_slice(&0u16.to_le_bytes()); // disk
            central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }
        let cd_offset = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        std::fs::write(path, out).expect("write zip");
    }

    fn desktop(home: &str) -> Arc<Mutex<FakeFsDesktop>> {
        FakeFsDesktop::new(
            home,
            TextDrawer::new().expect("a monospace test font (DejaVuSansMono or LiberationMono)"),
        )
    }

    fn with_d<T>(d: &Arc<Mutex<FakeFsDesktop>>, f: impl FnOnce(&mut FakeFsDesktop) -> T) -> T {
        let mut g = d.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut g)
    }

    struct HomeGuard(Option<std::ffi::OsString>);

    impl HomeGuard {
        fn set(dir: &str) -> HomeGuard {
            let old = std::env::var_os("HOME");
            // SAFETY: the test holds ENV_LOCK while HOME is replaced.
            unsafe { std::env::set_var("HOME", dir) };
            HomeGuard(old)
        }
    }

    impl Drop for HomeGuard {
        fn drop(&mut self) {
            // SAFETY: see HomeGuard::set.
            unsafe {
                match &self.0 {
                    Some(v) => std::env::set_var("HOME", v),
                    None => std::env::remove_var("HOME"),
                }
            }
        }
    }

    /// Go: `TestR5dUnpackAmbiguousNamesTheChosenArchive`.
    #[test]
    fn r5d_unpack_ambiguous_names_the_chosen_archive() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let home = HarnessTemp::short();
        let _home_guard = HomeGuard::set(&home.s());
        let dl = home.join("Downloads");
        let old_a = home.join("Downloads/a.tar.gz");
        let new_b = home.join("Downloads/b.zip");
        write_tar_gz(&old_a, &[("from-a.txt", "a\n")]);
        write_zip(&new_b, &[("from-b.txt", "b\n")]);
        // Make a.tar.gz the older archive (2 hours ago).
        let past = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 3600);
        let _ = filetime_set(&old_a, past);
        let s = crate::test_support::new_test_space();
        let d = desktop(&home.s());
        with_d(&d, |d| d.open_terminal(&home.s()));
        let (mut r, rep) = runner(&d, &s, "unpack downloaded archive", false);
        if let Err(e) = r.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r.episode().outcome,
            STATUS_COMPLETED,
            "outcome = {:?} ({})",
            r.episode().outcome,
            rep.detail()
        );
        let folder = home.join("Downloads/b");
        assert!(
            Path::new(&folder).join("from-b.txt").exists(),
            "b.zip (the newest) was not unpacked into {folder}: (detail {:?})",
            rep.detail()
        );
        for want in ["b.zip", "a.tar.gz", "newest of 2 archives in Downloads"] {
            assert!(
                rep.detail().contains(want),
                "detail = {:?}, want it to name {want:?}",
                rep.detail()
            );
        }
        // One archive only: no note — there is nothing ambiguous to report.
        let home2 = HarnessTemp::short();
        let _home_guard2 = HomeGuard::set(&home2.s());
        let only = home2.join("Downloads/only.tar.gz");
        write_tar_gz(&only, &[("x.txt", "x\n")]);
        let s2 = crate::test_support::new_test_space();
        let d2 = desktop(&home2.s());
        with_d(&d2, |d| d.open_terminal(&home2.s()));
        let (mut r2, rep2) = runner(&d2, &s2, "unpack downloaded archive", false);
        if let Err(e) = r2.run(&Ctx::background()) {
            panic!("run: {e}");
        }
        assert_eq!(
            r2.episode().outcome,
            STATUS_COMPLETED,
            "outcome = {:?} ({})",
            r2.episode().outcome,
            rep2.detail()
        );
        assert!(
            !rep2.detail().contains("archives in Downloads"),
            "detail = {:?}, want no ambiguity note with a single archive",
            rep2.detail()
        );
        let _ = dl;
    }

    /// Sets a file's modification time (there is no `filetime` crate; `touch -d`
    /// does it).
    fn filetime_set(path: &str, t: std::time::SystemTime) -> std::io::Result<()> {
        let dur = t
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let status = std::process::Command::new("touch")
            .args(["-d", &format!("@{dur}"), path])
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other("touch failed"))
        }
    }
}
