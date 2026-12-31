package conceptspace

import (
	"context"
	"fmt"
	"regexp"
	"strings"
	"time"

	executionengine "thunderhead/internal/execution-engine"
)

// ---- Neovim edits: turning "delete this line in neovim" into keys ----------
//
// The keys of Neovim are a grammar (operator + motion/text object, counts,
// registers, modes) and the everyday jobs are short key sequences typed in
// the terminal that shows nvim: `dd` deletes the line, `ggI` inserts at the
// top, `ciw` changes the word under the cursor, `/foo<Enter>` searches,
// `:wq<Enter>` writes and quits, `:%s/foo/bar/g<Enter>` replaces through the
// file. The concept space records each (seedNeovim) and this file turns a
// request into the sequence, runs it in the Neovim terminal and confirms it
// on the screen.

// nvimHotkey is one Neovim key sequence the concept space knows.
type nvimHotkey struct {
	ID      string
	Name    string
	Aliases []string
	Keys    string
	Mode    string // "normal", "command-line", "insert"
	Action  string // the concept-space action it does ("" for a pure motion)
	Scope   string // the concept it acts on ("" when the action is the whole story)
	Desc    string
}

// nvimHotkeySpecs is the knowledge table: the seed turns it into concepts and
// means edges so the graph says which keys do what, and neovimPlanFor builds
// the same sequences from it.
func nvimHotkeySpecs() []nvimHotkey {
	return []nvimHotkey{
		// Operators with motions and text objects.
		{ID: "dd", Name: "delete line", Aliases: []string{"delete line with dd", "cut line with dd"}, Keys: "dd", Mode: "normal", Action: "act.delete", Desc: "d + d deletes the current line (dd = operator d + line motion d); the line goes to the unnamed register"},
		{ID: "yy", Name: "yank line", Aliases: []string{"copy line", "yank line with yy"}, Keys: "yy", Mode: "normal", Action: "act.copy", Desc: "y + y yanks (copies) the current line into the unnamed register"},
		{ID: "cc", Name: "change line", Aliases: []string{"change the line"}, Keys: "cc", Mode: "normal", Action: "act.replace", Desc: "c + c clears the current line and enters insert mode"},
		{ID: "dw", Name: "delete word", Aliases: []string{"delete a word with dw"}, Keys: "dw", Mode: "normal", Action: "act.delete", Desc: "d + w deletes to the start of the next word"},
		{ID: "diw", Name: "delete inner word", Aliases: []string{"delete the word under the cursor"}, Keys: "diw", Mode: "normal", Action: "act.delete", Desc: "d + iw deletes the word under the cursor (inner word text object)"},
		{ID: "ciw", Name: "change inner word", Aliases: []string{"change the word under the cursor"}, Keys: "ciw", Mode: "normal", Action: "act.replace", Desc: "c + iw changes the word under the cursor: the new text is typed, then Esc"},
		{ID: "D", Name: "delete to end of line", Aliases: []string{"delete to the end of the line"}, Keys: "D", Mode: "normal", Action: "act.delete", Desc: "D deletes from the cursor to the end of the line"},
		{ID: "x", Name: "delete character", Aliases: []string{"delete character", "delete the character under the cursor"}, Keys: "x", Mode: "normal", Action: "act.delete", Desc: "x deletes the character under the cursor"},
		{ID: "p", Name: "paste", Aliases: []string{"paste after the cursor", "put the register after the cursor"}, Keys: "p", Mode: "normal", Action: "act.paste", Desc: "p puts the register's text after the cursor (P before it)"},
		{ID: "P", Name: "paste before", Aliases: []string{"paste before the cursor"}, Keys: "P", Mode: "normal", Action: "act.paste", Desc: "P puts the register's text before the cursor"},
		{ID: "u", Name: "undo", Aliases: []string{"undo the last change"}, Keys: "u", Mode: "normal", Action: "act.undo", Desc: "u undoes the last change (Ctrl-R redoes it)"},
		{ID: "ctrl+r", Name: "redo", Aliases: []string{"redo the undone change"}, Keys: "ctrl+r", Mode: "normal", Action: "act.redo", Desc: "Ctrl-R redoes what was undone"},
		{ID: "dot", Name: "repeat", Aliases: []string{"repeat the last change"}, Keys: ".", Mode: "normal", Action: "act.repeat", Desc: ". repeats the last change"},
		{ID: "r", Name: "replace character", Aliases: []string{"replace the character under the cursor"}, Keys: "r", Mode: "normal", Action: "act.replace", Desc: "r<char> replaces the character under the cursor"},
		{ID: "tilde", Name: "toggle case", Aliases: []string{"toggle the case of the character"}, Keys: "~", Mode: "normal", Action: "act.replace", Desc: "~ toggles the case of the character under the cursor"},
		{ID: "indent", Name: "indent line", Aliases: []string{"indent the line"}, Keys: ">>", Mode: "normal", Action: "act.set", Desc: ">> indents the current line (<< outdents it)"},
		{ID: "outdent", Name: "outdent line", Aliases: []string{"outdent the line"}, Keys: "<<", Mode: "normal", Action: "act.set", Desc: "<< outdents the current line"},
		{ID: "comment-line", Name: "comment line", Aliases: []string{"comment this line", "comment out the line"}, Keys: "I#", Mode: "normal", Action: "act.type", Desc: "I#<Esc> puts a # at the first non-blank of the line (I inserts at the line start, type #, Esc back to normal mode); built into Neovim — gc/gcc are plugin keymaps, I# needs no plugin"},
		{ID: "duplicate-line", Name: "duplicate line", Aliases: []string{"duplicate this line", "duplicate the line"}, Keys: "yyp", Mode: "normal", Action: "act.copy", Desc: "yyp yanks the current line (yy) and puts it below the cursor (p): the line is duplicated (yy alone only yanks it, p pastes it)"},

		// Motions.
		{ID: "gg", Name: "go to first line", Aliases: []string{"go to the top of the file"}, Keys: "gg", Mode: "normal", Action: "act.scroll", Desc: "gg moves the cursor to the first line of the file"},
		{ID: "G", Name: "go to last line", Aliases: []string{"go to the end of the file"}, Keys: "G", Mode: "normal", Action: "act.scroll", Desc: "G moves the cursor to the last line of the file"},
		{ID: "ngG", Name: "go to line", Aliases: []string{"go to a numbered line"}, Keys: "{n}G", Mode: "normal", Action: "act.scroll", Desc: "{n}G moves the cursor to line n"},
		{ID: "line-motions", Name: "line motions", Aliases: []string{"go to the beginning of the line"}, Keys: "0/^/$", Mode: "normal", Action: "act.scroll", Desc: "0 start of line, ^ first non-blank, $ end of line"},
		{ID: "word-motions", Name: "word motions", Aliases: []string{"move by words"}, Keys: "w/W/b/B/e/ge", Mode: "normal", Action: "act.scroll", Desc: "w/W forward to the next word, b/B back, e/ge to the end of a word"},
		{ID: "hljk", Name: "cursor movement", Aliases: []string{"move the cursor"}, Keys: "j/k/h/l", Mode: "normal", Action: "act.scroll", Desc: "h left, j down, k up, l right"},
		{ID: "find-char", Name: "find character", Aliases: []string{"find the next character"}, Keys: "f/t", Mode: "normal", Action: "act.find", Desc: "f<char> jumps forward to the next <char>, t to just before it"},
		{ID: "gofile", Name: "go to file end marker", Aliases: []string{"jump to the matching bracket"}, Keys: "%/{}/()", Mode: "normal", Action: "act.scroll", Desc: "% jumps to the matching bracket; { } paragraphs; ( ) sentences"},

		// Insert entries and leaving modes.
		{ID: "i", Name: "insert", Aliases: []string{"insert before the cursor"}, Keys: "i", Mode: "insert", Action: "act.type", Desc: "i enters insert mode before the cursor; Esc returns to normal mode"},
		{ID: "I", Name: "insert at line start", Aliases: []string{"insert at the beginning of the line"}, Keys: "I", Mode: "insert", Action: "act.type", Desc: "I enters insert mode at the first non-blank of the line"},
		{ID: "a", Name: "append", Aliases: []string{"append after the cursor"}, Keys: "a", Mode: "insert", Action: "act.type", Desc: "a enters insert mode after the cursor"},
		{ID: "A", Name: "append at line end", Aliases: []string{"append at the end of the line"}, Keys: "A", Mode: "insert", Action: "act.type", Desc: "A enters insert mode at the end of the line"},
		{ID: "o", Name: "open line below", Aliases: []string{"insert a new line below"}, Keys: "o", Mode: "insert", Action: "act.type", Desc: "o opens a new line below the cursor and enters insert mode"},
		{ID: "O", Name: "open line above", Aliases: []string{"insert a new line above"}, Keys: "O", Mode: "insert", Action: "act.type", Desc: "O opens a new line above the cursor and enters insert mode"},
		{ID: "esc", Name: "leave insert mode", Aliases: []string{"return to normal mode", "escape insert mode"}, Keys: "esc", Mode: "normal", Action: "act.key", Desc: "Esc (or Ctrl-[) returns to normal mode from any other mode"},

		// Visual mode.
		{ID: "v", Name: "visual select", Aliases: []string{"visual mode"}, Keys: "v", Mode: "normal", Action: "act.select", Desc: "v starts characterwise visual selection; V linewise; Ctrl-V blockwise"},
		{ID: "viw", Name: "select word", Aliases: []string{"select the current word", "select the word under the cursor"}, Keys: "viw", Mode: "normal", Action: "act.select", Desc: "viw selects the word under the cursor in visual mode"},
		{ID: "V", Name: "visual line select", Aliases: []string{"select the current line"}, Keys: "V", Mode: "normal", Action: "act.select", Desc: "V selects the current line in visual-line mode"},
		{ID: "visual-ops", Name: "visual operations", Aliases: []string{"act on the visual selection"}, Keys: "v{select}/d/y/p", Mode: "normal", Action: "act.delete", Desc: "in visual mode d deletes the selection, y yanks it, p pastes over it, c changes it"},

		// Search and substitute.
		{ID: "search", Name: "search", Aliases: []string{"search for a pattern", "search the file"}, Keys: "/{pattern}", Mode: "normal", Action: "act.find", Desc: "/pattern<Enter> searches forward, ?pattern<Enter> backward; n next, N previous"},
		{ID: "next-match", Name: "next match", Aliases: []string{"next search match"}, Keys: "n", Mode: "normal", Action: "act.find", Desc: "n jumps to the next match of the last search (N to the previous)"},
		{ID: "prev-match", Name: "previous match", Aliases: []string{"previous search match"}, Keys: "N", Mode: "normal", Action: "act.find", Desc: "N jumps to the previous match"},
		{ID: "substitute", Name: "substitute", Aliases: []string{"search and replace", "find and replace", "replace all"}, Keys: ":%s/{pattern}/{replacement}/g", Mode: "command-line", Action: "act.replace", Desc: ":%s/pat/rep/g<Enter> replaces every pat in the file (the g flag = every match on every line); :s/pat/rep/g on the current line only"},

		// Files, buffers, windows, tabs and the command-line.
		{ID: "save", Name: "save", Aliases: []string{"write the buffer"}, Keys: ":w", Mode: "command-line", Action: "act.save", Desc: ":w<Enter> writes the buffer to its file"},
		{ID: "save-quit", Name: "save and quit", Aliases: []string{"write and quit", "save and exit"}, Keys: ":wqa", Mode: "command-line", Action: "act.save", Desc: ":wqa<Enter> writes every modified buffer and quits Neovim — all windows and tabs (:wq only writes and closes the current window)"},
		{ID: "quit", Name: "quit", Aliases: []string{"quit neovim", "exit neovim"}, Keys: ":qa", Mode: "command-line", Action: "act.close", Desc: ":qa<Enter> quits all windows and tabs (a plain :q closes only the current window, so Neovim would stay open after a :split or :tabnew)"},
		{ID: "quit-discard", Name: "quit without saving", Aliases: []string{"quit and discard changes", "force quit"}, Keys: ":qa!", Mode: "command-line", Action: "act.close", Desc: ":qa!<Enter> quits every window and tab and discards the changes (:q! only closes the current window)"},
		{ID: "edit", Name: "edit file", Aliases: []string{"open a file in the buffer"}, Keys: ":e {file}", Mode: "command-line", Action: "act.open", Desc: ":e path<Enter> edits the file in the current window's buffer"},
		{ID: "next-buffer", Name: "next buffer", Aliases: []string{"switch to the next buffer"}, Keys: ":bn", Mode: "command-line", Action: "act.switch-window", Desc: ":bn<Enter> shows the next buffer (:bp the previous; :ls lists them)"},
		{ID: "prev-buffer", Name: "previous buffer", Aliases: []string{"switch to the previous buffer"}, Keys: ":bp", Mode: "command-line", Action: "act.switch-window", Desc: ":bp<Enter> shows the previous buffer"},
		{ID: "list-buffers", Name: "list buffers", Aliases: []string{"list the buffers"}, Keys: ":ls", Mode: "command-line", Action: "act.list", Desc: ":ls<Enter> lists the buffers with their numbers"},
		{ID: "split", Name: "horizontal split", Aliases: []string{"split horizontally", "split the window"}, Keys: ":split", Mode: "command-line", Action: "act.tile", Scope: "neovim.split.horizontal", Desc: ":split<Enter> splits the window into two, one above the other (Ctrl-W s)"},
		{ID: "vsplit", Name: "vertical split", Aliases: []string{"split vertically", "split the window vertically"}, Keys: ":vsplit", Mode: "command-line", Action: "act.tile", Scope: "neovim.split.vertical", Desc: ":vsplit<Enter> splits the window side by side (Ctrl-W v)"},
		{ID: "winmove", Name: "move between splits", Aliases: []string{"switch split", "move to the next window"}, Keys: "ctrl+w h/j/k/l/w", Mode: "normal", Action: "act.switch-window", Desc: "Ctrl-W h/j/k/l moves between splits, Ctrl-W w goes to the next window, Ctrl-W c closes the current one"},
		{ID: "tabnew", Name: "new tab", Aliases: []string{"open a new tab"}, Keys: ":tabnew", Mode: "command-line", Action: "act.new-tab", Desc: ":tabnew<Enter> opens a new tab page; gt / gT move between tab pages"},
		{ID: "tabnext", Name: "next tab", Aliases: []string{"next tab page"}, Keys: "gt", Mode: "normal", Action: "act.switch-window", Desc: "gt shows the next tab page (gT the previous)"},
		{ID: "tabprev", Name: "previous tab", Aliases: []string{"previous tab page"}, Keys: "gT", Mode: "normal", Action: "act.switch-window", Desc: "gT shows the previous tab page"},
		{ID: "terminal", Name: "terminal", Aliases: []string{"open a terminal in neovim"}, Keys: ":terminal", Mode: "command-line", Action: "act.open", Desc: ":terminal<Enter> opens a shell in a terminal buffer"},
		{ID: "lcd", Name: "local working directory", Aliases: []string{"set the window working directory"}, Keys: ":lcd {dir}", Mode: "command-line", Action: "act.cd", Desc: ":lcd dir<Enter> sets the working directory for this window (:cd sets it for all)"},
	}
}

