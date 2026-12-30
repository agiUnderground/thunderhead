package conceptspace

// seedTerminalFilesystem adds what a terminal (and a file manager) can do
// with the file system — going into another folder, listing what a folder
// holds, making a folder in it — and Python's interactive prompt, the REPL:
// a terminal running python3, whose ">>>" prompt is the proof it is up.
//
// The file system concepts already exist (dir.*, place.*, folder): this seed
// gives each of them the path it stands for, connects the folder operations
// to the terminal and the file manager alike, and adds Python as a program a
// request can open by name.
func seedTerminalFilesystem(g *Graph) {
	addc := func(id, name, desc string, kind string, aliases ...string) *Concept {
		if c, ok := g.Get(id); ok {
			return c
		}
		c := &Concept{ID: id, Name: name, Description: desc, Kind: kind, Aliases: aliases}
		return g.AddConcept(c)
	}
	e := g.AddEdge
	has := func(id string) bool { _, ok := g.Get(id); return ok }

	// ---- What each folder concept stands for on disk ------------------------
	// The path is the concept's own property: "/etc" is not a string a
	// resolver happens to recognize, it is where the folder named /etc is.
	paths := map[string]string{
		"dir.root": "/", "dir.home": "~", "dir.etc": "/etc", "dir.var": "/var",
		"dir.tmp": "/tmp", "dir.usr": "/usr", "dir.bin": "/bin", "dir.opt": "/opt",
		"dir.media": "/media", "dir.mnt": "/mnt", "dir.proc": "/proc", "dir.sys": "/sys", "dir.dev": "/dev",
		"place.desktop": "~/Desktop", "place.documents": "~/Documents", "place.downloads": "~/Downloads",
		"place.music": "~/Music", "place.pictures": "~/Pictures", "place.videos": "~/Videos",
		"place.templates": "~/Templates", "place.public": "~/Public", "place.file-system": "/",
	}
	// A folder is said in the singular or the plural ("list the directories").
	if c, ok := g.Get("folder"); ok {
		for _, al := range []string{"directories", "folders", "dirs"} {
			if !containsString(c.Aliases, al) {
				c.Aliases = append(c.Aliases, al)
			}
		}
	}
	for id, p := range paths {
		c, ok := g.Get(id)
		if !ok {
			continue
		}
		if c.Attributes == nil {
			c.Attributes = map[string]any{}
		}
		c.Attributes["path"] = p
	}

	// ---- The actions a folder affords ---------------------------------------
	// Changing the folder one is in: the shell's working directory in a
	// terminal, the folder shown in the file manager.
	addc("act.cd", "go to directory", "change the current folder: the shell's working directory in a terminal, the folder shown in the file manager", KindAction,
		splitAliases("change directory,change dir,change folder,cd to,cd,go into,go into folder,go into directory,enter folder,enter directory,navigate to,navigate,switch to folder,move into,move to folder,go to folder,go to directory,go to dir")...)
	// Listing what a folder holds: its files and its folders.
	addc("act.list", "list", "show what a folder holds: the files and folders in it (ls in a terminal, the folder shown in the file manager)", KindAction,
		splitAliases("list,ls,show contents,show the contents,show directory listing")...)
	for _, id := range []string{"folder", "desktop.file-manager", "desktop.terminal"} {
		if !has(id) {
			continue
		}
		e(id, "act.cd", RelAffords, 0.9, nil)
		e(id, "act.list", RelAffords, 0.9, nil)
	}
	e("act.cd", "terminal.cwd", RelCauses, 0.9, map[string]any{"note": "the shell is in another folder"})
	// In a terminal both are shell commands typed at its prompt.
	e("act.cd", "act.run", RelMeans, 0.8, map[string]any{"scope": "desktop.terminal", "host": true, "command": true, "in": "desktop.terminal", "note": "cd in the terminal"})
	e("act.list", "act.run", RelMeans, 0.8, map[string]any{"scope": "desktop.terminal", "host": true, "command": true, "in": "desktop.terminal", "note": "ls in the terminal"})

	// The terminal programs are terminals: a Konsole (KDE's), GNOME Terminal
	// or Xfce Terminal window is a terminal window — its window is matched as
	// one (a terminal at a shell prompt is where a command can be typed).
	if has("desktop.terminal") {
		for _, id := range []string{"app.konsole", "app.gnome-terminal", "app.xfce4-terminal", "app.xterm", "app.alacritty", "app.kitty", "app.tilix", "app.terminator"} {
			if has(id) {
				e(id, "desktop.terminal", RelIsA, 0.95, nil)
			}
		}
	}

	// ---- Python: a program whose prompt runs in a terminal -------------------
	// The REPL is what Python shows when started: its ">>>" prompt at the
	// bottom of a terminal window.
	addc("python.repl", "Python REPL", "the interactive prompt (>>>) Python shows in a terminal when it is running", KindDesktop,
		splitAliases("python repl prompt,repl prompt,interactive prompt,python prompt line,python >>> prompt,>>> prompt")...)
	if has("desktop.prompt") {
		e("python.repl", "desktop.prompt", RelIsA, 0.9, nil)
	}
	if has("desktop.terminal") {
		e("python.repl", "desktop.terminal", RelRequires, 0.95, map[string]any{"note": "the prompt is in a terminal window"})
	}
	addc("app.python", "Python", "the Python programming language's interactive prompt (REPL): type Python code at >>> and it runs", KindSoftware,
		splitAliases("python,python3,python repl,python shell,python interpreter,interactive python,python prompt,python console,repl,py")...)
	if has("program") {
		e("app.python", "program", RelIsA, 0.95, nil)
	}
	if has("code.interpreter") {
		// Is an interpreter (not a kind of it: "tool" is an action in the
		// space's vocabulary, and a program is not an action).
		e("app.python", "code.interpreter", RelIs, 0.9, nil)
	}
	if has("code.interpreter") {
		e("code.interpreter", "python.repl", RelShows, 0.8, nil)
	}
	e("app.python", "python.repl", RelShows, 0.9, nil)
	e("app.python", "python.repl", RelExpect, 0.9, map[string]any{"after": []string{"act.open"}, "minMs": 300, "maxMs": 8000, "note": "the >>> prompt appears when Python is running"})
	e("app.python", "act.open", RelAffords, 0.95, nil)
	e("app.python", "act.close", RelAffords, 0.85, nil)
	e("app.python", "command", RelDoneBy, 0.9, map[string]any{"cmd": "python3", "note": "the interactive Python 3 prompt"})
	e("app.python", "command", RelDoneBy, 0.7, map[string]any{"cmd": "python", "note": "Python 2 or a system where python is Python 3"})
}
