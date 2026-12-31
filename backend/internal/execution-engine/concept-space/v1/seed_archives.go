package conceptspace

import "strings"

// seedArchives adds what archives are on this computer and how they are
// unpacked: the archive formats a download comes in (a tarball, a zip, a
// .deb, 7z, rar, a single compressed file), that an archive affords unpacking
// and packing, and the way to reach act.extract — the shell's own tools
// (tar -xf for a tarball, unzip for a zip, dpkg-deb -x for a .deb) run at the
// terminal, since a desktop's archive manager is often not installed and a
// server has none at all.
func seedArchives(g *Graph) {
	addc := func(id, name, desc, kind string, opts ...conceptOpt) *Concept {
		if c, ok := g.Get(id); ok {
			return c
		}
		c := &Concept{ID: id, Name: name, Description: desc, Kind: kind}
		for _, o := range opts {
			o(c)
		}
		return g.AddConcept(c)
	}
	e := func(from, to, relation string, p float64, meta map[string]any) {
		if _, ok := g.Get(from); !ok {
			return
		}
		if _, ok := g.Get(to); !ok {
			return
		}
		g.AddEdge(from, to, relation, p, meta)
	}

	// The archive formats: each is a kind of archive, with its own suffix
	// names ("tar.gz", "zip file"…) so a request names the kind it means.
	formats := []struct{ id, name, alias string }{
		{"file.archive.tar", "tarball", "tarball,tarball file,tar archive,tar file,tar.gz,tar.xz,tar.bz2,tgz,txz,tbz2,tar download"},
		{"file.archive.zip", "zip archive", "zip archive,zip file,zip download,zip folder"},
		{"file.archive.deb", "Debian package", "deb package,deb file,debian package,debian installer file"},
		{"file.archive.sevenz", "7z archive", "7z archive,seven zip,7-zip archive,7z file"},
		{"file.archive.rar", "RAR archive", "rar archive,rar file"},
		{"file.archive.gz", "compressed file", "gzip file,gz file,gzipped file,compressed single file"},
	}
	for _, f := range formats {
		addc(f.id, f.name, "a kind of archive: "+f.name, KindSoftware, aliases(strings.Split(f.alias, ",")...), taskable())
		e(f.id, "file.archive", RelIsA, 0.95, nil)
		e(f.id, "act.extract", RelAffords, 0.8, nil)
	}
	// An archive is a thing a person extracts files from, and packs files
	// into: the actions the archive affords.
	e("file.archive", "act.extract", RelAffords, 0.9, nil)
	e("file.archive", "act.compress", RelAffords, 0.85, nil)

	// The tools that do the work, as knowledge (checked for being installed).
	tools := []struct{ id, name, alias, cmd string }{
		{"tool.tar", "tar", "tar,gnu tar", "tar"},
		{"tool.unzip", "unzip", "unzip,info-zip", "unzip"},
		{"tool.dpkg-deb", "dpkg-deb", "dpkg-deb,dpkg", "dpkg-deb"},
		{"tool.7z", "7-Zip", "7z,7za,7zr,p7zip", "7z"},
		{"tool.unrar", "unrar", "unrar", "unrar"},
	}
	for _, t := range tools {
		addc(t.id, t.name, "a command-line archive tool", KindSoftware, aliases(strings.Split(t.alias, ",")...), attr("command", t.cmd))
		e(t.id, "command", RelIsA, 0.9, nil)
		e(t.id, "program", RelIsA, 0.9, nil)
	}

	// The ways to unpack an archive: the shell's tools at the terminal. The
	// archive step types them at the visible terminal's prompt (tar -xf for
	// a tarball, unzip for a zip, dpkg-deb -x for a .deb) and checks the
	// files on disk; the way is recorded here so the concept space knows the
	// goal is reachable and with what.
	e("act.extract", "act.run", RelMeans, 0.9, map[string]any{
		"scope": "file.archive", "host": true, "command": true, "verify": "exit",
		"note": "unpack the archive at the shell prompt: tar -xf <archive> -C <folder> for a tarball, unzip -o <archive> -d <folder> for a zip, dpkg-deb -x <archive> <folder> for a .deb; then check the files are there",
	})
	e("act.extract", "tool.tar", RelMeans, 0.85, map[string]any{"scope": "file.archive.tar", "note": "tar -xf unpacks a tarball (tar, tar.gz, tar.xz, tar.bz2)"})
	e("act.extract", "tool.unzip", RelMeans, 0.85, map[string]any{"scope": "file.archive.zip", "note": "unzip unpacks a zip (python3 -m zipfile -e when unzip is not installed)"})
	e("act.extract", "tool.dpkg-deb", RelMeans, 0.85, map[string]any{"scope": "file.archive.deb", "note": "dpkg-deb -x unpacks a .deb into a folder without installing it"})
	e("act.extract", "tool.7z", RelMeans, 0.6, map[string]any{"scope": "file.archive.sevenz", "note": "7z x unpacks a .7z"})
	e("act.compress", "act.run", RelMeans, 0.85, map[string]any{
		"scope": "file.archive", "host": true, "command": true, "verify": "exit",
		"note": "pack files into an archive at the shell prompt: tar -czf <archive> <files> or zip -r <archive> <folder>",
	})
	e("act.compress", "tool.tar", RelMeans, 0.8, map[string]any{"scope": "file.archive.tar", "note": "tar -czf packs a folder into a tarball"})
	// The file manager knows archives too: its context menu extracts here.
	e("fn.extract-archive", "act.extract", RelCauses, 0.6, map[string]any{"note": "the file manager's Extract Here entry unpacks an archive into the folder shown"})
	e("fn.compress-files", "act.compress", RelCauses, 0.6, nil)
}