// nvimKeys returns the key sequence of a known hotkey ("" when unknown).
func nvimKeys(id string) string {
	for _, h := range nvimHotkeySpecs() {
		if h.ID == id {
			return h.Keys
		}
	}
	return ""
}

// nvimPlan is one Neovim edit ready to type: Keys in normal/command-line
// mode, optionally Enter, then Text (in insert mode) and Esc.
type nvimPlan struct {
	ID     string
	Keys   string
	Enter  bool
	Text   string
	Esc    bool
	Seq    string
	What   string
	Motion bool   // only moves the cursor: no buffer text changes
	Action string // the concept-space action the edit is (act.delete, act.type, ...)
}

// nvimPlanAction maps a plan to the act.* concept its hotkeys mean: the same
// action the seed's means edges carry for the key sequence.
func nvimPlanAction(id string) string {
	switch id {
	case "delete-line", "delete-word", "delete-char", "delete-to-end":
		return "act.delete"
	case "change-word", "change-line", "replace-char", "toggle-case", "substitute":
		return "act.replace"
	case "yank-line", "duplicate-line":
		return "act.copy"
	case "paste", "paste-before":
		return "act.paste"
	case "undo":
		return "act.undo"
	case "redo":
		return "act.redo"
	case "repeat":
		return "act.repeat"
	case "insert", "insert-top", "insert-above", "insert-below", "append", "append-line-end", "comment-line":
		return "act.type"
	case "goto-first", "goto-last", "goto-line", "goto-line-start", "goto-line-end":
		return "act.scroll"
	case "search", "next-match", "prev-match":
		return "act.find"
	case "indent", "outdent":
		return "act.set"
	case "select-word", "select-line":
		return "act.select"
	case "save", "save-quit", "save-as":
		return "act.save"
	case "quit", "quit-discard":
		return "act.close"
	case "split", "vsplit":
		return "act.tile"
	case "tabnew", "tabnext", "tabprev", "next-buffer", "prev-buffer":
		return "act.switch-window"
	case "list-buffers":
		return "act.list"
	case "edit":
		return "act.open"
	case "lcd":
		return "act.cd"
	case "terminal":
		return "act.open"
	}
	return "act.key"
}

