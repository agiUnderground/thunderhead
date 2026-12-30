package conceptspace

// seedProgramDownloads adds what downloading a program is: the distribution's
// package fetched by the package manager without installing it (the
// deterministic way), or — when the distribution has no usable package for
// the program — the program's own installer from its official website, whose
// domain is checked against Wikipedia before anything is downloaded.
//
// A program (or a kind of program: "a video player") affords downloading; the
// download lands as a file in the Downloads folder.
func seedProgramDownloads(g *Graph) {
	if _, ok := g.Get("act.download"); !ok {
		return
	}
	e := g.AddEdge
	has := func(id string) bool { _, ok := g.Get(id); return ok }
	if has("program") {
		e("program", "act.download", RelAffords, 0.85, nil)
	}
	// The ways a program is downloaded: its package from the package manager
	// (apt-get download, dnf download …) — no install, only the file — and,
	// for a program the distribution does not package, the download link on
	// its official website.
	e("act.download", "act.run", RelMeans, 0.85, map[string]any{
		"scope": "program", "host": true, "command": true, "verify": "exit",
		"note": "download the program's package with the distribution's package manager, without installing it",
	})
	e("act.download", "act.click", RelMeans, 0.6, map[string]any{
		"scope": "program",
		"note":  "from the program's official website (validated against Wikipedia): click the download link for this computer's architecture",
	})
	if has("file") {
		e("act.download", "file", RelCauses, 0.9, map[string]any{"note": "the package or installer lands in the Downloads folder"})
	}
	// What a downloaded installer is: a file in Downloads, ready to install.
	if !has("package.download") {
		c := &Concept{ID: "package.download", Name: "downloaded installer",
			Description: "a program's installer file downloaded into the Downloads folder (a .deb, .rpm, .tar.xz, .AppImage…), ready to be installed",
			Kind:        KindSoftware,
			Aliases:     splitAliases("downloaded installer,downloaded package,package file,downloaded file")}
		g.AddConcept(c)
		if has("file") {
			e("package.download", "file", RelIsA, 0.95, nil)
		}
		if has("place.downloads") {
			e("package.download", "place.downloads", RelLocated, 0.8, map[string]any{"of": "place.downloads"})
		}
	}
}
