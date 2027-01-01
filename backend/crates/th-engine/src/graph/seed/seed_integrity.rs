//! Port of `backend/internal/execution-engine/concept-space/v1/seed_integrity.go`.

use crate::*;
use serde_json::{Value, json};
use std::sync::Arc;

/// seedIntegrity adds what checking a download's integrity is: the checksum
/// (a digest of the file's contents) and the signature (a publisher's
/// cryptographic signature over the file), the files that carry them and the
/// ways a person verifies them — and the one thing important enough to be
/// checked: an important one is — the operating system's core, the kernel,
/// decides the security of the whole machine, so its source is verified
/// before it is used.
pub fn seed_integrity(g: &Graph) {
    let add = |id: &str, name: &str, desc: &str, kind: &str, alias: &[&str]| -> Arc<Concept> {
        if let Some(c) = g.concept(id) {
            let mut c = (*c).clone();
            for a in alias {
                if !list_contains(&c.aliases, a) {
                    c.aliases.push((*a).to_string());
                }
            }
            return g.add_concept(&c);
        }
        add_concept(g, id, name, desc, kind, &[aliases(alias)])
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };

    // A checksum: the digest of a file's contents (a hash), published by the
    // maker next to the file (or in a list of them) so the receiver computes
    // the same digest and knows nothing changed in transit.
    add("checksum", "checksum", "a hash of a file's contents (md5, sha1, sha256, sha512) used to check the file was not modified", KIND_ABSTRACT, &["checksum", "hash", "digest", "sha256", "sha256sum", "sha256sums", "sha512", "sha1", "md5", "checksums"]);
    add("checksum-file", "checksum file", "a file listing the checksums of the files of a release (sha256sums, SHA256SUMS, .sha256)", KIND_DESKTOP, &["checksum file", "checksums file", "checksum list", "sha256sums.asc", "sha256sums.txt", "SHA256SUMS", ".sha256"]);
    add("signature", "signature", "a cryptographic signature a publisher makes over a file, proving who made it (PGP, GPG)", KIND_ABSTRACT, &["signature", "pgp signature", "gpg signature", "cryptographic signature", "pgp", "gpg", "signed"]);
    add("signature-file", "signature file", "a detached signature file next to the file it signs (.sign, .asc, .sig)", KIND_DESKTOP, &["signature file", ".sign", ".asc", ".sig", "pgp signature file"]);
    add("signing-key", "signing key", "the publisher's public key a signature is checked against (its keyring)", KIND_ABSTRACT, &["public key", "signing key", "pgp key", "gpg key", "keyring", "keyid"]);
    add("state.verified", "verified", "checked against the published checksum and signature: the file is what it claims to be", KIND_ABSTRACT, &["verified", "checked", "authentic", "valid signature"]);
    add("state.tampered", "tampered", "the checksum or signature does not match: the file is not what was published", KIND_ABSTRACT, &["tampered", "corrupted", "modified", "checksum mismatch", "bad signature"]);

    e("checksum", "information", REL_IS_A, 0.9, None);
    e("signature", "information", REL_IS_A, 0.9, None);
    e("checksum-file", "file", REL_IS_A, 0.9, None);
    e("signature-file", "file", REL_IS_A, 0.9, None);
    e("state.verified", "state", REL_IS_A, 0.9, None);
    e("state.tampered", "state", REL_IS_A, 0.9, None);

    // Every file has a checksum and may be signed by its publisher; a
    // signature is checked against the signer's public key.
    e("file", "checksum", REL_HAS_PART, 0.6, Some(json!({"optional": true, "note": "the digest of the file's contents"})));
    e("file", "signature", REL_HAS_PART, 0.6, Some(json!({"optional": true, "note": "the publisher's signature over the file"})));
    e("signature", "signing-key", REL_REQUIRES, 0.9, Some(json!({"optional": true, "note": "a signature is checked against the public key of its signer"})));
    e("signature-file", "signature", REL_SHOWS, 0.9, None);
    e("checksum-file", "checksum", REL_SHOWS, 0.9, None);
    e("checksum", "act.verify", REL_AFFORDS, 0.85, None);
    e("signature", "act.verify", REL_AFFORDS, 0.9, None);
    e("signature-file", "act.verify", REL_AFFORDS, 0.85, None);
    e("file", "act.verify", REL_AFFORDS, 0.6, None);

    // The ways a person checks them: the digest computed with sha256sum and
    // compared, the signature checked with gpg against the signer's key.
    e("checksum", "command", REL_DONE_BY, 0.8, Some(json!({ "cmd": "sha256sum {file}", "action": "act.verify", "requires": "", "note": "compute the file's sha256 digest and compare it with the published checksum"})));
    e("signature", "command", REL_DONE_BY, 0.8, Some(json!({ "cmd": "gpg --verify {signature} {file}", "action": "act.verify", "requires": "", "note": "check the publisher's signature against their public key"})));
    e("act.verify", "act.run", REL_MEANS, 0.8, Some(json!({"scope": "file", "host": true, "command": true, "verify": "exit", "note": "check the file's checksum and signature with its tools"})));

    // A verified file is trusted; a bad checksum means it was modified.
    e("act.verify", "state.verified", REL_CAUSES, 0.9, Some(json!({"note": "a matching checksum and good signature"})));
    e("state.tampered", "file", REL_EXCLUDES, 0.9, None);
    for id in ["os.kernel", "linux"] {
        with_concept(g, id, |c| {
            c.attributes.insert("verify".into(), json!("checksum+signature"));
            c.attributes.insert(
                "note".into(),
                json!("the operating system's core: its files are checked (checksum, signature) before they are used"),
            );
        });
    }
}
