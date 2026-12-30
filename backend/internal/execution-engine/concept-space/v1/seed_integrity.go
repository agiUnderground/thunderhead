package conceptspace

// seedIntegrity adds what the concept space knows about file integrity: a
// downloaded file is checked before it is trusted — its checksum says the
// bytes are the published ones (nothing was modified), its publisher's
// signature says the checksum/file came from them. Not every file is checked:
// an important one is — the operating system's core, the kernel, decides the
// security of the whole machine, so its source is verified before it is used.
func seedIntegrity(g *Graph) {
	add := func(id, name, desc, kind string, aliases ...string) *Concept {
		if c, ok := g.Get(id); ok {
			for _, a := range aliases {
				if !containsString(c.Aliases, a) {
					c.Aliases = append(c.Aliases, a)
				}
			}
			return c
		}
		c := &Concept{ID: id, Name: name, Description: desc, Kind: kind, Aliases: aliases}
		return g.AddConcept(c)
	}
	e := g.AddEdge

	// A checksum: the digest of a file's contents (a hash), published by the
	// maker next to the file (or in a list of them) so the receiver computes
	// the same digest and knows nothing changed in transit.
	add("checksum", "checksum", "a hash of a file's contents (md5, sha1, sha256, sha512) used to check the file was not modified", KindAbstract,
		"checksum", "hash", "digest", "sha256", "sha256sum", "sha256sums", "sha512", "sha1", "md5", "checksums")
	add("checksum-file", "checksum file", "a file listing the checksums of the files of a release (sha256sums, SHA256SUMS, .sha256)", KindDesktop,
		"checksum file", "checksums file", "checksum list", "sha256sums.asc", "sha256sums.txt", "SHA256SUMS", ".sha256")
	add("signature", "signature", "a cryptographic signature a publisher makes over a file, proving who made it (PGP, GPG)", KindAbstract,
		"signature", "pgp signature", "gpg signature", "cryptographic signature", "pgp", "gpg", "signed")
	add("signature-file", "signature file", "a detached signature file next to the file it signs (.sign, .asc, .sig)", KindDesktop,
		"signature file", ".sign", ".asc", ".sig", "pgp signature file")
	add("signing-key", "signing key", "the publisher's public key a signature is checked against (its keyring)", KindAbstract,
		"public key", "signing key", "pgp key", "gpg key", "keyring", "keyid")
	add("state.verified", "verified", "checked against the published checksum and signature: the file is what it claims to be", KindAbstract,
		"verified", "checked", "authentic", "valid signature")
	add("state.tampered", "tampered", "the checksum or signature does not match: the file is not what was published", KindAbstract,
		"tampered", "corrupted", "modified", "checksum mismatch", "bad signature")

	e("checksum", "information", RelIsA, 0.9, nil)
	e("signature", "information", RelIsA, 0.9, nil)
	e("checksum-file", "file", RelIsA, 0.9, nil)
	e("signature-file", "file", RelIsA, 0.9, nil)
	e("state.verified", "state", RelIsA, 0.9, nil)
	e("state.tampered", "state", RelIsA, 0.9, nil)

	// Every file has a checksum and may be signed by its publisher; a
	// signature is checked against the signer's public key.
	e("file", "checksum", RelHasPart, 0.6, map[string]any{"optional": true, "note": "the digest of the file's contents"})
	e("file", "signature", RelHasPart, 0.6, map[string]any{"optional": true, "note": "the publisher's signature over the file"})
	e("signature", "signing-key", RelRequires, 0.9, map[string]any{"optional": true, "note": "a signature is checked against the public key of its signer"})
	e("signature-file", "signature", RelShows, 0.9, nil)
	e("checksum-file", "checksum", RelShows, 0.9, nil)
	e("checksum", "act.verify", RelAffords, 0.85, nil)
	e("signature", "act.verify", RelAffords, 0.9, nil)
	e("signature-file", "act.verify", RelAffords, 0.85, nil)
	e("file", "act.verify", RelAffords, 0.6, nil)

	// The ways a person checks them: the digest computed with sha256sum and
	// compared, the signature checked with gpg against the signer's key.
	e("checksum", "command", RelDoneBy, 0.8, map[string]any{
		"cmd": "sha256sum {file}", "action": "act.verify", "requires": "",
		"note": "compute the file's sha256 digest and compare it with the published checksum"})
	e("signature", "command", RelDoneBy, 0.8, map[string]any{
		"cmd": "gpg --verify {signature} {file}", "action": "act.verify", "requires": "",
		"note": "check the publisher's signature against their public key"})
	e("act.verify", "act.run", RelMeans, 0.8, map[string]any{"scope": "file", "host": true, "command": true, "verify": "exit",
		"note": "check the file's checksum and signature with its tools"})

	// A verified file is trusted; a bad checksum means it was modified.
	e("act.verify", "state.verified", RelCauses, 0.9, map[string]any{"note": "a matching checksum and good signature"})
	e("state.tampered", "file", RelExcludes, 0.9, nil)

	// What is important: the operating system's core. A kernel decides the
	// security of the whole machine — its source is verified (checksum and
	// signature) after it is downloaded, before it is unpacked or used.
	for _, id := range []string{"os.kernel", "linux"} {
		if c, ok := g.Get(id); ok {
			if c.Attributes == nil {
				c.Attributes = map[string]any{}
			}
			c.Attributes["verify"] = "checksum+signature"
			c.Attributes["note"] = "the operating system's core: its files are checked (checksum, signature) before they are used"
		}
	}
}
