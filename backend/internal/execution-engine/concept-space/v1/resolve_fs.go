package conceptspace

import (
	"path/filepath"
	"strings"
)

// The file system seen through a terminal (or a file manager): going into
// another folder, listing what a folder holds, making a folder in it.

// mentionsTerminal reports whether the words name a terminal program.
func mentionsTerminal(tokens []string) bool {
	for _, t := range tokens {
		switch t {
		case "terminal", "console", "shell", "bash", "zsh":
			return true
		}
	}
	return false
}

// isFolderConcept reports whether a concept is a folder or a place in the
// file system: something a shell changes into and lists.
func isFolderConcept(g *Graph, id string) bool {
	if id == "" {
		return false
	}
	if id == "folder" {
		return true
	}
	return g.IsA(id, "folder")
}

// isTerminalConcept reports whether a concept is a terminal program.
func isTerminalConcept(g *Graph, id string) bool {
	return id != "" && g.IsA(id, "desktop.terminal")
}

// folderPathFor returns the file system path a folder concept stands for
// ("/etc" for dir.etc, "~/Downloads" for place.downloads): the concept's own
// path, or the path of a kind it is a kind of. "" when the concept has none.
func folderPathFor(g *Graph, id string) string {
	if id == "" {
		return ""
	}
	for _, cid := range append([]string{id}, g.Ancestors(id)...) {
		if c, ok := g.Get(cid); ok && c.Attributes != nil {
			if p, ok := c.Attributes["path"].(string); ok && p != "" {
				return p
			}
		}
	}
	return ""
}

// literalPath returns a path written in the request ("/etc", "~/Downloads",
// "./notes", ".."), "" when none.
func literalPath(text string) string {
	for _, f := range strings.Fields(text) {
		f = strings.Trim(f, "\"'.,;:!?()[]{}")
		if f == "" {
			continue
		}
		if strings.HasPrefix(f, "/") || strings.HasPrefix(f, "~/") || strings.HasPrefix(f, "./") || strings.HasPrefix(f, "../") || f == "~" {
			return f
		}
	}
	return ""
}

// folderConceptInTokens finds the folder concept the words name: the longest
// alias that appears ("downloads" → place.downloads, "/etc" → dir.etc).
func folderConceptInTokens(g *Graph, tokens []string) string {
	vocab := vocabulary(g)
	best, bestLen, bestAt := "", 0, -1
	for _, c := range g.Concepts() {
		if c.Kind == KindAction || c.ID == "folder" || !g.IsA(c.ID, "folder") {
			continue
		}
		for _, al := range append([]string{c.Name}, c.Aliases...) {
			ph := lemmatizeAll(Tokenize(al), vocab)
			if len(ph) == 0 {
				continue
			}
			at, ok := containsPhrase(tokens, ph)
			if !ok {
				continue
			}
			if len(ph) > bestLen || (len(ph) == bestLen && at > bestAt) {
				best, bestLen, bestAt = c.ID, len(ph), at
			}
		}
	}
	return best
}