// Quits reports whether the plan leaves Neovim (:q, :q!, :wq, :x).
func (p nvimPlan) Quits() bool {
	return p.ID == "quit" || p.ID == "quit-discard" || p.ID == "save-quit"
}

// neovimMentioned reports whether a request names Neovim (or its binary nvim).
func neovimMentioned(request string) bool {
	for _, w := range Tokenize(strings.ToLower(request)) {
		if w == "neovim" || w == "nvim" {
			return true
		}
	}
	return false
}

var (
	reNvimLineNo      = regexp.MustCompile(`\bline\s+(\d+)\b`)
	reNvimReplaceWith = regexp.MustCompile(`\breplace(?:\s+all)?\s+["']?([^"']+?)["']?\s+(?:with|by)\s+["']?([^"']+?)["']?(?:\s+(?:in|on|across|for)\b|$)`)
	reNvimPath        = regexp.MustCompile(`\S*/\S*`)
	quotedRe          = regexp.MustCompile(`"([^"]*)"|'([^']*)'`)
)

// nvimBody strips the editor's own name from a lowercased request so the
// edit's words are left: "delete this line in neovim" -> "delete this line".
func nvimBody(l string) string {
	for _, s := range []string{" in the neovim editor", " in neovim", " in nvim", " with neovim", " using neovim", " in the editor", " neovim", " nvim"} {
		l = strings.ReplaceAll(l, s, " ")
	}
	l = strings.ReplaceAll(l, "  ", " ")
	return strings.TrimSpace(l)
}

