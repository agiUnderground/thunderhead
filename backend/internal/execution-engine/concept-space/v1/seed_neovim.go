package conceptspace

import "fmt"

// ---- Neovim: structure, modes, edit grammar and hotkeys --------------------
//
// Neovim is an editor that runs inside a terminal window. What it is made of
// is a hierarchy: the program (app.neovim, binary nvim) draws its screen in
// the terminal; the screen holds windows (splits), a tab page holds windows,
// a window is a viewport onto a buffer (an in-memory copy of a file, possibly
// unnamed — "[No Name]"), a statusline sits under each window ([No Name],
// [+], filetype, position), ex commands are typed on the command-line (":"),
// messages show in the messages area, filetype/syntax follows the file's
// extension and the working directory can be per window (:lcd).
//
// The keys are a grammar: an optional count, an optional register, an
// operator (d/c/y/p ...), then a motion (w/b/gg/G/j/k/...) or a text object
// (iw/aw/i(/a(/i\"/a\" ...), in normal mode; insert (i/I/a/A/o/O), visual
// (v/V/Ctrl-V), replace (R), command-line (:/?), terminal (:terminal) and
// operator-pending modes switch with single keys, and Esc or Ctrl-[ always
// returns to normal mode.
//
// seedNeovim records all of this in the graph (concepts, relations and the
// `means` edges that say which keys do which action) and the engine's
// neovimPlanFor reads the same knowledge to turn "delete this line in
// neovim" into `dd`, "save and quit" into `:wq`, "insert at the top" into
// `ggI`, and so on.
func seedNeovim(g *Graph) {
	add := func(id, name, desc, kind string, aliases ...string) *Concept {
		if c, ok := g.Get(id); ok {
			return c
		}
		c := &Concept{ID: id, Name: name, Description: desc, Kind: kind, Aliases: aliases, Prior: 0.5, FalsePositive: 0.2}
		g.AddConcept(c)
		return c
	}
	e := g.AddEdge

	// ---- Structure -----------------------------------------------------------
	add("neovim.screen", "Neovim screen", "the whole Neovim TUI drawn inside a terminal window: its windows, statusline, command-line and messages", KindSoftware,
		"neovim screen", "nvim screen", "neovim ui")
	add("neovim.window", "Neovim window", "a viewport onto a buffer inside the Neovim screen; a tab page is made of windows and :split / :vsplit make more of them", KindDesktop,
		"neovim window", "nvim window")
	add("neovim.buffer", "buffer", "an editable copy of a file held in memory by Neovim: tied to a file on disk or unnamed ([No Name]); changes not yet written show [+] in the statusline", KindSoftware,
		"neovim buffer", "nvim buffer", "unnamed buffer", "no name buffer", "[no name]")
	add("neovim.tab-page", "tab page", "a layout of Neovim windows: one tab page is shown at a time (:tabnew opens one, gt / gT move between them)", KindDesktop,
		"tab page", "neovim tab", "nvim tab", "tab page of windows")
	add("neovim.split", "split", "a Neovim window made by splitting the screen", KindDesktop,
		"neovim split", "nvim split", "split window")
	add("neovim.split.horizontal", "horizontal split", "two Neovim windows one above the other (:split, Ctrl-W s)", KindDesktop,
		"horizontal split", "horizontal window split")
	add("neovim.split.vertical", "vertical split", "two Neovim windows side by side (:vsplit, Ctrl-W v)", KindDesktop,
		"vertical split", "vertical window split")
	add("neovim.command-line", "command-line", "the ':' line at the bottom of the Neovim screen where ex commands are typed (:w, :q, :e, :s)", KindDesktop,
		"neovim command line", "nvim command line", "colon command line")
	add("neovim.messages", "messages area", "the line where Neovim prints messages, errors and the result of a command (:w says written, :e says the file)", KindDesktop,
		"neovim messages", "messages area", "message line", "neovim message area")
	add("neovim.statusline", "statusline", "the statusline under each Neovim window: file name or [No Name], [+], filetype, cursor position (0,0-1)", KindDesktop,
		"neovim statusline", "nvim statusline", "statusline")
	add("neovim.filetype", "filetype", "the type of file Neovim detects from its extension (python, markdown, json, ...) and uses for syntax highlighting", KindSoftware,
		"filetype", "neovim filetype", "syntax filetype", "file type detection")
	add("neovim.cwd", "window working directory", "the directory commands run in: global (:cd) or per window (:lcd)", KindSoftware,
		"neovim working directory", "window working directory", "local working directory", "nvim working directory")
	add("neovim.modified-flag", "modified flag", "the [+] next to the name in the statusline: the buffer has changes not yet written to disk", KindDesktop,
		"modified flag", "unsaved flag")
	add("neovim.register", "register", "a place Neovim keeps yanked/deleted text: \" the unnamed register, \"0 the last yank, \"+ the system clipboard", KindSoftware,
		"neovim register", "vim register")
	add("neovim.count", "count", "a number before a command that repeats it: 3dd deletes three lines, 2w moves two words", KindAbstract,
		"neovim count", "repeat count")

	// ---- Modes ---------------------------------------------------------------
	add("neovim.mode", "Neovim mode", "what the keys do now: normal, insert, visual, replace, command-line, terminal or operator-pending", KindAbstract,
		"neovim mode", "vim mode")
	add("neovim.mode.normal", "normal mode", "the default mode: keys are motions and operators (dd, yy, gg, i to insert); Esc or Ctrl-[ returns here from any other mode", KindAbstract,
		"normal mode", "neovim normal mode")
	add("neovim.mode.insert", "insert mode", "typing text into the buffer: i/I/a/A/o/O enter it; Esc or Ctrl-[ leaves it for normal mode", KindAbstract,
		"insert mode", "neovim insert mode")
	add("neovim.mode.visual", "visual mode", "selecting text characterwise (v): motions extend the selection; d/y/c act on it", KindAbstract,
		"visual mode", "neovim visual mode")
	add("neovim.mode.visual-line", "visual-line mode", "selecting whole lines (V); d/y/c act on the lines", KindAbstract,
		"visual-line mode", "visual line mode", "linewise visual mode")
	add("neovim.mode.visual-block", "visual-block mode", "selecting a rectangular block (Ctrl-V)", KindAbstract,
		"visual-block mode", "visual block mode", "blockwise visual mode")
	add("neovim.mode.replace", "replace mode", "typing overwrites the characters under the cursor (R); Esc returns to normal mode", KindAbstract,
		"replace mode", "neovim replace mode")
	add("neovim.mode.command-line", "command-line mode", "entered with : (ex commands: :w, :q, :e, :s) or / and ? (search); Enter runs it, Esc cancels", KindAbstract,
		"command-line mode", "neovim command-line mode")
	add("neovim.mode.terminal", "terminal mode", "keys go to a shell running in a :terminal buffer; Ctrl-W Ctrl-W or Esc leaves", KindAbstract,
		"terminal mode", "neovim terminal mode")
	add("neovim.mode.operator-pending", "operator-pending mode", "after an operator (d, c, y) waiting for its motion or text object (dd, dw, ciw, diw)", KindAbstract,
		"operator-pending mode", "operator pending mode")

	// ---- The edit grammar -----------------------------------------------------
	add("neovim.operator", "operator", "a verb that acts on text: d delete, c change, y yank, p paste; it is followed by a motion or a text object", KindAbstract,
		"neovim operator", "vim operator")
	add("neovim.motion", "motion", "a cursor movement an operator can take: w/W/b/B/e/ge, 0/^/$, gg/G/{n}G, j/k/h/l, f/t, %/{}/()", KindAbstract,
		"neovim motion", "cursor motion")
	add("neovim.text-object", "text object", "a region named with i (inside) or a (around): iw/aw word, ip/ap paragraph, i(/a( parens, i\"/a\" quotes, i{/a{ braces", KindAbstract,
		"neovim text object", "text object")

	// The hierarchy and what shows what.
	e("app.neovim", "neovim.screen", RelShows, 0.95, map[string]any{"note": "Neovim is drawn inside a terminal window: its screen is the editor's UI"})
	e("neovim.screen", "neovim.window", RelHasPart, 0.95, map[string]any{"count": -1})
	e("neovim.screen", "neovim.statusline", RelHasPart, 0.9, nil)
	e("neovim.screen", "neovim.command-line", RelHasPart, 0.9, nil)
	e("neovim.screen", "neovim.messages", RelHasPart, 0.85, map[string]any{"optional": true})
	e("neovim.tab-page", "neovim.window", RelHasPart, 0.95, map[string]any{"count": -1, "note": "a tab page lays out one or more windows (splits)"})
	e("neovim.window", "neovim.buffer", RelShows, 0.95, map[string]any{"note": "a window is a viewport onto a buffer"})
	e("neovim.window", "neovim.statusline", RelHasPart, 0.9, nil)
	e("neovim.window", "neovim.cwd", RelHasState, 0.6, map[string]any{"optional": true, "note": ":lcd sets the directory for one window; :cd sets it globally"})
	e("neovim.split", "neovim.window", RelIsA, 0.85, nil)
	e("neovim.split.horizontal", "neovim.split", RelIsA, 0.95, nil)
	e("neovim.split.vertical", "neovim.split", RelIsA, 0.95, nil)
	e("neovim.buffer", "file", RelIsA, 0.7, map[string]any{"note": "a buffer is the in-memory copy of a file; :w writes it to disk"})
	e("neovim.buffer", "neovim.filetype", RelHasState, 0.8, map[string]any{"note": "the filetype is detected from the file name's extension and drives syntax highlighting"})
	e("neovim.buffer", "neovim.modified-flag", RelHasState, 0.8, map[string]any{"note": "[+] in the statusline: changes not written yet"})
	e("neovim.window", "neovim.mode", RelHasState, 0.9, map[string]any{"note": "one mode is active at a time"})
	for _, m := range []string{"neovim.mode.normal", "neovim.mode.insert", "neovim.mode.visual", "neovim.mode.visual-line", "neovim.mode.visual-block", "neovim.mode.replace", "neovim.mode.command-line", "neovim.mode.terminal", "neovim.mode.operator-pending"} {
		e(m, "neovim.mode", RelIsA, 0.95, nil)
	}
	e("neovim.mode.visual-line", "neovim.mode.visual", RelIsA, 0.85, nil)
	e("neovim.mode.visual-block", "neovim.mode.visual", RelIsA, 0.85, nil)
	e("neovim.operator", "neovim.motion", RelRequires, 0.8, map[string]any{"optional": true, "note": "an operator takes a motion (d + w = dw)"})
	e("neovim.operator", "neovim.text-object", RelRequires, 0.8, map[string]any{"optional": true, "note": "an operator takes a text object (d + iw = diw)"})
	e("neovim.mode.normal", "neovim.operator", RelAffords, 0.9, map[string]any{"note": "operators are typed in normal mode"})
	e("neovim.mode.normal", "neovim.motion", RelAffords, 0.9, nil)
	e("neovim.mode.visual", "neovim.motion", RelAffords, 0.8, map[string]any{"note": "motions extend the selection in visual mode"})
	// Note: insert mode types text and the command-line runs ex commands, but
	// those are NOT generic affordances of Neovim: an affordance edge from a
	// mode to act.type / act.run made "type ls" (or "run make") resolve to
	// Neovim with no editor on screen (it stole the default for the terminal).
	e("neovim.mode.insert", "neovim.mode", RelHasState, 0.6, map[string]any{"note": "typing inserts text in insert mode (i/I/a/A/o/O); Esc returns to normal mode"})
	e("neovim.mode.command-line", "neovim.mode", RelHasState, 0.6, map[string]any{"note": ": runs an ex command (:w :q :wq :e path :%s/pat/rep/g)"})
	e("neovim.mode.visual", "neovim.operator", RelAffords, 0.85, map[string]any{"note": "d/y/c act on the visual selection"})

	// ---- Hotkeys and their key sequences (the edit grammar in practice) ------
	for _, hk := range nvimHotkeySpecs() {
		// The bare key sequence (":ls", "dd", ":wq") is NOT an alias of its
		// own: short keys collide with ordinary words and commands ("type ls"
		// must stay a terminal command, not ":ls" in Neovim, and "dd" / "w" /
		// "q" are not words a request means out of context). The keys are
		// kept on the concept's attributes and in the prefixed aliases
		// ("neovim :ls", "nvim dd").
		hkAliases := []string{"neovim " + hk.Name, "nvim " + hk.Name, "neovim " + hk.Keys, "nvim " + hk.Keys}
		for _, a := range hk.Aliases {
			hkAliases = append(hkAliases, a)
		}
		kc := add("neovim.hotkey."+hk.ID, hk.Name, hk.Desc, KindAbstract, hkAliases...)
		kc.Attributes = map[string]any{"keys": hk.Keys, "mode": hk.Mode, "action": hk.Action}
		e("app.neovim", "neovim.hotkey."+hk.ID, RelShows, 0.7, map[string]any{"optional": true, "note": "Neovim's own key: " + hk.Keys})
		// The way names the hotkey concept it acts through (several key
		// sequences do the same action, and a way's id carries its target).
		meta := map[string]any{
			"scope": "app.neovim", "target": "neovim.hotkey." + hk.ID,
			"keys": hk.Keys, "mode": hk.Mode,
			"note": fmt.Sprintf("Neovim: %s — %s", hk.Keys, hk.Desc),
		}
		if hk.Action != "" {
			e(hk.Action, "act.key", RelMeans, 0.8, meta)
		}
		if hk.Scope != "" {
			e(hk.Scope, "act.key", RelMeans, 0.8, meta)
		}
	}
	// The mode keys: how each mode is entered and that Esc / Ctrl-[ leaves it.
	for _, m := range []struct{ id, key, note string }{
		{"neovim.mode.insert", "i", "i/I/a/A/o/O enter insert mode"},
		{"neovim.mode.visual", "v", "v starts characterwise visual selection"},
		{"neovim.mode.visual-line", "V", "V starts linewise visual selection"},
		{"neovim.mode.visual-block", "ctrl+v", "Ctrl-V starts blockwise visual selection (Ctrl-Q when Ctrl-V is paste)"},
		{"neovim.mode.replace", "R", "R replaces characters under the cursor"},
		{"neovim.mode.command-line", ":", ": opens the command-line"},
		{"neovim.mode.command-line", "/", "/ searches forward; ? searches backward"},
		{"neovim.mode.terminal", ":terminal", ":terminal opens a shell in a terminal buffer"},
		{"neovim.mode.normal", "esc", "Esc (or Ctrl-[) returns to normal mode from any other mode"},
		{"neovim.mode.normal", "ctrl+[", "Ctrl-[ is the same as Esc: back to normal mode"},
	} {
		e(m.id, "act.key", RelMeans, 0.8, map[string]any{
			"scope": "app.neovim", "key": m.key, "note": "Neovim: " + m.note,
		})
	}
	// Motions, text objects and registers, as the grammar's vocabulary.
	for _, name := range []struct{ id, name, keys, desc string }{
		{"w", "word motion", "w/W/b/B/e/ge", "word motions: w forward to the next word, b back, e to its end; W/B/E/ge treat the word as whitespace-delimited"},
		{"line", "line motion", "0/^/$", "line motions: 0 start, ^ first non-blank, $ end of line"},
		{"file", "file motion", "gg/G/{n}G", "file motions: gg first line, G last line, {n}G line n"},
		{"line-down", "line movement", "j/k/h/l", "j down, k up, h left, l right"},
		{"find", "find character", "f/t", "f<char> jumps forward to the character, t to just before it"},
		{"structure", "text structure motion", "%/{}/()", "% jumps to the matching bracket, { } paragraphs, ( ) sentences"},
		{"mark", "mark", "m/'/`", "m<char> sets a mark, '<char> / `<char> jump back to it"},
		{"inner-word", "inner word", "iw", "the word under the cursor (text object: i + w)"},
		{"around-word", "around word", "aw", "the word under the cursor plus surrounding space (a + w)"},
		{"inner-paragraph", "inner paragraph", "ip", "the paragraph under the cursor (i + p)"},
		{"around-paragraph", "around paragraph", "ap", "the paragraph under the cursor plus trailing blank lines (a + p)"},
		{"inner-parens", "inner parens", "i(/a(", "the text inside ( ) or [ ] (i) or including them (a)"},
		{"quotes", "quote text object", "i\"/a\"", "the text inside quotes (i\") or including them (a\")"},
		{"braces", "brace text object", "i{/a{", "the text inside { } (i{) or including them (a{)"},
	} {
		c := add("neovim.grammar."+name.id, name.name, name.desc, KindAbstract, "neovim "+name.name, "nvim "+name.name, "neovim "+name.keys, "nvim "+name.keys)
		c.Attributes = map[string]any{"keys": name.keys}
	}
	// Registers: unnamed, yank (0) and the system clipboard (+).
	add("neovim.register.unnamed", "unnamed register", "the default register \"\" where dd, yy and d/y store text", KindSoftware, "unnamed register", "default register")
	add("neovim.register.yank", "yank register", "register \"0: the last yanked text (not overwritten by deletes)", KindSoftware, "yank register", "register 0")
	add("neovim.register.clipboard", "clipboard register", "register \"+: the desktop clipboard (needs a clipboard provider)", KindSoftware, "clipboard register", "system clipboard register")
	for _, id := range []string{"neovim.register.unnamed", "neovim.register.yank", "neovim.register.clipboard"} {
		e(id, "neovim.register", RelIsA, 0.95, nil)
	}
	// The statusline's marks and the unnamed buffer.
	e("neovim.buffer", "neovim.statusline", RelExpect, 0.7, map[string]any{"after": []string{"act.open"}, "minMs": 100, "maxMs": 5000, "note": "Neovim shows the buffer's name in its statusline ([No Name] when unnamed)"})
}