// filesystemResolution reads what a request about a folder asks a terminal
// or the file manager to do: change to the folder (act.cd), list what it
// holds (act.list), or make a folder in it (act.create).
//
// A terminal reaches the file system from its prompt: when a terminal is the
// context (an earlier step opened one, or the clause names one) the request
// is the terminal's (cd, ls, mkdir typed at its prompt). Otherwise the file
// manager does it, and what it shows is verified before anything is made.
func filesystemResolution(g *Graph, text string, tokens []string, res *Resolution, rc ResolveContext) *Resolution {
	if res == nil || res.Question != nil {
		return nil
	}
	// "cd"/"mkdir" are shell commands: saying them means a terminal.
	term := rc.InTerminal || mentionsTerminal(tokens) || containsAnyToken(tokens, "cd", "mkdir")

	// What folder the clause is about: the one the action was resolved on, a
	// folder concept named in the clause, or a path written in it.
	dirID := ""
	switch {
	case isFolderConcept(g, res.ActOn):
		dirID = res.ActOn
	case isFolderConcept(g, res.ConceptID):
		dirID = res.ConceptID
	}
	path, _ := res.Params["path"].(string)
	if path == "" {
		if p := extractPath(text); p != "" {
			path = p
		}
	}
	if lit := literalPath(text); lit != "" && path == "" {
		path = lit
	}
	if dirID == "" {
		if id := folderConceptInTokens(g, tokens); id != "" {
			dirID = id
		}
	}
	if dirID == "" && path != "" {
		dirID = "folder"
	}
	if path == "" && dirID != "" {
		path = folderPathFor(g, dirID)
	}

	action := res.ActionID
	switch action {
	case "act.cd":
	case "act.list":
		if dirID == "" && path == "" {
			return nil // "list files" names no folder: the usual ways
		}
	case "act.create":
		if !term || (dirID == "" && path == "") {
			return nil // the file manager / host mkdir step handles creation
		}
		// Making a file (not a folder) at the terminal is the shell's own way
		// (touch): leave the request as the file creation it is, so it is not
		// turned into the folder's mkdir way.
		if requestMakesFile(g, text, res) {
			return nil
		}
	case "act.open":
		isFolderOpen := isFolderConcept(g, res.ActOn) || res.ActOn == "folder" || isFolderConcept(g, res.ConceptID)
		termOpen := isTerminalConcept(g, res.ActOn) || isTerminalConcept(g, res.ConceptID)
		// "open file manager at /etc": the file manager opened at a folder
		// (the path is carried; the engine opens/navigates it there).
		if !isFolderOpen && !(term && termOpen) && (res.ActOn == "desktop.file-manager" || res.ConceptID == "desktop.file-manager") && path != "" {
			if res.Params == nil {
				res.Params = map[string]any{}
			}
			res.Params["path"] = path
			return nil
		}
		if !isFolderOpen && !(term && termOpen && (dirID != "" || path != "")) {
			return nil
		}
		if dirID == "" && path == "" {
			return nil // "open folder": nothing says which
		}
		if !term {
			// The file manager shows the folder; the resolution stands and
			// carries the path to go to.
			if path != "" {
				if res.Params == nil {
					res.Params = map[string]any{}
				}
				res.Params["path"] = path
			}
			return nil
		}
		res.ActionID, res.ActionName = "act.cd", "go to directory"
	default:
		return nil
	}

	if res.Params == nil {
		res.Params = map[string]any{}
	}
	if path != "" {
		res.Params["path"] = path
	}
	if term {
		if c, ok := g.Get("desktop.terminal"); ok {
			res.ConceptID, res.ConceptName = c.ID, c.Name
		}
		if dirID != "" {
			if c, ok := g.Get(dirID); ok {
				res.ActOn = c.ID
			}
		}
	} else if action == "act.list" || action == "act.cd" {
		if c, ok := g.Get("desktop.file-manager"); ok {
			res.ConceptID, res.ConceptName = c.ID, c.Name
		}
		if dirID != "" {
			res.ActOn = dirID
		}
	}
	return res
}

// requestMakesFile reports whether a create request makes a file rather than
// a folder: the concept is a file, the request says "file"/"document", or the
// name carries an extension — unless it names a folder.
func requestMakesFile(g *Graph, text string, res *Resolution) bool {
	if res != nil && (res.ConceptID == "file" || res.ActOn == "file" || g.IsA(res.ConceptID, "file") || g.IsA(res.ActOn, "file")) {
		return true
	}
	fileWord, folderWord := false, false
	for _, w := range wordSplit.FindAllString(strings.ToLower(text), -1) {
		switch w {
		case "file", "files", "document", "documents":
			fileWord = true
		case "folder", "folders", "directory", "directories", "dir", "dirs", "subfolder", "subfolders", "desktop":
			folderWord = true
		}
	}
	if folderWord {
		return false
	}
	if fileWord {
		return true
	}
	if res != nil {
		if name, _ := res.Params["name"].(string); name != "" {
			if ext := filepath.Ext(cleanEntryName(name)); len(ext) > 1 {
				return true
			}
		}
	}
	return false
}