// nvimArgAfter returns the text after the first phrase met (up to a trailing
// clause or punctuation), unquoted.
func nvimArgAfter(s string, prefixes ...string) string {
	for _, p := range prefixes {
		i := strings.Index(s, p)
		if i < 0 {
			continue
		}
		a := strings.TrimSpace(s[i+len(p):])
		for _, cut := range []string{" and save", " and quit", " and exit", " and close", " then ", " at the top", " at the beginning", " at the end", " on the first line", " on the last line", " into the file", " to the file", " in the file", " in the buffer", " below", " above", " please", ",", ";", "."} {
			if j := strings.Index(a, cut); j >= 0 {
				a = strings.TrimSpace(a[:j])
			}
		}
		a = strings.Trim(a, `"'`+"` ")
		return a
	}
	return ""
}

// nvimInsertText finds the text a request asks to insert ("insert hello at
// the top", "type the line foo", with quotes honoured); "" when the request
// names no concrete text ("insert text at the top").
func nvimInsertText(body, raw string) string {
	if q := strings.TrimSpace(QuotedText(raw)); q != "" {
		return q
	}
	t := nvimArgAfter(body, "insert ", "type ", "add ", "put ", "write ")
	switch strings.ToLower(t) {
	case "", "text", "some text", "a text", "some", "something", "a line", "a new line", "new line", "text at the top", "at the top":
		return ""
	}
	return t
}

