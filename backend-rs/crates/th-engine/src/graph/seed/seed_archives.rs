//! Port of `backend/internal/execution-engine/concept-space/v1/seed_archives.go`.

use crate::*;
use serde_json::{Value, json};
use std::sync::Arc;

/// seedArchives adds what archives are on this computer and how they are
/// unpacked: the archive formats a download comes in (a tarball, a zip, a
/// .deb, 7z, rar, a single compressed file), that an archive affords unpacking
/// and packing, and the way to reach act.extract — the shell's own tools
/// (tar -xf for a tarball, unzip for a zip, dpkg-deb -x for a .deb) run at the
/// terminal, since a desktop's archive manager is often not installed and a
/// server has none at all.
pub fn seed_archives(g: &Graph) {
    let addc = |id: &str, name: &str, desc: &str, kind: &str, opts: &[ConceptOpt]| -> Arc<Concept> {
        if let Some(c) = g.concept(id) {
            return c;
        }
        add_concept(g, id, name, desc, kind, opts)
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        if !has(g, from) || !has(g, to) {
            return;
        }
        add_edge(g, from, to, relation, p, meta);
    };

    // The archive formats: each is a kind of archive, with its own suffix
    // names ("tar.gz", "zip file"…) so a request names the kind it means.
    let formats = [
        ("file.archive.tar", "tarball", "tarball,tarball file,tar archive,tar file,tar.gz,tar.xz,tar.bz2,tgz,txz,tbz2,tar download"),
        ("file.archive.zip", "zip archive", "zip archive,zip file,zip download,zip folder"),
        ("file.archive.deb", "Debian package", "deb package,deb file,debian package,debian installer file"),
        ("file.archive.sevenz", "7z archive", "7z archive,seven zip,7-zip archive,7z file"),
        ("file.archive.rar", "RAR archive", "rar archive,rar file"),
        ("file.archive.gz", "compressed file", "gzip file,gz file,gzipped file,compressed single file"),
    ];
    for &(id, name, alias) in &formats {
        addc(
            id,
            name,
            &format!("a kind of archive: {name}"),
            KIND_SOFTWARE,
            &[aliases(split_comma(alias)), taskable()],
        );
        e(id, "file.archive", REL_IS_A, 0.95, None);
        e(id, "act.extract", REL_AFFORDS, 0.8, None);
    }
    // An archive is a thing a person extracts files from, and packs files
    // into: the actions the archive affords.
    e("file.archive", "act.extract", REL_AFFORDS, 0.9, None);
    e("file.archive", "act.compress", REL_AFFORDS, 0.85, None);

    // The tools that do the work, as knowledge (checked for being installed).
    let tools = [
        ("tool.tar", "tar", "tar,gnu tar", "tar"),
        ("tool.unzip", "unzip", "unzip,info-zip", "unzip"),
        ("tool.dpkg-deb", "dpkg-deb", "dpkg-deb,dpkg", "dpkg-deb"),
        ("tool.7z", "7-Zip", "7z,7za,7zr,p7zip", "7z"),
        ("tool.unrar", "unrar", "unrar", "unrar"),
    ];
    for &(id, name, alias, tool_cmd) in &tools {
        addc(
            id,
            name,
            "a command-line archive tool",
            KIND_SOFTWARE,
            &[aliases(split_comma(alias)), attr("command", tool_cmd)],
        );
        e(id, "command", REL_IS_A, 0.9, None);
        e(id, "program", REL_IS_A, 0.9, None);
    }
    // The ways to unpack an archive: the shell's tools at the terminal. The
    // archive step types them at the visible terminal's prompt (tar -xf for
    // a tarball, unzip for a zip, dpkg-deb -x for a .deb) and checks the
    // files on disk; the way is recorded here so the concept space knows the
    // goal is reachable and with what.
    e("act.extract", "act.run", REL_MEANS, 0.9, Some(json!({ "scope": "file.archive", "host": true, "command": true, "verify": "exit", "note": "unpack the archive at the shell prompt: tar -xf <archive> -C <folder> for a tarball, unzip -o <archive> -d <folder> for a zip, dpkg-deb -x <archive> <folder> for a .deb; then check the files are there", })));
    e("act.extract", "tool.tar", REL_MEANS, 0.85, Some(json!({"scope": "file.archive.tar", "note": "tar -xf unpacks a tarball (tar, tar.gz, tar.xz, tar.bz2)"})));
    e("act.extract", "tool.unzip", REL_MEANS, 0.85, Some(json!({"scope": "file.archive.zip", "note": "unzip unpacks a zip (python3 -m zipfile -e when unzip is not installed)"})));
    e("act.extract", "tool.dpkg-deb", REL_MEANS, 0.85, Some(json!({"scope": "file.archive.deb", "note": "dpkg-deb -x unpacks a .deb into a folder without installing it"})));
    e("act.extract", "tool.7z", REL_MEANS, 0.6, Some(json!({"scope": "file.archive.sevenz", "note": "7z x unpacks a .7z"})));
    e("act.compress", "act.run", REL_MEANS, 0.85, Some(json!({ "scope": "file.archive", "host": true, "command": true, "verify": "exit", "note": "pack files into an archive at the shell prompt: tar -czf <archive> <files> or zip -r <archive> <folder>", })));
    e("act.compress", "tool.tar", REL_MEANS, 0.8, Some(json!({"scope": "file.archive.tar", "note": "tar -czf packs a folder into a tarball"})));
    // The file manager knows archives too: its context menu extracts here.
    e("fn.extract-archive", "act.extract", REL_CAUSES, 0.6, Some(json!({"note": "the file manager's Extract Here entry unpacks an archive into the folder shown"})));
    e("fn.compress-files", "act.compress", REL_CAUSES, 0.6, None);
}