// neovimPlanFor reads a request and returns the Neovim key sequence for the
// edit it asks for — the knowledge of seedNeovim's grammar in use.
func neovimPlanFor(request string) (nvimPlan, bool) {
	raw := strings.TrimSpace(request)
	l := strings.ToLower(raw)
	if l == "" {
		return nvimPlan{}, false
	}
	body := nvimBody(l)
	if body == "" {
		return nvimPlan{}, false
	}
	quoted := strings.TrimSpace(QuotedText(raw))
	// Words inside a path (/root/nvim_split.txt) or quoted text ("undo this")
	// are not the edit's keywords: "open /root/nvim_split.txt in neovim" is
	// opening a file, not :split. The keywords are matched on the request
	// with paths and quoted literals masked out.
	masked := reNvimPath.ReplaceAllString(body, " ")
	masked = quotedRe.ReplaceAllString(masked, " ")
	has := func(words ...string) bool {
		for _, w := range words {
			if strings.Contains(masked, w) {
				return true
			}
		}
		return false
	}
	plan := func(id, keys string, enter bool, text string, esc bool) (nvimPlan, bool) {
		p := nvimPlan{ID: id, Keys: keys, Enter: enter, Text: text, Esc: esc}
		switch {
		case text != "":
			p.Seq = keys + text + "<Esc>"
			if !esc {
				p.Seq = keys + text
			}
		case enter:
			p.Seq = keys + "<Enter>"
		default:
			p.Seq = keys
		}
		p.What = nvimPlanWhat(id, text)
		p.Action = nvimPlanAction(id)
		return p, true
	}

	// Saving and quitting, in the ways a person asks for it.
	if has("save and quit", "write and quit", "save and exit", "save & quit", "wq") || (has("save", "write") && has("quit", "exit")) {
		return plan("save-quit", nvimKeys("save-quit"), true, "", false)
	}
	if has("quit", "exit", "close") && has("without saving", "without writing", "discard", "no save", "without save", "force") {
		return plan("quit-discard", nvimKeys("quit-discard"), true, "", false)
	}
	if has("save as") {
		if name := nvimArgAfter(body, "save as "); name != "" {
			return plan("save-as", ":saveas "+name, true, "", false)
		}
	}
	if has("save", "write") {
		return plan("save", nvimKeys("save"), true, "", false)
	}
	if has("quit", "exit") && !has("insert", "delete", "change", "search", "replace", "select", "go to") {
		return plan("quit", nvimKeys("quit"), true, "", false)
	}

	// Search and replace through the file: :%s/pat/rep/g<Enter>. "find and
	// replace foo with bar" and a plain "replace foo with bar" (neither the
	// current word nor a line) are the same ex command; "replace the current
	// word with cat" is handled below as ciw.
	if has("search and replace", "replace all", "replace every", "substitute", "find and replace") ||
		(reNvimReplaceWith.MatchString(masked) && !has("word", "character", "line")) {
		pat, rep := "", ""
		if m := reNvimReplaceWith.FindStringSubmatch(masked); m != nil {
			pat, rep = strings.TrimSpace(m[1]), strings.TrimSpace(m[2])
		}
		if pat == "" {
			if i := strings.Index(masked, "search for "); i >= 0 {
				pat = nvimArgAfter(body[i:], "search for ")
			}
		}
		if pat == "" {
			pat = quoted
		}
		if pat != "" {
			if rep == "" {
				rep = nvimArgAfter(body, " with ", " by ", " to ")
			}
			return plan("substitute", ":%s/"+pat+"/"+rep+"/g", true, "", false)
		}
	}
	// Search: /pattern<Enter>.
	if has("search for", "look for", "find ") && !has("replace", "and replace") {
		if pat := nvimArgAfter(body, "search for ", "look for ", "find "); pat != "" {
			p, _ := plan("search", "/"+pat, true, "", false)
			p.What = fmt.Sprintf("searches the file for %q (n for the next match, N for the previous)", pat)
			return p, true
		}
	}
	if has("next match", "next occurrence", "next result") {
		p, _ := plan("next-match", nvimKeys("next-match"), false, "", false)
		p.Motion = true
		return p, true
	}
	if has("previous match", "prev match", "previous occurrence") {
		p, _ := plan("prev-match", nvimKeys("prev-match"), false, "", false)
		p.Motion = true
		return p, true
	}

	// Undo and redo.
	if has("undo") && !has("redo") {
		return plan("undo", nvimKeys("u"), false, "", false)
	}
	if has("redo") {
		p, _ := plan("redo", "ctrl+r", false, "", false)
		p.Seq = "<C-R>"
		return p, true
	}

	// Commenting the current line: I#<Esc> puts a # at the first non-blank
	// (so indented code stays indented and the comment lines up). This is
	// built into Neovim — the gc/gcc operators come from a plugin — so the
	// plan uses I and #, and Esc leaves insert mode again.
	if has("comment") && has("line") {
		p, _ := plan("comment-line", nvimKeys("comment-line"), false, "", true)
		p.Seq = nvimKeys("comment-line") + "<Esc>"
		return p, true
	}

	// A word: select it, change it, delete it.
	if has("word") {
		if has("replace", "change") || (has("select") && has("replace")) {
			text := nvimArgAfter(body, " with ", " by ", " to ")
			if text == "" {
				text = quoted
			}
			return plan("change-word", nvimKeys("ciw"), false, text, text != "")
		}
		if has("delete", "remove", "cut") {
			return plan("delete-word", nvimKeys("diw"), false, "", false)
		}
		if has("select") {
			return plan("select-word", nvimKeys("viw"), false, "", false)
		}
	}
	if has("replace the character", "replace character") && !has("with ") {
		ch := nvimArgAfter(body, "with ")
		if ch == "" {
			ch = quoted
		}
		if ch != "" {
			return plan("replace-char", "r"+ch, false, "", false)
		}
	}
	if has("delete the character", "delete character", "delete char") {
		return plan("delete-char", nvimKeys("x"), false, "", false)
	}

	// Inserting at the top / first line: ggI (first line, before the text).
	if has("insert", "add", "put", "type", "write") && has("top", "beginning", "start", "first line") {
		text := nvimInsertText(body, raw)
		return plan("insert-top", "ggI", false, text, true)
	}
	if has("insert", "add", "put") && has("above") {
		text := nvimInsertText(body, raw)
		return plan("insert-above", nvimKeys("O"), false, text, true)
	}
	if has("insert", "add", "put") && has("below", "new line") {
		text := nvimInsertText(body, raw)
		return plan("insert-below", nvimKeys("o"), false, text, true)
	}
	if has("end of the line", "end of line") && (has("append", "insert", "type", "add")) && !has("delete", "remove", "cut") {
		text := nvimInsertText(body, raw)
		return plan("append-line-end", nvimKeys("A"), false, text, true)
	}
	if has("append") && !has("end of the line", "end of line") {
		text := nvimInsertText(body, raw)
		return plan("append", nvimKeys("a"), false, text, true)
	}
	if has("insert") && !has("mode") {
		text := nvimInsertText(body, raw)
		return plan("insert", nvimKeys("i"), false, text, true)
	}

	// Moving around the file.
	if m := reNvimLineNo.FindStringSubmatch(masked); m != nil {
		p, _ := plan("goto-line", m[1]+"G", false, "", false)
		p.Motion = true
		return p, true
	}
	if has("first line", "top of the file", "beginning of the file", "start of the file") && !has("insert", "add", "put", "type") {
		p, _ := plan("goto-first", nvimKeys("gg"), false, "", false)
		p.Motion = true
		return p, true
	}
	if has("last line", "end of the file", "bottom of the file") {
		p, _ := plan("goto-last", nvimKeys("G"), false, "", false)
		p.Motion = true
		return p, true
	}
	if has("beginning of the line", "start of the line") {
		p, _ := plan("goto-line-start", "0", false, "", false)
		p.Motion = true
		return p, true
	}
	if has("delete to the end of the line", "delete to end of line") {
		return plan("delete-to-end", nvimKeys("D"), false, "", false)
	}
	if has("end of the line", "end of line") && !has("append", "insert", "type", "add") {
		return plan("goto-line-end", "$", false, "", false)
	}

	// Lines: delete, change, yank. ("delete to the end of the line" was
	// handled above as D, not as deleting the whole line.)
	if has("line") {
		if has("duplicate") {
			return plan("duplicate-line", nvimKeys("duplicate-line"), false, "", false)
		}
		if has("delete", "remove", "cut") && !has("end of the line", "end of line") {
			return plan("delete-line", nvimKeys("dd"), false, "", false)
		}
		if has("change") {
			text := nvimArgAfter(body, " with ", " to ")
			if text == "" {
				text = quoted
			}
			return plan("change-line", nvimKeys("cc"), false, text, text != "")
		}
		if has("yank", "copy") {
			return plan("yank-line", nvimKeys("yy"), false, "", false)
		}
		if has("select") {
			return plan("select-line", nvimKeys("V"), false, "", false)
		}
	}
	if has("delete to the end of the line", "delete to end of line") {
		return plan("delete-to-end", nvimKeys("D"), false, "", false)
	}
	if has("paste") {
		if has("before") {
			return plan("paste-before", nvimKeys("P"), false, "", false)
		}
		return plan("paste", nvimKeys("p"), false, "", false)
	}
	if has("indent") {
		return plan("indent", nvimKeys("indent"), false, "", false)
	}
	if has("outdent") {
		return plan("outdent", nvimKeys("outdent"), false, "", false)
	}
	if has("toggle case") {
		return plan("toggle-case", nvimKeys("tilde"), false, "", false)
	}
	if has("repeat the last change", "repeat last change", "repeat") && !has("search") {
		return plan("repeat", nvimKeys("dot"), false, "", false)
	}

	// Windows, tabs, buffers and files (the command-line).
	if has("vertical split", "split vertically", "vsplit") {
		return plan("vsplit", nvimKeys("vsplit"), true, "", false)
	}
	if has("horizontal split", "split horizontally", "split the window", "split") {
		return plan("split", nvimKeys("split"), true, "", false)
	}
	if has("new tab", "tabnew") {
		return plan("tabnew", nvimKeys("tabnew"), true, "", false)
	}
	if has("next tab") {
		return plan("tabnext", nvimKeys("tabnext"), false, "", false)
	}
	if has("previous tab", "prev tab") {
		return plan("tabprev", nvimKeys("tabprev"), false, "", false)
	}
	if has("next buffer") {
		return plan("next-buffer", nvimKeys("next-buffer"), true, "", false)
	}
	if has("previous buffer", "prev buffer") {
		return plan("prev-buffer", nvimKeys("prev-buffer"), true, "", false)
	}
	if has("list buffers") {
		return plan("list-buffers", nvimKeys("list-buffers"), true, "", false)
	}
	if has("working directory", "lcd") && has("window") {
		if dir := nvimArgAfter(body, "to ", " "); dir != "" {
			return plan("lcd", ":lcd "+dir, true, "", false)
		}
	}
	if has("open a terminal", "neovim terminal", ":terminal") {
		return plan("terminal", nvimKeys("terminal"), true, "", false)
	}
	if (has("open", "edit", "load") && (has("file", "path") || strings.Contains(body, "/"))) || has("edit ") {
		f := nvimArgAfter(body, "edit ", "open ", "load ", "file ")
		if strings.Contains(body, "/") {
			if i := strings.LastIndex(body, "/"); i >= 0 {
				start := strings.LastIndexAny(body[:i], " \t") + 1
				f = strings.TrimSpace(body[start:])
				for _, cut := range []string{" in ", " and ", ",", ";"} {
					if j := strings.Index(f, cut); j >= 0 {
						f = strings.TrimSpace(f[:j])
					}
				}
			}
		}
		if f != "" && strings.Contains(f, "/") {
			return plan("edit", ":e "+f, true, "", false)
		}
	}
	return nvimPlan{}, false
}

func nvimPlanWhat(id, text string) string {
	switch id {
	case "delete-line":
		return "deletes the current line"
	case "comment-line":
		return "comments the current line by putting # at its first non-blank (I#<Esc>; built-in keys, no plugin)"
	case "duplicate-line":
		return "duplicates the current line (yyp: yank the line, paste it below)"
	case "delete-word":
		return "deletes the word under the cursor"
	case "change-word":
		if text != "" {
			return fmt.Sprintf("changes the word under the cursor to %q", text)
		}
		return "starts changing the word under the cursor (insert mode)"
	case "select-word":
		return "selects the word under the cursor in visual mode"
	case "delete-to-end":
		return "deletes to the end of the line"
	case "delete-char":
		return "deletes the character under the cursor"
	case "change-line":
		return "changes the current line"
	case "yank-line":
		return "yanks (copies) the current line"
	case "select-line":
		return "selects the current line in visual-line mode"
	case "paste":
		return "pastes after the cursor"
	case "paste-before":
		return "pastes before the cursor"
	case "undo":
		return "undoes the last change"
	case "redo":
		return "redoes the undone change"
	case "repeat":
		return "repeats the last change"
	case "insert":
		return "enters insert mode before the cursor"
	case "insert-top":
		if text != "" {
			return fmt.Sprintf("inserts %q at the top of the file (ggI)", text)
		}
		return "goes to the first line and enters insert mode (ggI)"
	case "insert-above":
		return "opens a line above and enters insert mode (O)"
	case "insert-below":
		return "opens a line below and enters insert mode (o)"
	case "append":
		return "enters insert mode after the cursor (a)"
	case "append-line-end":
		return "appends at the end of the line (A)"
	case "goto-first":
		return "moves the cursor to the first line (gg)"
	case "goto-last":
		return "moves the cursor to the last line (G)"
	case "goto-line":
		return "moves the cursor to the numbered line ({n}G)"
	case "goto-line-start":
		return "moves the cursor to the start of the line (0)"
	case "goto-line-end":
		return "moves the cursor to the end of the line ($)"
	case "indent":
		return "indents the current line (>>)"
	case "outdent":
		return "outdents the current line (<<)"
	case "toggle-case":
		return "toggles the case of the character (~)"
	case "replace-char":
		return "replaces the character under the cursor (r)"
	case "search":
		return "searches the file (/pattern<Enter>)"
	case "next-match":
		return "jumps to the next search match (n)"
	case "prev-match":
		return "jumps to the previous search match (N)"
	case "substitute":
		return "replaces every match through the file (:%s/pat/rep/g)"
	case "save":
		return "writes the buffer to its file (:w)"
	case "save-quit":
		return "writes every modified buffer and quits Neovim — all windows and tabs (:wqa)"
	case "save-as":
		return "writes the buffer under a new name (:saveas)"
	case "quit":
		return "quits Neovim — all windows and tabs (:qa)"
	case "quit-discard":
		return "quits every window and tab of Neovim, discarding the changes (:qa!)"
	case "split":
		return "splits the window horizontally (:split)"
	case "vsplit":
		return "splits the window vertically (:vsplit)"
	case "tabnew":
		return "opens a new tab page (:tabnew)"
	case "tabnext":
		return "shows the next tab page (gt)"
	case "tabprev":
		return "shows the previous tab page (gT)"
	case "next-buffer":
		return "shows the next buffer (:bn)"
	case "prev-buffer":
		return "shows the previous buffer (:bp)"
	case "list-buffers":
		return "lists the buffers (:ls)"
	case "edit":
		return "edits the file in the current window (:e)"
	case "lcd":
		return "sets the window's working directory (:lcd)"
	case "terminal":
		return "opens a shell in a terminal buffer (:terminal)"
	}
	return "runs the Neovim edit " + id
}

// neovimEditStep does an edit in Neovim when nvim is on screen in a terminal
// and the request asks for one of its edits (and, unless it says "neovim",
// only when the session's last opened program is Neovim): the keys are typed
// in the terminal that shows nvim and the screen is checked to have changed
// (or, for :w / :wq, that the write happened and the editor quit).
func (r *Runner) neovimEditStep(ctx context.Context, res *Resolution) (bool, error) {
	if r.deps.Actuator == nil || res == nil {
		return false, nil
	}
	request := strings.TrimSpace(r.deps.Request)
	if request == "" {
		return false, nil
	}
	plan, ok := neovimPlanFor(request)
	if !ok {
		return false, nil
	}
	mentions := neovimMentioned(request)
	obs := r.observe(ctx, false)
	if obs == nil {
		return false, nil
	}
	term, ev, on := r.terminalProgramOnScreen(obs, "app.neovim")
	if !on {
		return false, nil // no Neovim on screen: the usual path opens it (or says so)
	}
	if !mentions {
		// Without the editor's name the request must be about what is on
		// screen: Neovim opened last in this session, and no other editor
		// named.
		if f, ok := r.s.Memory().GetFact("last.opened"); !ok || f.ConceptID != "app.neovim" {
			return false, nil
		}
		if namesOtherEditor(request) {
			return false, nil
		}
	}
	if cur := r.raiseTerminal(ctx, term); cur != nil {
		term = cur
	}
	tr := term.rect()
	r.lastActionAt = time.Now()
	// Focus the terminal without clicking inside its content: Neovim enables
	// the mouse by default (mouse=nvi), so a click in the buffer moves the
	// cursor away from where the edit starts (a search match, the current
	// word). The window manager activates the window; the title bar is the
	// only else clicked.
	if term.ID != 0 {
		_ = r.deps.Actuator.RunSync(ctx, fmt.Sprintf("wmctrl -i -a 0x%x 2>/dev/null || xdotool windowactivate %d", term.ID, term.ID))
		sleepCtx(ctx, 350*time.Millisecond)
	}
	if !r.terminalFocused(ctx, tr) {
		ty := tr.Y0 + max(8, min(14, tr.H()/24))
		_ = r.deps.Actuator.Click(ctx, tr.X0+tr.W()/2, ty)
		sleepCtx(ctx, 250*time.Millisecond)
	}
	if !r.terminalFocused(ctx, tr) {
		return true, r.fail(ctx, fmt.Sprintf("the Neovim terminal did not take the keyboard focus: %s was not typed", plan.Seq))
	}
	before := r.observe(ctx, false)
	sigBefore := ""
	if before != nil {
		sigBefore = terminalTextSignature(before, term)
	}
	r.event("act", "app.neovim", "desktop.output", fmt.Sprintf("edit in Neovim (%s): %s — %s", ev, plan.Seq, plan.What))
	r.subtask(3, fmt.Sprintf("type %s in the Neovim terminal (%s)", plan.Seq, plan.What), true, nil)
	// Every edit starts from normal mode: Esc leaves insert/visual/command
	// line (and is harmless in normal mode).
	if err := r.deps.Actuator.TapKey(ctx, "esc", nil); err != nil {
		return true, r.fail(ctx, fmt.Sprintf("could not send Esc to Neovim: %v", err))
	}
	sleepCtx(ctx, 120*time.Millisecond)
	if plan.Keys == "ctrl+r" {
		if err := r.deps.Actuator.TapKey(ctx, "r", []string{"ctrl"}); err != nil {
			return true, r.fail(ctx, fmt.Sprintf("could not type %s in Neovim: %v", plan.Seq, err))
		}
	} else if plan.Keys != "" {
		if err := r.deps.Actuator.TypeText(ctx, plan.Keys); err != nil {
			return true, r.fail(ctx, fmt.Sprintf("could not type %s in Neovim: %v", plan.Seq, err))
		}
	}
	if plan.Enter {
		sleepCtx(ctx, 200*time.Millisecond)
		if err := r.deps.Actuator.TapKey(ctx, "enter", nil); err != nil {
			return true, r.fail(ctx, fmt.Sprintf("could not press Enter for %s: %v", plan.Seq, err))
		}
	}
	if plan.Text != "" {
		sleepCtx(ctx, 200*time.Millisecond)
		if err := r.deps.Actuator.TypeText(ctx, plan.Text); err != nil {
			return true, r.fail(ctx, fmt.Sprintf("could not type %q in Neovim: %v", plan.Text, err))
		}
	}
	if plan.Esc {
		sleepCtx(ctx, 150*time.Millisecond)
		_ = r.deps.Actuator.TapKey(ctx, "esc", nil)
	}
	// The screen is the proof: the editor quit (shell prompt back), or the
	// buffer shows the change (the screen changed and nvim is still there).
	// A slow machine (a full load) can take a few seconds to draw the shell
	// prompt after :qa: wait longer before calling the quit a failure.
	deadline := scaledDeadline(12 * time.Second)
	for time.Now().Before(deadline) && ctx.Err() == nil {
		sleepCtx(ctx, 300*time.Millisecond)
		cur := r.observe(ctx, false)
		if cur == nil {
			continue
		}
		w := r.terminalByIDIn(cur, term.ID)
		if w == nil {
			if plan.Quits() {
				r.s.Memory().SetFact("last.opened", "", "", 0.5, "action", 0)
				return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: typed %s in the Neovim terminal — %s", r.deps.Request, plan.Seq, plan.What))
			}
			break
		}
		_, still := r.terminalProgramEvidence(cur, w, "app.neovim")
		if plan.Quits() {
			if !terminalTildeFrame(cur, w) && r.terminalAtPrompt(cur, w) {
				return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: typed %s in the Neovim terminal — %s; Neovim has quit and the terminal is at its shell prompt", r.deps.Request, plan.Seq, plan.What))
			}
			continue
		}
		if !still {
			continue
		}
		if plan.Motion {
			// Moving the cursor changes no text: the keys reached the
			// terminal (it had the focus) and Neovim is still on screen.
			return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: typed %s in the Neovim terminal — %s", r.deps.Request, plan.Seq, plan.What))
		}
		if sig := terminalTextSignature(cur, w); sig != sigBefore {
			// The buffer's text on screen changed (a line inserted/deleted/
			// changed, a search or a write message shown): the edit landed.
			return true, r.finish(executionengine.StatusCompleted, fmt.Sprintf("%s: typed %s in the Neovim terminal — %s (the screen shows the change)", r.deps.Request, plan.Seq, plan.What))
		}
	}
	if plan.Quits() {
		said, _, _ := r.terminalTail(ctx, 2)
		return true, r.fail(ctx, fmt.Sprintf("%s was typed in Neovim but the editor is still open: the terminal shows %q", plan.Seq, strings.TrimSpace(said)))
	}
	return true, r.fail(ctx, fmt.Sprintf("%s was typed in Neovim but the screen shows no change for %q", plan.Seq, plan.What))
}

// terminalTextSignature is the text a terminal window shows right now (its
// lines read with the geometric letter reader, lowercased): an edit is
// confirmed by this changing — a blinking cursor or a move of it does not
// change any line.
func terminalTextSignature(obs *Observation, term *x11Window) string {
	var b strings.Builder
	for _, line := range terminalScreenReads(obs, term, 10) {
		b.WriteString(strings.ToLower(strings.TrimSpace(line)))
		b.WriteByte('|')
	}
	return b.String()
}

// namesOtherEditor reports whether a request names an editor other than
// Neovim (a request about vim, gedit, VS Code … is not a Neovim edit).
func namesOtherEditor(request string) bool {
	for _, w := range Tokenize(strings.ToLower(request)) {
		switch w {
		case "vim", "vi", "nano", "emacs", "gedit", "kate", "mousepad", "vscode", "code", "xed":
			return true
		}
	}
	return false
}
